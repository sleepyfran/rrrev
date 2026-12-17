//! The order to read a change in: where it starts, then what that calls,
//! depth first. A change starts at an entry point: a changed module that
//! no other changed module calls, but that calls changed modules itself,
//! and that the review does more than take lines out of. A module calls
//! another when its code names a function the review adds or changes
//! there, so importing only a type, or a helper the review leaves alone,
//! doesn't count. Files that define no
//! functions, like an `index.ts` that re-exports, are looked through to the
//! modules they point at.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};

use super::{Edge, EdgeStatus, Function, Module, ModuleStatus, Snapshot, functions, language};

/// The changed modules in reading order, and how each got its place.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Flow {
    /// The modules the review adds or changes, entry points first, each
    /// followed by what it calls.
    pub order: Vec<usize>,
    /// Per module; `None` for one outside `order`, like a removed one.
    pub steps: Vec<Option<Step>>,
}

/// Where a module sits in the flow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// Whether the change starts here.
    pub entry: bool,
    /// Who calls it: for an entry point, an unchanged module, when one is
    /// found; otherwise the changed module it was reached from.
    pub from: Option<usize>,
}

/// Reads names out of the modules at the end of the review, once each.
struct Names<'a> {
    modules: &'a [Module],
    head: &'a Snapshot,
    defs: HashMap<usize, BTreeSet<String>>,
    idents: HashMap<usize, BTreeSet<String>>,
}

impl Names<'_> {
    fn text(&self, m: usize) -> &str {
        self.head
            .files
            .get(&self.modules[m].path)
            .map_or("", String::as_str)
    }

    /// The functions `m` defines, by name.
    fn defs(&mut self, m: usize) -> &BTreeSet<String> {
        if !self.defs.contains_key(&m) {
            let names = language(&self.modules[m].path)
                .map(|lang| {
                    functions::definitions(lang, self.text(m))
                        .into_iter()
                        .map(|d| d.name)
                        .collect()
                })
                .unwrap_or_default();
            self.defs.insert(m, names);
        }
        &self.defs[&m]
    }

    /// Every name `m`'s code mentions.
    fn idents(&mut self, m: usize) -> &BTreeSet<String> {
        if !self.idents.contains_key(&m) {
            let names = language(&self.modules[m].path)
                .map(|lang| functions::idents(lang, self.text(m)))
                .unwrap_or_default();
            self.idents.insert(m, names);
        }
        &self.idents[&m]
    }

    /// Whether `from` names a function `to` defines.
    fn calls(&mut self, from: usize, to: usize) -> bool {
        let defs = self.defs(to).clone();
        self.names_any(from, &defs)
    }

    /// Whether `from` names any of `names`.
    fn names_any(&mut self, from: usize, names: &BTreeSet<String>) -> bool {
        let idents = self.idents(from);
        names.iter().any(|n| idents.contains(n))
    }
}

/// Whether the review only takes lines out of `before` to get `after`.
fn only_removes(before: &str, after: &str) -> bool {
    let mut old = before.lines();
    after.lines().all(|line| old.any(|o| o == line))
}

impl Flow {
    pub fn build(
        modules: &[Module],
        edges: &[Edge],
        uses: &[Vec<usize>],
        used_by: &[Vec<usize>],
        functions: &[Vec<Function>],
        base: &Snapshot,
        head: &Snapshot,
    ) -> Flow {
        let mut names = Names {
            modules,
            head,
            defs: HashMap::new(),
            idents: HashMap::new(),
        };
        let live = |e: usize| edges[e].status != EdgeStatus::Removed;
        let changed =
            |m: usize| modules[m].status.is_touched() && modules[m].status != ModuleStatus::Removed;
        // The functions the review adds or changes in each module: the only
        // ones a call into the change can be to.
        let touched: Vec<BTreeSet<String>> = functions
            .iter()
            .map(|fs| {
                fs.iter()
                    .filter(|f| f.status != ModuleStatus::Removed)
                    .map(|f| f.name.clone())
                    .collect()
            })
            .collect();
        // A file the review only takes lines out of starts nothing.
        let removes_only = |m: usize| {
            let module = &modules[m];
            let before = base
                .files
                .get(module.old_path.as_ref().unwrap_or(&module.path));
            let after = head.files.get(&module.path);
            matches!((before, after), (Some(b), Some(a)) if only_removes(b, a))
        };

        // What each changed module calls among the changed ones.
        let mut callees: Vec<Vec<usize>> = vec![Vec::new(); modules.len()];
        for m in (0..modules.len()).filter(|&m| changed(m)) {
            let mut seen = HashSet::from([m]);
            let mut queue: Vec<usize> = uses[m]
                .iter()
                .filter(|&&e| live(e))
                .map(|&e| edges[e].to)
                .collect();
            while let Some(to) = queue.pop() {
                if !seen.insert(to) {
                    continue;
                }
                if names.defs(to).is_empty() {
                    queue.extend(uses[to].iter().filter(|&&e| live(e)).map(|&e| edges[e].to));
                } else if changed(to) && names.names_any(m, &touched[to]) {
                    callees[m].push(to);
                }
            }
        }
        let mut calls_in = vec![0usize; modules.len()];
        for &to in callees.iter().flatten() {
            calls_in[to] += 1;
        }
        let reach: Vec<usize> = (0..modules.len())
            .map(|m| {
                let mut seen = HashSet::from([m]);
                let mut stack = callees[m].clone();
                while let Some(n) = stack.pop() {
                    if seen.insert(n) {
                        stack.extend(&callees[n]);
                    }
                }
                seen.len() - 1
            })
            .collect();
        let by_reach = |&m: &usize| (modules[m].layer, Reverse(reach[m]), modules[m].path.clone());
        for list in &mut callees {
            list.sort_by_key(by_reach);
        }

        let mut roots: Vec<usize> = (0..modules.len())
            .filter(|&m| changed(m) && calls_in[m] == 0)
            .collect();
        roots.sort_by_key(|&m| (Reverse(reach[m]), modules[m].layer, modules[m].path.clone()));
        // Modules only reachable round a loop come last, top layer first.
        let mut rest: Vec<usize> = (0..modules.len())
            .filter(|&m| changed(m) && calls_in[m] > 0)
            .collect();
        rest.sort_by_key(|&m| (modules[m].layer, modules[m].path.clone()));

        let mut flow = Flow {
            order: Vec::new(),
            steps: vec![None; modules.len()],
        };
        for start in roots.into_iter().chain(rest) {
            if flow.steps[start].is_some() {
                continue;
            }
            let entry = calls_in[start] == 0 && !callees[start].is_empty() && !removes_only(start);
            let from = if entry {
                outside_caller(start, modules, edges, used_by, &mut names)
            } else {
                None
            };
            let mut stack = vec![(start, Step { entry, from })];
            while let Some((m, step)) = stack.pop() {
                if flow.steps[m].is_some() {
                    continue;
                }
                flow.steps[m] = Some(step);
                flow.order.push(m);
                for &next in callees[m].iter().rev() {
                    if flow.steps[next].is_none() {
                        let step = Step {
                            entry: false,
                            from: Some(m),
                        };
                        stack.push((next, step));
                    }
                }
            }
        }
        flow
    }
}

/// An unchanged module that calls `entry`, directly or through a file
/// that only re-exports it; the top layer's first.
fn outside_caller(
    entry: usize,
    modules: &[Module],
    edges: &[Edge],
    used_by: &[Vec<usize>],
    names: &mut Names,
) -> Option<usize> {
    let users = |m: usize| {
        used_by[m]
            .iter()
            .filter(|&&e| edges[e].status != EdgeStatus::Removed)
            .map(|&e| edges[e].from)
            .collect::<Vec<_>>()
    };
    let mut candidates = Vec::new();
    for user in users(entry) {
        if names.defs(user).is_empty() {
            candidates.extend(users(user));
        } else {
            candidates.push(user);
        }
    }
    candidates.sort_by_key(|&m| (modules[m].layer, modules[m].path.clone()));
    candidates.dedup();
    candidates
        .into_iter()
        .find(|&m| modules[m].status == ModuleStatus::Unchanged && names.calls(m, entry))
}

#[cfg(test)]
mod tests;
