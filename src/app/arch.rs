//! The architecture view (`ga`, `:arch`): the review drawn on the project's
//! layers. The bands show every layer at once; the focus view puts one
//! module in the middle with what uses it on the left and what it uses on
//! the right. Either one opens a module's changes in the diff. A config with
//! a view per app (a backend, a frontend) opens on the view the review
//! changes most, and `Tab` goes through the others.

use std::collections::BTreeMap;
use std::time::Instant;

use super::{App, ArchAction, Effect, Focus, Row};
use crate::arch::layout::{self, Bands, Filter};
use crate::arch::{Arch, Callers, ModuleStatus, ViewArch};
use crate::diff::LineKind;

/// Where the architecture is at.
#[derive(Debug, Default)]
pub enum ArchState {
    #[default]
    NotLoaded,
    Loading {
        job: u64,
        since: Instant,
    },
    /// The project has no `.rrrev/arch.toml`.
    Missing,
    Failed(String),
    /// Each view's architecture, in the config's order.
    Ready(Vec<ViewArch>),
}

/// The focus view's three columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    UsedBy,
    Center,
    Uses,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusView {
    pub center: usize,
    pub column: Column,
    /// The highlighted row of the side column, or, in the middle with the
    /// functions shown, the highlighted function.
    pub row: usize,
    /// The modules centred before, for going back.
    pub back: Vec<usize>,
}

/// Where a view was left, to come back to it there.
#[derive(Debug, Clone, Default)]
struct Saved {
    filter: Filter,
    selected: Option<usize>,
    focus: Option<FocusView>,
    scroll: u16,
}

#[derive(Debug, Default)]
pub struct ArchView {
    pub open: bool,
    pub state: ArchState,
    /// The view shown, by index into the views.
    pub view: usize,
    /// Where each view was left, by index; empty until views are switched.
    saved: Vec<Saved>,
    /// The view `:arch <name>` asked for while it was still loading.
    wanted: Option<String>,
    pub filter: Filter,
    /// Whether the boxes leave out the functions the review touches (`s`).
    pub hide_functions: bool,
    /// The selected module, by index into the architecture's modules.
    pub selected: Option<usize>,
    pub focus: Option<FocusView>,
    /// The bands laid out for a width, filter and whether functions are
    /// shown, kept until one of them changes.
    pub bands: Option<(u16, Filter, bool, Bands)>,
    /// The first row of the bands drawn.
    pub scroll: u16,
    /// The diff it was read for, to read it again once that changes.
    pub fingerprint: u64,
    /// Whether it shows the whole stack rather than the layer the cursor
    /// is in (`:arch all`, and `:arch layer` back).
    pub whole: bool,
    /// The layer it was read for, by section; `None` for the whole review.
    pub layer: Option<usize>,
    /// The job that read what's shown, so answers about an older read are
    /// dropped.
    pub job: u64,
}

/// A function to ask a language server for the references of, to know
/// which modules call it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallQuery {
    pub job: u64,
    pub view: usize,
    pub module: usize,
    pub function: usize,
    /// Its module's file, relative to the working folder.
    pub path: String,
    pub at: crate::arch::NameAt,
}

impl ArchView {
    /// The view shown.
    pub fn arch(&self) -> Option<&Arch> {
        self.views().get(self.view).map(|v| &v.arch)
    }

    /// Every view, once read.
    pub fn views(&self) -> &[ViewArch] {
        match &self.state {
            ArchState::Ready(views) => views,
            _ => &[],
        }
    }

    /// Shows view `to`, where it was left.
    fn switch(&mut self, to: usize) {
        if to == self.view || to >= self.views().len() {
            return;
        }
        self.saved.resize(self.views().len(), Saved::default());
        self.saved[self.view] = Saved {
            filter: self.filter,
            selected: self.selected,
            focus: self.focus.take(),
            scroll: self.scroll,
        };
        let back = std::mem::take(&mut self.saved[to]);
        self.view = to;
        self.filter = back.filter;
        self.selected = back.selected;
        self.focus = back.focus;
        self.scroll = back.scroll;
        self.bands = None;
    }

    /// `server (12 changed)`.
    pub fn view_summary(&self, view: usize) -> String {
        let v = &self.views()[view];
        format!("{} ({} changed)", v.name, v.arch.changed())
    }

    /// The bands for `width`, laid out again when the width or the filter
    /// changed, with the selection moved onto a shown module.
    pub fn bands(&mut self, width: u16) -> Option<&Bands> {
        let ArchState::Ready(views) = &self.state else {
            return None;
        };
        let arch = &views.get(self.view)?.arch;
        let functions = !self.hide_functions;
        let stale = !matches!(&self.bands, Some((w, f, fns, _)) if *w == width && *f == self.filter && *fns == functions);
        if stale {
            let shown = layout::visible(arch, self.filter);
            self.bands = Some((
                width,
                self.filter,
                functions,
                Bands::new(arch, &shown, width, functions),
            ));
        }
        let bands = &self.bands.as_ref()?.3;
        if self.selected.and_then(|m| bands.find(m)).is_none() {
            self.selected = bands.boxes.first().map(|b| b.module);
        }
        Some(bands)
    }

    /// The selected module's box.
    pub fn selected_box(&self) -> Option<usize> {
        let (_, _, _, bands) = self.bands.as_ref()?;
        bands.find(self.selected?)
    }

    /// The focus view's side columns: what uses the centre, and what it
    /// uses, each by layer, then name.
    pub fn columns(&self, center: usize) -> (Vec<usize>, Vec<usize>) {
        let Some(arch) = self.arch() else {
            return (Vec::new(), Vec::new());
        };
        let sorted = |mut list: Vec<usize>| {
            list.sort_by(|&a, &b| {
                let (a, b) = (&arch.modules[a], &arch.modules[b]);
                (a.layer, &a.label).cmp(&(b.layer, &b.label))
            });
            list.dedup();
            list
        };
        (
            sorted(arch.users_of(center).map(|(m, _)| m).collect()),
            sorted(arch.uses_of(center).map(|(m, _)| m).collect()),
        )
    }

    /// The module the focus view highlights.
    pub fn focused(&self) -> Option<usize> {
        let focus = self.focus.as_ref()?;
        let (users, uses) = self.columns(focus.center);
        match focus.column {
            Column::Center => Some(focus.center),
            Column::UsedBy => users.get(focus.row).copied(),
            Column::Uses => uses.get(focus.row).copied(),
        }
    }

    /// The functions of `module` the boxes list: none while they're hidden.
    pub fn functions_of(&self, module: usize) -> &[crate::arch::Function] {
        match self.arch() {
            Some(arch) if !self.hide_functions => &arch.functions[module],
            _ => &[],
        }
    }

    /// The focus view's highlighted function of the module in the middle.
    pub fn selected_function(&self) -> Option<usize> {
        let focus = self.focus.as_ref()?;
        let count = self.functions_of(focus.center).len();
        (focus.column == Column::Center && count > 0).then(|| focus.row.min(count - 1))
    }

    /// The module under the cursor, in whichever view is up.
    pub fn current(&self) -> Option<usize> {
        if self.focus.is_some() {
            self.focused()
        } else {
            self.selected
        }
    }
}

impl App {
    /// `ga` / `:arch`: opens the architecture view, reading it first when
    /// it hasn't been, or the diff has changed since.
    pub(super) fn open_arch(&mut self) {
        self.arch.open = true;
        let fresh = self.arch.fingerprint == self.diff.fingerprint()
            && self.arch.layer == self.arch_scope();
        match self.arch.state {
            ArchState::Loading { .. } => {}
            ArchState::Ready(_) | ArchState::Missing if fresh => {}
            _ => self.load_arch(),
        }
    }

    /// Reads the architecture again, in the background.
    pub(super) fn load_arch(&mut self) {
        let job = self.next_job;
        self.next_job += 1;
        self.arch.state = ArchState::Loading {
            job,
            since: Instant::now(),
        };
        self.arch.fingerprint = self.diff.fingerprint();
        self.arch.layer = self.arch_scope();
        self.arch.bands = None;
        let moves: BTreeMap<String, String> = self.diff.files[self.arch_files()]
            .iter()
            .filter_map(|f| match (&f.old_path, &f.new_path) {
                (Some(old), Some(new)) if old != new => Some((old.clone(), new.clone())),
                _ => None,
            })
            .collect();
        let span = self
            .arch
            .layer
            .and_then(|l| self.diff.sections[l].span.clone());
        self.effect = Some(Effect::LoadArch { job, moves, span });
    }

    /// The layer the view is about: the one the cursor is in, unless it
    /// was asked for the whole stack or the section isn't a layer that can
    /// be read on its own, like a change set.
    pub(super) fn arch_scope(&self) -> Option<usize> {
        if self.arch.whole {
            return None;
        }
        let layer = self.current_layer()?;
        self.diff.sections.get(layer)?.span.as_ref()?;
        Some(layer)
    }

    /// The diff's files the view covers: its layer's, or all of them.
    fn arch_files(&self) -> std::ops::Range<usize> {
        let count = self.diff.files.len();
        match self.arch.layer.and_then(|l| self.diff.sections.get(l)) {
            Some(s) => s.files.start.min(count)..s.files.end.min(count),
            None => 0..count,
        }
    }

    /// What the view covers, for its title: `layer 2 of 3`, or `whole
    /// stack`; nothing for a review without layers.
    pub fn arch_scope_label(&self) -> Option<String> {
        if !self.is_stack() {
            return None;
        }
        Some(match self.arch.layer {
            _ if self.in_commits() => "this commit".to_string(),
            Some(l) => format!("layer {} of {}", l + 1, self.diff.sections.len()),
            None => "whole stack".to_string(),
        })
    }

    /// `:arch [reload | all | layer | <view>]`.
    pub(super) fn arch_command(&mut self, args: &[&str]) {
        match args {
            [] => self.open_arch(),
            ["reload"] => {
                self.arch.open = true;
                self.load_arch();
            }
            ["all" | "layer"] if self.is_review_only() => {}
            ["all"] => {
                self.arch.whole = true;
                self.open_arch();
            }
            ["layer"] if !self.is_stack() => {
                self.message = Some("error: this review has no layers".to_string());
            }
            ["layer"] => {
                self.arch.whole = false;
                self.open_arch();
                if self.arch.layer.is_none() {
                    self.message = Some(
                        "Change sets can't be drawn one by one; showing the whole stack"
                            .to_string(),
                    );
                }
            }
            [name] => {
                self.open_arch();
                if matches!(self.arch.state, ArchState::Loading { .. }) {
                    self.arch.wanted = Some(name.to_string());
                } else {
                    self.show_arch_view(name);
                }
            }
            _ => {
                self.message =
                    Some("error: usage: :arch [reload | all | layer | <view>]".to_string())
            }
        }
    }

    /// Switches to the view called `name`, or says which there are.
    fn show_arch_view(&mut self, name: &str) {
        let views = self.arch.views();
        match views.iter().position(|v| v.name == name) {
            Some(to) => {
                self.arch.switch(to);
                self.message = Some(format!("Showing {}", self.arch.view_summary(to)));
            }
            None if views.len() > 1 => {
                let names: Vec<&str> = views.iter().map(|v| v.name.as_str()).collect();
                self.message = Some(format!(
                    "error: no view `{name}`; there's {}",
                    names.join(", ")
                ));
            }
            None => {
                self.message = Some(format!(
                    "error: no view `{name}`: {} has no [[view]]s",
                    crate::arch::config::PATH
                ))
            }
        }
    }

    /// Takes the architecture read for `job`: `None` when the project has
    /// no config. The first time, it opens on the view the review changes
    /// most; after, it stays on the one shown.
    pub fn finish_arch(&mut self, job: u64, result: anyhow::Result<Option<Vec<ViewArch>>>) {
        if !matches!(self.arch.state, ArchState::Loading { job: j, .. } if j == job) {
            return;
        }
        let shown = self
            .arch
            .views()
            .get(self.arch.view)
            .map(|v| v.name.clone());
        let views = match result {
            Ok(Some(views)) if !views.is_empty() => views,
            Ok(_) => {
                self.arch.state = ArchState::Missing;
                return;
            }
            Err(e) => {
                self.arch.state = ArchState::Failed(format!("{e:#}"));
                return;
            }
        };
        let again = shown
            .as_ref()
            .and_then(|name| views.iter().position(|v| &v.name == name));
        let busiest = (0..views.len())
            .max_by_key(|&i| (views[i].arch.changed(), std::cmp::Reverse(i)))
            .unwrap_or(0);
        self.arch.view = again.unwrap_or(busiest);
        // A module that's gone keeps no selection; other views start over.
        let modules = views[self.arch.view].arch.modules.len();
        if self.arch.selected.is_some_and(|m| m >= modules) || again.is_none() {
            self.arch.selected = None;
            self.arch.focus = None;
            self.arch.scroll = 0;
        }
        self.arch.saved.clear();
        self.arch.bands = None;
        self.arch.job = job;
        let count = views.len();
        self.arch.state = ArchState::Ready(views);
        self.apply_flow();
        if let Some(name) = self.arch.wanted.take() {
            self.show_arch_view(&name);
        } else if count > 1 && again.is_none() && self.arch.open {
            let others: Vec<String> = (0..count)
                .filter(|&i| i != self.arch.view)
                .map(|i| self.arch.view_summary(i))
                .collect();
            self.message = Some(format!(
                "Showing {} · Tab for {}",
                self.arch.view_summary(self.arch.view),
                others.join(", ")
            ));
        }
    }

    /// The functions to ask the language servers about, once the
    /// architecture is read: every one the review adds or changes. Each is
    /// marked as being asked about, `server` naming who'd answer for a
    /// path, `None` when nobody would, which says why.
    pub fn call_queries(
        &mut self,
        mut server: impl FnMut(&str) -> Result<String, String>,
    ) -> Vec<CallQuery> {
        let job = self.arch.job;
        let ArchState::Ready(views) = &mut self.arch.state else {
            return Vec::new();
        };
        let mut queries = Vec::new();
        for (view, v) in views.iter_mut().enumerate() {
            let arch = &mut v.arch;
            for (module, functions) in arch.functions.iter_mut().enumerate() {
                let path = &arch.modules[module].path;
                for (function, f) in functions.iter_mut().enumerate() {
                    // Each only once: not again when the view is read again
                    // with nothing new, nor while it's being asked about.
                    let (Some(at), Callers::ByName(None)) = (&f.at, &f.callers) else {
                        continue;
                    };
                    match server(path) {
                        Ok(name) => {
                            f.callers = Callers::Asking(name);
                            queries.push(CallQuery {
                                job,
                                view,
                                module,
                                function,
                                path: path.clone(),
                                at: at.clone(),
                            });
                        }
                        Err(why) => f.callers = Callers::ByName(Some(why)),
                    }
                }
            }
        }
        queries
    }

    /// A language server's answer about `query`'s function: the files
    /// referring to it, relative to the working folder, which become its
    /// callers; or why there's no answer, which leaves the ones found by
    /// name.
    pub fn finish_calls(
        &mut self,
        query: &CallQuery,
        answer: Result<(String, Vec<String>), String>,
    ) {
        if query.job != self.arch.job {
            return;
        }
        let ArchState::Ready(views) = &mut self.arch.state else {
            return;
        };
        let Some(arch) = views.get_mut(query.view).map(|v| &mut v.arch) else {
            return;
        };
        let modules: Vec<usize> = match &answer {
            Ok((_, paths)) => {
                let mut found: Vec<usize> = paths
                    .iter()
                    .filter_map(|p| {
                        arch.modules
                            .iter()
                            .position(|m| &m.path == p && m.status != ModuleStatus::Removed)
                    })
                    .filter(|&m| m != query.module)
                    .collect();
                found.sort_unstable();
                found.dedup();
                found
            }
            Err(_) => Vec::new(),
        };
        let Some(f) = arch
            .functions
            .get_mut(query.module)
            .and_then(|fs| fs.get_mut(query.function))
        else {
            return;
        };
        match answer {
            Ok((server, _)) => {
                f.used_by = modules;
                f.callers = Callers::Resolved(server);
            }
            Err(why) => f.callers = Callers::ByName(Some(why)),
        }
    }

    /// `Tab` / `S-Tab`: the next or previous view, where it was left.
    fn cycle_view(&mut self, forward: bool) {
        let count = self.arch.views().len();
        if count < 2 {
            self.message = Some(format!(
                "Only one view: [[view]]s in {} give each app its own",
                crate::arch::config::PATH
            ));
            return;
        }
        let to = if forward {
            (self.arch.view + 1) % count
        } else {
            (self.arch.view + count - 1) % count
        };
        self.arch.switch(to);
        self.message = Some(format!("Showing {}", self.arch.view_summary(to)));
    }

    pub fn arch_action(&mut self, action: ArchAction) {
        self.message = None;
        if self.arch.arch().is_none() {
            if matches!(action, ArchAction::Close) {
                self.arch.open = false;
            }
            return;
        }
        match action {
            ArchAction::NextView => return self.cycle_view(true),
            ArchAction::PrevView => return self.cycle_view(false),
            ArchAction::ToggleFunctions => return self.toggle_functions(),
            _ => {}
        }
        if self.arch.focus.is_some() {
            self.focus_action(action);
        } else {
            self.bands_action(action);
        }
    }

    fn bands_action(&mut self, action: ArchAction) {
        let step = |app: &mut App, dx: i32, dy: i32| {
            let Some(from) = app.arch.selected_box() else {
                return;
            };
            if let Some((_, _, _, bands)) = &app.arch.bands {
                let to = bands.step(from, dx, dy);
                app.arch.selected = Some(bands.boxes[to].module);
            }
        };
        match action {
            ArchAction::Left => step(self, -1, 0),
            ArchAction::Right => step(self, 1, 0),
            ArchAction::Up => step(self, 0, -1),
            ArchAction::Down => step(self, 0, 1),
            ArchAction::Enter => {
                if let Some(center) = self.arch.selected {
                    self.arch.focus = Some(FocusView {
                        center,
                        column: Column::Center,
                        row: 0,
                        back: Vec::new(),
                    });
                }
            }
            ArchAction::OpenDiff => self.open_module_diff(self.arch.selected),
            ArchAction::ToggleReviewed => self.toggle_module_reviewed(self.arch.selected),
            ArchAction::Filter => {
                self.arch.filter = self.arch.filter.next();
                self.arch.scroll = 0;
                self.message = Some(format!("Showing {}", self.arch.filter.describe()));
            }
            ArchAction::Back
            | ArchAction::NextView
            | ArchAction::PrevView
            | ArchAction::ToggleFunctions => {}
            ArchAction::Close => self.arch.open = false,
        }
    }

    fn focus_action(&mut self, action: ArchAction) {
        let Some(focus) = self.arch.focus.clone() else {
            return;
        };
        let (users, uses) = self.arch.columns(focus.center);
        let fns = self.arch.functions_of(focus.center);
        let functions = fns.len();
        // Across the gap, onto what's joined to the highlighted one: from a
        // function to the first module calling it, and back.
        let first_user = self
            .arch
            .selected_function()
            .and_then(|f| users.iter().position(|u| fns[f].used_by.contains(u)))
            .unwrap_or(0);
        let first_called = match (focus.column, users.get(focus.row)) {
            (Column::UsedBy, Some(user)) => fns
                .iter()
                .position(|f| f.used_by.contains(user))
                .unwrap_or(0),
            _ => 0,
        };
        let side_len = |column| match column {
            Column::UsedBy => users.len(),
            Column::Uses => uses.len(),
            Column::Center => functions.max(1),
        };
        let mut next = focus.clone();
        match action {
            ArchAction::Up => next.row = next.row.saturating_sub(1),
            ArchAction::Down => {
                next.row = (next.row + 1).min(side_len(next.column).saturating_sub(1))
            }
            ArchAction::Left => {
                next.column = match focus.column {
                    Column::Uses => Column::Center,
                    Column::Center if !users.is_empty() => Column::UsedBy,
                    other => other,
                };
                next.row = if focus.column == Column::Center {
                    first_user
                } else {
                    0
                };
            }
            ArchAction::Right => {
                next.column = match focus.column {
                    Column::UsedBy => Column::Center,
                    Column::Center if !uses.is_empty() => Column::Uses,
                    other => other,
                };
                next.row = if focus.column == Column::UsedBy {
                    first_called
                } else {
                    0
                };
            }
            ArchAction::Enter => match self.arch.focused() {
                Some(m) if focus.column != Column::Center => {
                    next.back.push(focus.center);
                    next.center = m;
                    next.column = Column::Center;
                    next.row = 0;
                }
                _ => match self.arch.selected_function() {
                    Some(f) => return self.open_function_diff(focus.center, f),
                    None => return self.open_module_diff(Some(focus.center)),
                },
            },
            ArchAction::OpenDiff => return self.open_module_diff(self.arch.focused()),
            ArchAction::ToggleReviewed => return self.toggle_module_reviewed(self.arch.focused()),
            ArchAction::Filter
            | ArchAction::NextView
            | ArchAction::PrevView
            | ArchAction::ToggleFunctions => {}
            ArchAction::Back => match next.back.pop() {
                Some(previous) => {
                    next.center = previous;
                    next.column = Column::Center;
                    next.row = 0;
                }
                None => {
                    self.leave_focus();
                    return;
                }
            },
            ArchAction::Close => {
                self.leave_focus();
                return;
            }
        }
        if next.column == Column::Center && functions == 0 {
            next.row = 0;
        }
        self.arch.focus = Some(next);
    }

    /// `s`: shows or hides the functions the review touches, in the boxes.
    fn toggle_functions(&mut self) {
        self.arch.hide_functions = !self.arch.hide_functions;
        self.message = Some(
            if self.arch.hide_functions {
                "Functions hidden · s shows them"
            } else {
                "Showing the functions the review touches · s hides them"
            }
            .to_string(),
        );
    }

    /// Back from the focus view to the bands, on the module it was centred on.
    fn leave_focus(&mut self) {
        if let Some(focus) = self.arch.focus.take() {
            self.arch.selected = Some(focus.center);
            // Shown even when the filter would hide it.
            if self.arch.selected_box().is_none() {
                self.arch.filter = Filter::All;
            }
        }
    }

    /// The diff's files that are `module`: in the view's layer, or in
    /// every layer when it shows the whole stack.
    pub fn module_files(&self, module: usize) -> Vec<usize> {
        let Some(arch) = self.arch.arch() else {
            return Vec::new();
        };
        let m = &arch.modules[module];
        self.arch_files()
            .filter(|&f| {
                let file = &self.diff.files[f];
                let path = Some(m.path.as_str());
                file.new_path.as_deref() == path || file.old_path.as_deref() == path
            })
            .collect()
    }

    /// How far the review of `module`'s changes is.
    pub fn module_progress(&self, module: usize) -> super::Progress {
        self.module_files(module)
            .into_iter()
            .map(|f| self.file_progress(f))
            .fold(
                super::Progress {
                    reviewed: 0,
                    total: 0,
                },
                |a, p| super::Progress {
                    reviewed: a.reviewed + p.reviewed,
                    total: a.total + p.total,
                },
            )
    }

    /// `o`, or `Enter` on the focused module: its first change, in the diff.
    fn open_module_diff(&mut self, module: Option<usize>) {
        let Some(module) = module else {
            return;
        };
        let Some(arch) = self.arch.arch() else {
            return;
        };
        let label = arch.modules[module].label.clone();
        let unchanged = arch.modules[module].status == ModuleStatus::Unchanged;
        let Some(&file) = self.module_files(module).first() else {
            self.message = Some(if unchanged {
                format!("{label} isn't changed in this review")
            } else {
                format!("{label} has no changes to show")
            });
            return;
        };
        self.arch.selected = Some(module);
        self.arch.open = false;
        self.focus = Focus::Diff;
        self.collapsed[file] = false;
        let first_hunk = !self.diff.files[file].hunks.is_empty();
        if first_hunk {
            self.unfold_hunk(file, 0);
        }
        self.rebuild_rows();
        let stops = self.stops(
            |row| match row {
                Row::Hunk { file: f, hunk: 0 } => *f == file,
                Row::File { file: f } => !first_hunk && *f == file,
                _ => false,
            },
            |_| false,
        );
        if let Some(&(page, row)) = stops.first() {
            self.open_page(page, row);
            self.scroll = row;
        }
    }

    /// `Enter` on a function in the focus view: its first change in the
    /// diff, or, when the review changes none of its lines (a new
    /// file's), its first line the diff shows.
    fn open_function_diff(&mut self, module: usize, function: usize) {
        let Some(f) = self
            .arch
            .arch()
            .and_then(|a| a.functions.get(module)?.get(function))
            .cloned()
        else {
            return;
        };
        let within = |no: Option<u32>, lines: Option<(u32, u32)>| matches!((no, lines), (Some(n), Some((a, b))) if a <= n && n <= b);
        let mut changed = None;
        let mut shown = None;
        'files: for file in self.module_files(module) {
            for hunk in 0..self.diff.files[file].hunks.len() {
                for (i, l) in self.hunk(file, hunk).lines.iter().enumerate() {
                    let at = Some((file, hunk, i));
                    match l.kind {
                        LineKind::Added if within(l.new_no, f.new_lines) => changed = at,
                        LineKind::Removed if within(l.old_no, f.old_lines) => changed = at,
                        LineKind::Context if shown.is_none() && within(l.new_no, f.new_lines) => {
                            shown = at
                        }
                        _ => {}
                    }
                    if changed.is_some() {
                        break 'files;
                    }
                }
            }
        }
        let Some((file, hunk, line)) = changed.or(shown) else {
            self.message = Some(format!("{} isn't in the diff", f.name));
            return;
        };
        self.arch.selected = Some(module);
        self.arch.open = false;
        self.focus = Focus::Diff;
        self.unfold_hunk(file, hunk);
        self.rebuild_rows();
        // On the line, or on its hunk when the line is folded away, as
        // plumbing is.
        let stops = self.stops(
            |row| match *row {
                Row::Line {
                    file: f,
                    hunk: h,
                    line: l,
                } => (f, h, l) == (file, hunk, line),
                _ => false,
            },
            |_| false,
        );
        let stops = if stops.is_empty() {
            self.stops(
                |row| matches!(*row, Row::Hunk { file: f, hunk: h } if (f, h) == (file, hunk)),
                |_| false,
            )
        } else {
            stops
        };
        if let Some(&(page, row)) = stops.first() {
            self.open_page(page, row);
            self.column = 0;
            self.scroll = row.saturating_sub(self.viewport_height / 2);
        }
    }

    /// `r`: marks all of a module's changes reviewed, or all not.
    fn toggle_module_reviewed(&mut self, module: Option<usize>) {
        if self.is_review_only() {
            return;
        }
        let Some(module) = module else {
            return;
        };
        let hunks: Vec<(usize, usize)> = self
            .module_files(module)
            .into_iter()
            .flat_map(|f| (0..self.diff.files[f].hunks.len()).map(move |h| (f, h)))
            .collect();
        if hunks.is_empty() {
            self.message = Some("Nothing to review in this module".to_string());
            return;
        }
        let reviewed = hunks.iter().all(|&(f, h)| self.is_reviewed(f, h));
        self.set_hunks_reviewed(&hunks, !reviewed);
        self.rebuild_rows();
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;
    use crate::arch::{Config, Snapshot};

    /// `src/a.py` uses `src/b.py`, which uses `lib/c.py`; the review
    /// changes `a` and `b`: in `b`, `send`, which `a` calls, and a new
    /// `other`.
    fn app_with_arch() -> App {
        // `b`'s hunks: `send`'s new body, and `other`.
        let mut app = app_with(vec![
            file("src/a.py", &[2]),
            file_at("src/b.py", &[(3, "    return 2"), (5, "def other():")]),
        ]);
        let config = Config::parse(
            "[[layer]]\nname='App'\nposition=1\npaths=['src/**']\n[[layer]]\nname='Lib'\nposition=2\npaths=['lib/**']\n",
        )
        .unwrap();
        let snapshot = |a: &str, b: &str| {
            let files: BTreeMap<String, String> =
                [("src/a.py", a), ("src/b.py", b), ("lib/c.py", "")]
                    .iter()
                    .map(|(p, t)| (p.to_string(), t.to_string()))
                    .collect();
            Snapshot {
                all: files.keys().cloned().collect(),
                files,
            }
        };
        let arch = Arch::compare(
            &config,
            &snapshot("import b\n", "import c\ndef send(x):\n    return 1\n"),
            &snapshot(
                "import b\nb.send(1)\n",
                "import c\ndef send(x):\n    return 2\n\ndef other():\n    pass\n",
            ),
            &BTreeMap::new(),
        );
        app.update(super::super::Action::OpenArch);
        let Some(Effect::LoadArch { job, .. }) = app.effect.take() else {
            panic!("no load");
        };
        app.finish_arch(
            job,
            Ok(Some(vec![ViewArch {
                name: String::new(),
                arch,
            }])),
        );
        app.arch.bands(80);
        app
    }

    fn label(app: &App, module: Option<usize>) -> String {
        app.arch.arch().unwrap().modules[module.unwrap()]
            .label
            .clone()
    }

    #[test]
    fn opens_on_the_first_module_and_walks_the_bands() {
        let mut app = app_with_arch();
        assert!(app.arch.open);
        assert_eq!(label(&app, app.arch.selected), "a");
        app.arch_action(ArchAction::Right);
        assert_eq!(label(&app, app.arch.selected), "b");
        app.arch_action(ArchAction::Down);
        assert_eq!(label(&app, app.arch.selected), "c");
        app.arch_action(ArchAction::Up);
        assert_eq!(
            app.arch
                .selected_box()
                .map(|b| app.arch.bands.as_ref().unwrap().3.boxes[b].tier),
            Some(0)
        );
    }

    #[test]
    fn focus_walks_uses_and_comes_back() {
        let mut app = app_with_arch();
        app.arch_action(ArchAction::Right);
        app.arch_action(ArchAction::Enter);
        let focus = app.arch.focus.clone().unwrap();
        assert_eq!(label(&app, Some(focus.center)), "b");
        // a uses b; b uses c.
        app.arch_action(ArchAction::Left);
        assert_eq!(label(&app, app.arch.focused()), "a");
        app.arch_action(ArchAction::Right);
        app.arch_action(ArchAction::Right);
        assert_eq!(label(&app, app.arch.focused()), "c");
        app.arch_action(ArchAction::Enter);
        assert_eq!(
            label(&app, Some(app.arch.focus.as_ref().unwrap().center)),
            "c"
        );
        app.arch_action(ArchAction::Back);
        assert_eq!(
            label(&app, Some(app.arch.focus.as_ref().unwrap().center)),
            "b"
        );
        app.arch_action(ArchAction::Close);
        assert!(app.arch.focus.is_none());
        assert_eq!(label(&app, app.arch.selected), "b");
    }

    #[test]
    fn opens_a_modules_changes_and_marks_them_reviewed() {
        let mut app = app_with_arch();
        app.arch_action(ArchAction::Right);
        assert_eq!(app.module_progress(app.arch.selected.unwrap()).total, 2);
        app.arch_action(ArchAction::ToggleReviewed);
        assert!(
            app.module_progress(app.arch.selected.unwrap())
                .is_complete()
        );
        app.arch_action(ArchAction::OpenDiff);
        assert!(!app.arch.open);
        assert_eq!(app.current_file(), Some(1));
        // `c` isn't changed, so there's nothing to open.
        app.update(super::super::Action::OpenArch);
        assert!(app.effect.is_none(), "still fresh: nothing to read again");
        app.arch_action(ArchAction::Down);
        app.arch_action(ArchAction::OpenDiff);
        assert!(app.arch.open);
        assert_eq!(
            app.message.as_deref(),
            Some("c isn't changed in this review")
        );
    }

    #[test]
    fn functions_show_in_the_boxes_and_the_focus_walks_them() {
        let mut app = app_with_arch();
        let bands = &app.arch.bands.as_ref().unwrap().3;
        let heights: Vec<u16> = bands.boxes.iter().map(|b| b.height).collect();
        // `a` defines nothing; `b` lists `send` and `other`.
        assert_eq!(
            heights,
            [
                layout::BOX_HEIGHT,
                layout::BOX_HEIGHT + 2,
                layout::BOX_HEIGHT
            ]
        );
        app.arch_action(ArchAction::Right);
        app.arch_action(ArchAction::Enter);
        let b = app.arch.focus.as_ref().unwrap().center;
        let names: Vec<&str> = app
            .arch
            .functions_of(b)
            .iter()
            .map(|f| f.name.as_str())
            .collect();
        assert_eq!(names, ["send", "other"]);
        assert_eq!(app.arch.selected_function(), Some(0));
        app.arch_action(ArchAction::Down);
        assert_eq!(app.arch.selected_function(), Some(1));
        app.arch_action(ArchAction::Down);
        assert_eq!(app.arch.selected_function(), Some(1));
        // From `send`, across to the module calling it, and back onto it.
        app.arch_action(ArchAction::Up);
        app.arch_action(ArchAction::Left);
        assert_eq!(label(&app, app.arch.focused()), "a");
        app.arch_action(ArchAction::Right);
        assert_eq!(app.arch.selected_function(), Some(0));
        assert_eq!(
            app.arch.functions_of(b)[0]
                .used_by
                .iter()
                .map(|&m| label(&app, Some(m)))
                .collect::<Vec<_>>(),
            ["a"]
        );
        // `s` hides them, and the boxes shrink back.
        app.arch_action(ArchAction::ToggleFunctions);
        assert!(app.arch.functions_of(b).is_empty());
        assert_eq!(app.arch.selected_function(), None);
        app.arch_action(ArchAction::Close);
        app.arch.bands(80);
        let bands = &app.arch.bands.as_ref().unwrap().3;
        assert!(bands.boxes.iter().all(|b| b.height == layout::BOX_HEIGHT));
    }

    #[test]
    fn a_language_servers_references_replace_the_callers_found_by_name() {
        let mut app = app_with_arch();
        let b = 1;
        let queries = app.call_queries(|path| {
            if path.ends_with(".py") {
                Ok("pyright".to_string())
            } else {
                Err("no server".to_string())
            }
        });
        // `send` and `other` in `b`; `a` defines nothing.
        assert_eq!(queries.len(), 2);
        let send = &queries[0];
        assert_eq!((send.module, send.function), (b, 0));
        assert_eq!(send.at.line, 1);
        assert_eq!(&send.at.text[send.at.column..send.at.column + 4], "send");
        let functions = |app: &App| app.arch.arch().unwrap().functions[b].clone();
        assert_eq!(
            functions(&app)[0].callers,
            Callers::Asking("pyright".into())
        );
        assert!(
            app.call_queries(|_| Ok("x".into())).is_empty(),
            "asked once"
        );

        // The server finds `send` only in its own file and `lib/c.py`.
        app.finish_calls(
            send,
            Ok(("pyright".into(), vec!["src/b.py".into(), "lib/c.py".into()])),
        );
        let send_now = &functions(&app)[0];
        assert_eq!(send_now.callers, Callers::Resolved("pyright".into()));
        assert_eq!(
            send_now
                .used_by
                .iter()
                .map(|&m| label(&app, Some(m)))
                .collect::<Vec<_>>(),
            ["c"]
        );
        // No answer keeps the names, saying why.
        app.finish_calls(&queries[1], Err("pyright stopped".into()));
        assert_eq!(
            functions(&app)[1].callers,
            Callers::ByName(Some("pyright stopped".into()))
        );
        // An answer about an older read is dropped.
        let mut old = queries[0].clone();
        old.job += 100;
        app.finish_calls(&old, Ok(("pyright".into(), Vec::new())));
        assert_eq!(functions(&app)[0].used_by.len(), 1);
    }

    #[test]
    fn enter_on_a_function_opens_its_change_and_o_the_files() {
        let mut app = app_with_arch();
        app.arch_action(ArchAction::Right);
        app.arch_action(ArchAction::Enter);
        app.arch_action(ArchAction::Down);
        // `other`, in `b`'s second hunk.
        app.arch_action(ArchAction::Enter);
        assert!(!app.arch.open);
        assert_eq!(
            app.current_row(),
            Some(Row::Line {
                file: 1,
                hunk: 1,
                line: 0
            })
        );
        app.update(super::super::Action::OpenArch);
        assert!(app.arch.focus.is_some(), "back where it was left");
        app.arch_action(ArchAction::Up);
        app.arch_action(ArchAction::Enter);
        assert_eq!(
            app.current_row(),
            Some(Row::Line {
                file: 1,
                hunk: 0,
                line: 0
            })
        );
        // `o` still opens the file's first change.
        app.update(super::super::Action::OpenArch);
        app.arch_action(ArchAction::Down);
        app.arch_action(ArchAction::OpenDiff);
        assert_eq!(app.current_row().and_then(Row::hunk), Some(0));
    }

    /// A server view the review changes one module of, and a client view it
    /// changes two of.
    fn app_with_views() -> App {
        let mut app = app_with(vec![
            file("server/a.py", &[1]),
            file("client/b.py", &[1]),
            file("client/c.py", &[1]),
        ]);
        let project = crate::arch::Project::parse(
            "[[view]]\nname='server'\n[[view.layer]]\nname='Core'\nposition=1\npaths=['server/**']\n[[view]]\nname='client'\n[[view.layer]]\nname='Pages'\nposition=1\npaths=['client/**']\n",
        )
        .unwrap();
        let snapshot = |text: &str| {
            let files: BTreeMap<String, String> =
                ["server/a.py", "server/z.py", "client/b.py", "client/c.py"]
                    .iter()
                    .map(|p| (p.to_string(), text.to_string()))
                    .collect();
            Snapshot {
                all: files.keys().cloned().collect(),
                files,
            }
        };
        let mut base = snapshot("");
        let head = snapshot("x = 1\n");
        // `z` stays as it was.
        base.files.insert("server/z.py".into(), "x = 1\n".into());
        let views = ViewArch::compare_all(&project, &base, &head, &BTreeMap::new());
        app.update(super::super::Action::OpenArch);
        let Some(Effect::LoadArch { job, .. }) = app.effect.take() else {
            panic!("no load");
        };
        app.finish_arch(job, Ok(Some(views)));
        app.arch.bands(80);
        app
    }

    #[test]
    fn opens_on_the_view_with_most_changes_and_tab_switches() {
        let mut app = app_with_views();
        assert_eq!(app.arch.views()[app.arch.view].name, "client");
        assert_eq!(
            app.message.as_deref(),
            Some("Showing client (2 changed) · Tab for server (1 changed)")
        );
        app.arch_action(ArchAction::Right);
        assert_eq!(label(&app, app.arch.selected), "c");
        app.arch_action(ArchAction::NextView);
        assert_eq!(app.arch.views()[app.arch.view].name, "server");
        app.arch.bands(80);
        assert_eq!(label(&app, app.arch.selected), "a");
        // Back where it was left.
        app.arch_action(ArchAction::PrevView);
        app.arch.bands(80);
        assert_eq!(label(&app, app.arch.selected), "c");
    }

    #[test]
    fn arch_command_names_a_view() {
        let mut app = app_with_views();
        command(&mut app, "arch server");
        assert_eq!(app.arch.views()[app.arch.view].name, "server");
        command(&mut app, "arch docs");
        assert_eq!(
            app.message.as_deref(),
            Some("error: no view `docs`; there's server, client")
        );
    }

    /// A stack of two layers: the first changes `src/a.py`; the second
    /// changes it again and moves `src/old.py` to `src/b.py`.
    fn stacked_app_with_arch() -> App {
        use crate::diff::{Diff, Point, Span};
        let mut moved = file("src/b.py", &[1]);
        moved.old_path = Some("src/old.py".into());
        let span = |old: &str, new: &str| Span {
            old: Point::Tree(Some(old.into())),
            new: Point::Tree(Some(new.into())),
        };
        let diff = Diff::sectioned(vec![
            ("one".into(), String::new(), vec![file("src/a.py", &[1])]),
            (
                "two".into(),
                String::new(),
                vec![file("src/a.py", &[1]), moved],
            ),
        ])
        .with_spans(vec![span("t0", "t1"), span("t1", "t2")]);
        App::new(String::new(), diff, crate::review::ReviewState::default())
    }

    /// Takes the load `app` asked for, answering it with `src/a.py` and
    /// `src/b.py`; gives back the span it asked for and its moves.
    fn answer_load(app: &mut App) -> (Option<crate::diff::Span>, BTreeMap<String, String>) {
        let Some(Effect::LoadArch { job, moves, span }) = app.effect.take() else {
            panic!("no load");
        };
        let config =
            Config::parse("[[layer]]\nname='App'\nposition=1\npaths=['src/**']\n").unwrap();
        let files: BTreeMap<String, String> = [("src/a.py", ""), ("src/b.py", "")]
            .iter()
            .map(|(p, t)| (p.to_string(), t.to_string()))
            .collect();
        let snapshot = Snapshot {
            all: files.keys().cloned().collect(),
            files,
        };
        let arch = Arch::compare(&config, &Snapshot::default(), &snapshot, &BTreeMap::new());
        let views = vec![ViewArch {
            name: String::new(),
            arch,
        }];
        app.finish_arch(job, Ok(Some(views)));
        (span, moves)
    }

    fn files_of(app: &App, path: &str) -> Vec<usize> {
        let arch = app.arch.arch().unwrap();
        let module = arch.modules.iter().position(|m| m.path == path).unwrap();
        app.module_files(module)
    }

    #[test]
    fn a_stack_shows_the_layer_the_cursor_is_in_or_all_of_it() {
        let mut app = stacked_app_with_arch();
        app.update(super::super::Action::OpenArch);
        let (span, moves) = answer_load(&mut app);
        assert_eq!(span, app.diff.sections[0].span);
        assert!(moves.is_empty());
        assert_eq!(app.arch_scope_label().as_deref(), Some("layer 1 of 2"));
        assert_eq!(files_of(&app, "src/a.py"), [0]);

        // Another layer reads it again, for that layer.
        app.arch_action(ArchAction::Close);
        app.update(super::super::Action::NextLayer(1));
        app.update(super::super::Action::OpenArch);
        let (span, moves) = answer_load(&mut app);
        assert_eq!(span, app.diff.sections[1].span);
        assert_eq!(
            moves.into_iter().collect::<Vec<_>>(),
            [("src/old.py".to_string(), "src/b.py".to_string())]
        );
        assert_eq!(app.arch_scope_label().as_deref(), Some("layer 2 of 2"));
        assert_eq!(files_of(&app, "src/a.py"), [1]);

        // The same layer again needs no reading.
        app.arch_action(ArchAction::Close);
        app.update(super::super::Action::OpenArch);
        assert!(app.effect.is_none());

        command(&mut app, "arch all");
        let (span, moves) = answer_load(&mut app);
        assert_eq!(span, None);
        assert_eq!(moves.len(), 1);
        assert_eq!(app.arch_scope_label().as_deref(), Some("whole stack"));
        assert_eq!(files_of(&app, "src/a.py"), [0, 1]);

        // It stays on the whole stack until asked back.
        app.arch_action(ArchAction::Close);
        app.update(super::super::Action::NextLayer(1));
        app.update(super::super::Action::OpenArch);
        assert!(app.effect.is_none());
        command(&mut app, "arch layer");
        let (span, _) = answer_load(&mut app);
        assert_eq!(span, app.diff.sections[1].span);
    }

    #[test]
    fn arch_layer_needs_a_stack() {
        let mut app = app_with(vec![file("src/a.py", &[1])]);
        command(&mut app, "arch layer");
        assert_eq!(
            app.message.as_deref(),
            Some("error: this review has no layers")
        );
        app.update(super::super::Action::OpenArch);
        let (span, _) = answer_load(&mut app);
        assert_eq!(span, None);
        assert_eq!(app.arch_scope_label(), None);
    }
}
