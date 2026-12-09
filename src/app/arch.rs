//! The architecture view (`ga`, `:arch`): the review drawn on the project's
//! layers. The bands show every layer at once; the focus view puts one
//! module in the middle with what uses it on the left and what it uses on
//! the right. Either one opens a module's changes in the diff. A config with
//! a view per app (a backend, a frontend) opens on the view the review
//! changes most, and `Tab` goes through the others.

use std::collections::BTreeMap;
use std::time::Instant;

use super::{App, ArchAction, Effect, Row};
use crate::arch::layout::{self, Bands, Filter};
use crate::arch::{Arch, ModuleStatus, ViewArch};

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
    /// The highlighted row of the side column.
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
    /// The selected module, by index into the architecture's modules.
    pub selected: Option<usize>,
    pub focus: Option<FocusView>,
    /// The bands laid out for a width and filter, kept until either changes.
    pub bands: Option<(u16, Filter, Bands)>,
    /// The first row of the bands drawn.
    pub scroll: u16,
    /// The diff it was read for, to read it again once that changes.
    pub fingerprint: u64,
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
        let stale = !matches!(&self.bands, Some((w, f, _)) if *w == width && *f == self.filter);
        if stale {
            let shown = layout::visible(arch, self.filter);
            self.bands = Some((width, self.filter, Bands::new(arch, &shown, width)));
        }
        let bands = &self.bands.as_ref()?.2;
        if self.selected.and_then(|m| bands.find(m)).is_none() {
            self.selected = bands.boxes.first().map(|b| b.module);
        }
        Some(bands)
    }

    /// The selected module's box.
    pub fn selected_box(&self) -> Option<usize> {
        let (_, _, bands) = self.bands.as_ref()?;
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
        let fresh = self.arch.fingerprint == self.diff.fingerprint();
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
        self.arch.bands = None;
        let moves: BTreeMap<String, String> = self
            .diff
            .files
            .iter()
            .filter_map(|f| match (&f.old_path, &f.new_path) {
                (Some(old), Some(new)) if old != new => Some((old.clone(), new.clone())),
                _ => None,
            })
            .collect();
        self.effect = Some(Effect::LoadArch { job, moves });
    }

    /// `:arch [reload | <view>]`.
    pub(super) fn arch_command(&mut self, args: &[&str]) {
        match args {
            [] => self.open_arch(),
            ["reload"] => {
                self.arch.open = true;
                self.load_arch();
            }
            [name] => {
                self.open_arch();
                if matches!(self.arch.state, ArchState::Loading { .. }) {
                    self.arch.wanted = Some(name.to_string());
                } else {
                    self.show_arch_view(name);
                }
            }
            _ => self.message = Some("error: usage: :arch [reload | <view>]".to_string()),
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
        let count = views.len();
        self.arch.state = ArchState::Ready(views);
        if let Some(name) = self.arch.wanted.take() {
            self.show_arch_view(&name);
        } else if count > 1 && again.is_none() {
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
            if let Some((_, _, bands)) = &app.arch.bands {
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
            ArchAction::Back | ArchAction::NextView | ArchAction::PrevView => {}
            ArchAction::Close => self.arch.open = false,
        }
    }

    fn focus_action(&mut self, action: ArchAction) {
        let Some(focus) = self.arch.focus.clone() else {
            return;
        };
        let (users, uses) = self.arch.columns(focus.center);
        let side_len = |column| match column {
            Column::UsedBy => users.len(),
            Column::Uses => uses.len(),
            Column::Center => 1,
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
                next.row = 0;
            }
            ArchAction::Right => {
                next.column = match focus.column {
                    Column::UsedBy => Column::Center,
                    Column::Center if !uses.is_empty() => Column::Uses,
                    other => other,
                };
                next.row = 0;
            }
            ArchAction::Enter => match self.arch.focused() {
                Some(m) if focus.column != Column::Center => {
                    next.back.push(focus.center);
                    next.center = m;
                    next.column = Column::Center;
                    next.row = 0;
                }
                _ => return self.open_module_diff(Some(focus.center)),
            },
            ArchAction::OpenDiff => return self.open_module_diff(self.arch.focused()),
            ArchAction::ToggleReviewed => return self.toggle_module_reviewed(self.arch.focused()),
            ArchAction::Filter | ArchAction::NextView | ArchAction::PrevView => {}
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
        if next.column == Column::Center {
            next.row = 0;
        }
        self.arch.focus = Some(next);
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

    /// The diff's files that are `module`, in every layer of a stack.
    pub fn module_files(&self, module: usize) -> Vec<usize> {
        let Some(arch) = self.arch.arch() else {
            return Vec::new();
        };
        let m = &arch.modules[module];
        (0..self.diff.files.len())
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

    /// `r`: marks all of a module's changes reviewed, or all not.
    fn toggle_module_reviewed(&mut self, module: Option<usize>) {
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
    /// changes `a` and `b`.
    fn app_with_arch() -> App {
        let mut app = app_with(vec![file("src/a.py", &[2]), file("src/b.py", &[1, 1])]);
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
            &snapshot("import b\n", "import c\n"),
            &snapshot("import b\nx = 1\n", "import c\ny = 2\n"),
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
                .map(|b| app.arch.bands.as_ref().unwrap().2.boxes[b].tier),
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
}
