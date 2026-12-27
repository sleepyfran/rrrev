//! The architecture view's model: the project's modules (files) in the
//! layers its `.rrrev/arch.toml` sets, which ones use which, and how that
//! changed between the two ends of the review.

mod c;
pub mod config;
mod csharp;
mod ecma;
pub mod flow;
mod fsharp;
pub mod functions;
pub mod glob;
mod go;
mod jvm;
pub mod layout;
mod lex;
mod lua;
mod python;
pub mod report;
mod ruby;
mod rust;
mod swift;

use std::collections::{BTreeMap, BTreeSet, HashMap};

pub use config::{Config, Project};
pub use flow::Flow;
pub use functions::{Callers, Function, NameAt};

/// One end of the review: the files in a layer with their text, and every
/// path in the tree, for following imports to files outside the layers.
#[derive(Debug, Default, Clone)]
pub struct Snapshot {
    pub files: BTreeMap<String, String>,
    pub all: BTreeSet<String>,
}

/// Which module uses which, at one end of the review.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Graph {
    /// Each module's layer, by path.
    pub modules: BTreeMap<String, usize>,
    pub edges: BTreeSet<(String, String)>,
}

/// The languages rrrev can find imports in, by extension.
fn language(path: &str) -> Option<&'static str> {
    let ext = path.rsplit_once('.')?.1;
    [
        ("fsharp", fsharp::EXTENSIONS),
        ("rust", rust::EXTENSIONS),
        ("ecma", ecma::EXTENSIONS),
        ("python", python::EXTENSIONS),
        ("swift", swift::EXTENSIONS),
        ("lua", lua::EXTENSIONS),
        ("go", go::EXTENSIONS),
        ("java", jvm::JAVA),
        ("kotlin", jvm::KOTLIN),
        ("csharp", csharp::EXTENSIONS),
        ("ruby", ruby::EXTENSIONS),
        ("c", c::EXTENSIONS),
    ]
    .into_iter()
    .find(|(_, exts)| exts.contains(&ext))
    .map(|(name, _)| name)
}

impl Graph {
    pub fn build(snapshot: &Snapshot, config: &Config) -> Graph {
        let modules: BTreeMap<String, usize> = snapshot
            .files
            .keys()
            .filter_map(|p| Some((p.clone(), config.layer_of(p)?)))
            .collect();
        let mut by_language: HashMap<&str, BTreeMap<&str, &str>> = HashMap::new();
        for (path, text) in &snapshot.files {
            if let (Some(lang), true) = (language(path), modules.contains_key(path)) {
                // They use each other, so they're read together.
                let lang = match lang {
                    "java" | "kotlin" => "jvm",
                    _ => lang,
                };
                by_language.entry(lang).or_default().insert(path, text);
            }
        }
        let mut edges = BTreeSet::new();
        for (lang, files) in by_language {
            edges.extend(match lang {
                "fsharp" => fsharp::uses(&files),
                "rust" => rust::uses(&files, &snapshot.all),
                "ecma" => ecma::uses(&files, &config.aliases, &snapshot.all),
                "python" => python::uses(&files, &snapshot.all),
                "swift" => swift::uses(&files),
                "lua" => lua::uses(&files, &snapshot.all),
                "go" => go::uses(&files, &snapshot.all),
                "jvm" => jvm::uses(&files),
                "csharp" => csharp::uses(&files, &snapshot.all),
                "ruby" => ruby::uses(&files, &snapshot.all),
                "c" => c::uses(&files, &snapshot.all),
                _ => BTreeSet::new(),
            });
        }
        edges.retain(|(a, b)| modules.contains_key(a) && modules.contains_key(b));
        Graph { modules, edges }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleStatus {
    Added,
    Removed,
    Changed,
    /// Renamed or moved, maybe changed too.
    Moved,
    Unchanged,
}

impl ModuleStatus {
    pub fn word(self) -> &'static str {
        match self {
            ModuleStatus::Added => "new",
            ModuleStatus::Removed => "removed",
            ModuleStatus::Changed => "changed",
            ModuleStatus::Moved => "moved",
            ModuleStatus::Unchanged => "unchanged",
        }
    }

    /// Whether the review changes it.
    pub fn is_touched(self) -> bool {
        self != ModuleStatus::Unchanged
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeStatus {
    Added,
    Removed,
    Kept,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    /// Where it is now, or was, if removed.
    pub path: String,
    /// Where it was before a move.
    pub old_path: Option<String>,
    pub layer: usize,
    /// Its name in the diagram: the path within its layer's folder, without
    /// the extension.
    pub label: String,
    pub status: ModuleStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub status: EdgeStatus,
    /// Whether the config lets `from`'s layer use `to`'s.
    pub allowed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerInfo {
    pub name: String,
    pub description: Option<String>,
}

/// One view's architecture, by the view's name (empty when the config has
/// no views).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewArch {
    pub name: String,
    pub arch: Arch,
}

impl ViewArch {
    /// Every view of `project` across the review.
    pub fn compare_all(
        project: &Project,
        base: &Snapshot,
        head: &Snapshot,
        moves: &BTreeMap<String, String>,
    ) -> Vec<ViewArch> {
        project
            .views
            .iter()
            .map(|v| ViewArch {
                name: v.name.clone(),
                arch: Arch::compare(&v.config, base, head, moves),
            })
            .collect()
    }
}

/// The architecture across the review: every module at either end, and
/// every use between them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Arch {
    pub layers: Vec<LayerInfo>,
    pub modules: Vec<Module>,
    pub edges: Vec<Edge>,
    /// Per module, the edges out of it (what it uses) and into it (what
    /// uses it), by index.
    pub uses: Vec<Vec<usize>>,
    pub used_by: Vec<Vec<usize>>,
    /// Per module, the functions the review adds, changes or removes, with
    /// the modules that call each.
    pub functions: Vec<Vec<Function>>,
    /// The order to read the changed modules in, by how they call each
    /// other.
    pub flow: Flow,
    /// Files in layers whose language rrrev can't read imports from, by
    /// extension, with how many.
    pub unread: BTreeMap<String, usize>,
}

impl Arch {
    /// Compares the two ends. `moves` are the review's renames, old path to
    /// new, so a moved module stays one module.
    pub fn compare(
        config: &Config,
        base: &Snapshot,
        head: &Snapshot,
        moves: &BTreeMap<String, String>,
    ) -> Arch {
        let before = Graph::build(base, config);
        let after = Graph::build(head, config);
        let renamed = |path: &str| moves.get(path).cloned().unwrap_or_else(|| path.to_string());
        let moved_from: HashMap<&str, &str> = moves
            .iter()
            .map(|(o, n)| (n.as_str(), o.as_str()))
            .collect();

        let mut modules = Vec::new();
        for (path, &layer) in &after.modules {
            let old_path = moved_from
                .get(path.as_str())
                .filter(|old| before.modules.contains_key(**old))
                .map(|old| old.to_string());
            let status = if old_path.is_some() {
                ModuleStatus::Moved
            } else {
                match (base.files.get(path), head.files.get(path)) {
                    (None, _) => ModuleStatus::Added,
                    (Some(a), Some(b)) if a != b => ModuleStatus::Changed,
                    _ if !before.modules.contains_key(path) => ModuleStatus::Added,
                    _ => ModuleStatus::Unchanged,
                }
            };
            modules.push(Module {
                path: path.clone(),
                old_path,
                layer,
                label: String::new(),
                status,
            });
        }
        for (path, &layer) in &before.modules {
            let now = renamed(path);
            if !after.modules.contains_key(&now) {
                modules.push(Module {
                    path: path.clone(),
                    old_path: None,
                    layer,
                    label: String::new(),
                    status: ModuleStatus::Removed,
                });
            }
        }
        modules.sort_by(|a, b| (a.layer, &a.path).cmp(&(b.layer, &b.path)));
        label(&mut modules, config);

        let index: HashMap<&str, usize> = modules
            .iter()
            .enumerate()
            .map(|(i, m)| (m.path.as_str(), i))
            .collect();
        let at = |path: &str| -> Option<usize> { index.get(path).copied() };
        // The old graph's edges, in the new graph's names.
        let old_edges: BTreeSet<(usize, usize)> = before
            .edges
            .iter()
            .filter_map(|(a, b)| {
                let a = at(&renamed(a)).or_else(|| at(a))?;
                let b = at(&renamed(b)).or_else(|| at(b))?;
                Some((a, b))
            })
            .collect();
        let new_edges: BTreeSet<(usize, usize)> = after
            .edges
            .iter()
            .filter_map(|(a, b)| Some((at(a)?, at(b)?)))
            .collect();
        let mut edges: Vec<Edge> = old_edges
            .union(&new_edges)
            .map(|&(from, to)| Edge {
                from,
                to,
                status: match (
                    old_edges.contains(&(from, to)),
                    new_edges.contains(&(from, to)),
                ) {
                    (true, true) => EdgeStatus::Kept,
                    (false, _) => EdgeStatus::Added,
                    (true, false) => EdgeStatus::Removed,
                },
                allowed: config.allows(modules[from].layer, modules[to].layer),
            })
            .collect();
        edges.sort_by_key(|e| (e.from, e.to));
        let mut uses = vec![Vec::new(); modules.len()];
        let mut used_by = vec![Vec::new(); modules.len()];
        for (i, e) in edges.iter().enumerate() {
            uses[e.from].push(i);
            used_by[e.to].push(i);
        }
        let functions = changed_functions(&modules, &edges, &used_by, base, head);
        let flow = Flow::build(&modules, &edges, &uses, &used_by, &functions, base, head);
        let mut unread = BTreeMap::new();
        for m in &modules {
            if language(&m.path).is_none() {
                let ext = m.path.rsplit_once('.').map_or("(none)", |(_, e)| e);
                *unread.entry(ext.to_string()).or_insert(0) += 1;
            }
        }
        Arch {
            layers: config
                .layers
                .iter()
                .map(|l| LayerInfo {
                    name: l.name.clone(),
                    description: l.description.clone(),
                })
                .collect(),
            modules,
            edges,
            uses,
            used_by,
            functions,
            flow,
            unread,
        }
    }

    /// The modules `module` uses, with each edge.
    pub fn uses_of(&self, module: usize) -> impl Iterator<Item = (usize, &Edge)> {
        self.uses[module]
            .iter()
            .map(|&e| (self.edges[e].to, &self.edges[e]))
    }

    /// The modules that use `module`, with each edge.
    pub fn users_of(&self, module: usize) -> impl Iterator<Item = (usize, &Edge)> {
        self.used_by[module]
            .iter()
            .map(|&e| (self.edges[e].from, &self.edges[e]))
    }

    /// Whether `module` has an edge the review adds or removes, or one
    /// against the layer rules.
    pub fn has_news(&self, module: usize) -> bool {
        self.uses[module]
            .iter()
            .chain(&self.used_by[module])
            .any(|&e| self.edges[e].status != EdgeStatus::Kept)
    }

    /// How many of its modules the review changes.
    pub fn changed(&self) -> usize {
        self.modules
            .iter()
            .filter(|m| m.status.is_touched())
            .count()
    }

    pub fn violations(&self) -> impl Iterator<Item = &Edge> {
        self.edges
            .iter()
            .filter(|e| !e.allowed && e.status != EdgeStatus::Removed)
    }
}

/// Each module's functions the review touches, and which of the modules
/// that use it call each one: the ones whose code names it, at the end the
/// use is at (the start, for a use or function the review removes).
fn changed_functions(
    modules: &[Module],
    edges: &[Edge],
    used_by: &[Vec<usize>],
    base: &Snapshot,
    head: &Snapshot,
) -> Vec<Vec<Function>> {
    let mut names: HashMap<(bool, usize), BTreeSet<String>> = HashMap::new();
    let mut calls = |module: usize, before: bool, name: &str| -> bool {
        let m = &modules[module];
        let Some(lang) = language(&m.path) else {
            return false;
        };
        names
            .entry((before, module))
            .or_insert_with(|| {
                let text = if before {
                    base.files.get(m.old_path.as_ref().unwrap_or(&m.path))
                } else {
                    head.files.get(&m.path)
                };
                functions::idents(lang, text.map_or("", |t| t.as_str()))
            })
            .contains(name)
    };
    let mut out = vec![Vec::new(); modules.len()];
    for (i, m) in modules.iter().enumerate() {
        let Some(lang) = language(&m.path) else {
            continue;
        };
        if !m.status.is_touched() {
            continue;
        }
        let before = base
            .files
            .get(m.old_path.as_ref().unwrap_or(&m.path))
            .map(String::as_str);
        let after = head.files.get(&m.path).map(String::as_str);
        let after = if m.status == ModuleStatus::Removed {
            None
        } else {
            after
        };
        for change in functions::compare(lang, before, after) {
            let (def, status) = (change.def().clone(), change.status);
            let at = change
                .new
                .as_ref()
                .zip(after)
                .map(|(new, text)| functions::NameAt::find(text, new.name_at));
            let old_lines = change.old.as_ref().zip(before).map(|(d, t)| d.lines(t));
            let new_lines = change.new.as_ref().zip(after).map(|(d, t)| d.lines(t));
            let mut users = Vec::new();
            for &e in &used_by[i] {
                let edge = &edges[e];
                let before = edge.status == EdgeStatus::Removed || status == ModuleStatus::Removed;
                if calls(edge.from, before, &def.name) {
                    users.push(edge.from);
                }
            }
            users.dedup();
            out[i].push(Function {
                name: def.name,
                signature: def.signature,
                status,
                used_by: users,
                callers: functions::Callers::ByName(None),
                at,
                old_lines,
                new_lines,
            });
        }
    }
    out
}

/// Names each module by its path under its layer's folder, without the
/// extension: `Http/Endpoints` rather than
/// `server/src/Knitit.Api/Http/Endpoints.fs`. The folder is the fixed start
/// of the layer's glob that matched, or the folder all of the layer's
/// modules share, whichever is deeper. Two modules of a layer that would
/// get the same name keep the folder's last part: `Knitit.Cli/Program`.
fn label(modules: &mut [Module], config: &Config) {
    let mut by_layer: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, m) in modules.iter().enumerate() {
        by_layer.entry(m.layer).or_default().push(i);
    }
    for (&layer, members) in &by_layer {
        let dirs: Vec<Vec<&str>> = members
            .iter()
            .map(|&i| {
                let parts: Vec<&str> = modules[i].path.split('/').collect();
                parts[..parts.len() - 1].to_vec()
            })
            .collect();
        let mut common = dirs[0].len();
        for dir in &dirs[1..] {
            common = common.min(dir.iter().zip(&dirs[0]).take_while(|(a, b)| a == b).count());
        }
        let shared = dirs[0][..common].join("/");
        let named: Vec<(usize, String, String)> = members
            .iter()
            .map(|&i| {
                let path = &modules[i].path;
                let glob_root = config.root_in(layer, path);
                let root = if glob_root.len() > shared.len() {
                    glob_root
                } else {
                    shared.clone()
                };
                let rest = if root.is_empty() {
                    path.as_str()
                } else {
                    path.strip_prefix(&format!("{root}/")).unwrap_or(path)
                };
                (i, root, without_extension(rest).to_string())
            })
            .collect();
        for (i, root, name) in &named {
            let clash = named.iter().filter(|(_, _, other)| other == name).count() > 1;
            let folder = root.rsplit('/').next().unwrap_or("");
            modules[*i].label = if clash && !folder.is_empty() {
                format!("{folder}/{name}")
            } else {
                name.clone()
            };
        }
    }
}

fn without_extension(path: &str) -> &str {
    match path.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !stem.ends_with('/') && !ext.contains('/') => stem,
        _ => path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(files: &[(&str, &str)]) -> Snapshot {
        Snapshot {
            files: files
                .iter()
                .map(|(p, t)| (p.to_string(), t.to_string()))
                .collect(),
            all: files.iter().map(|(p, _)| p.to_string()).collect(),
        }
    }

    const CONFIG: &str = r#"
[[layer]]
name = "Api"
position = 1
paths = ["src/Api/**"]

[[layer]]
name = "Domain"
position = 2
paths = ["src/Domain/**"]
may_use = []
"#;

    #[test]
    fn labels_drop_the_layer_folder_and_keep_it_when_names_clash() {
        let config = Config::parse(
            "[[layer]]\nname='Entry'\nposition=1\npaths=['server/src/App.Api/**', 'server/src/App.Cli/**']\n[[layer]]\nname='Core'\nposition=2\npaths=['**/core/*.rs']\n",
        )
        .unwrap();
        let files = snapshot(&[
            ("server/src/App.Api/Http/Endpoints.fs", ""),
            ("server/src/App.Api/Program.fs", ""),
            ("server/src/App.Cli/Program.fs", ""),
            ("server/src/App.Cli/Args.fs", ""),
            ("crates/x/src/core/graph.rs", ""),
            ("crates/x/src/core/diff.rs", ""),
        ]);
        let arch = Arch::compare(&config, &files, &files, &BTreeMap::new());
        let labels: Vec<&str> = arch.modules.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Http/Endpoints",
                "App.Api/Program",
                "Args",
                "App.Cli/Program",
                "diff",
                "graph"
            ]
        );
    }

    #[test]
    fn compares_modules_and_edges_across_the_review() {
        let config = Config::parse(CONFIG).unwrap();
        let base = snapshot(&[
            (
                "src/Api/Routes.fs",
                "namespace App.Api\nmodule Routes =\n  let x = App.Domain.Mail.send\n",
            ),
            (
                "src/Domain/Mail.fs",
                "namespace App.Domain\nmodule Mail =\n  let send = 1\n",
            ),
            (
                "src/Domain/Old.fs",
                "namespace App.Domain\nmodule Old =\n  let y = 1\n",
            ),
            (
                "src/Domain/Name.fs",
                "namespace App.Domain\nmodule Name =\n  let y = 1\n",
            ),
        ]);
        let head = snapshot(&[
            (
                "src/Api/Routes.fs",
                "namespace App.Api\nmodule Routes =\n  let x = App.Domain.Clock.now\n",
            ),
            (
                "src/Domain/Mail.fs",
                "namespace App.Domain\nmodule Mail =\n  let send = 1\n",
            ),
            (
                "src/Domain/Clock.fs",
                "namespace App.Domain\nmodule Clock =\n  let now = App.Api.Routes.x\n",
            ),
            (
                "src/Domain/Naming/Name.fs",
                "namespace App.Domain\nmodule Name =\n  let y = 1\n",
            ),
        ]);
        let moves = BTreeMap::from([(
            "src/Domain/Name.fs".to_string(),
            "src/Domain/Naming/Name.fs".to_string(),
        )]);
        let arch = Arch::compare(&config, &base, &head, &moves);
        let summary: Vec<(&str, &str)> = arch
            .modules
            .iter()
            .map(|m| (m.label.as_str(), m.status.word()))
            .collect();
        assert_eq!(
            summary,
            [
                ("Routes", "changed"),
                ("Clock", "new"),
                ("Mail", "unchanged"),
                ("Naming/Name", "moved"),
                ("Old", "removed"),
            ]
        );
        let edges: Vec<(&str, &str, EdgeStatus, bool)> = arch
            .edges
            .iter()
            .map(|e| {
                (
                    arch.modules[e.from].label.as_str(),
                    arch.modules[e.to].label.as_str(),
                    e.status,
                    e.allowed,
                )
            })
            .collect();
        assert_eq!(
            edges,
            [
                ("Routes", "Clock", EdgeStatus::Added, true),
                ("Routes", "Mail", EdgeStatus::Removed, true),
                ("Clock", "Routes", EdgeStatus::Added, false),
            ]
        );
        assert_eq!(arch.violations().count(), 1);
    }
}
