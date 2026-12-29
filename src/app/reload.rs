//! Picking the diff up again after the files changed under it, as they do
//! when Neovim edits one from the file view, or another window does while
//! rrrev watches.

use std::collections::HashMap;

use super::file_view::{FileView, marks};
use super::{App, Mode, Row, View};
use crate::diff::{Diff, HunkId, Side, Source};

impl App {
    /// The diff as it is now, and the text of the file the file view is on
    /// (`None` if it's gone). Everything that hangs off the old diff's
    /// files and hunks is rebuilt from the new one, as a fresh start would;
    /// the review itself is kept by hunk id. The file view and the diff's
    /// cursor stay where they were, as near as the new text allows.
    /// Whether anything changed.
    pub fn reload(&mut self, diff: Diff, file: Option<Source>) -> bool {
        let diff_changed = self.reload_diff(diff);
        let file_changed = self.file_view.is_some() && self.reload_file(file);
        diff_changed || file_changed
    }

    /// The diff as it is now, if it's any different. The file view keeps
    /// its text but has its marks redone from the new diff. Whether it was
    /// different.
    pub fn reload_diff(&mut self, diff: Diff) -> bool {
        if self.diff.fingerprint() == diff.fingerprint() {
            return false;
        }
        self.replace_diff(diff);
        if let Some(view) = self.file_view.take() {
            let lines = view.lines.clone();
            self.reopen_file_view(view, lines);
        }
        true
    }

    /// The text of the file the file view is on now, or `None` if it's
    /// gone, which closes the view. Whether it changed.
    pub fn reload_file(&mut self, file: Option<Source>) -> bool {
        let Some(view) = self.file_view.take() else {
            return false;
        };
        let Some(lines) = file else {
            self.message = Some(format!("{} is gone", view.path));
            return true;
        };
        let changed = lines != view.lines;
        self.reopen_file_view(view, lines);
        changed
    }

    /// Whether a reload can go ahead without pulling something out from
    /// under the user: not while they type, select, or have a pop-up,
    /// prompt or page open over the diff, all of which a rebuild would
    /// close or point at the wrong rows. Nor while a commit is on screen in
    /// the review's place.
    pub fn can_reload(&self) -> bool {
        !self.in_commits() && self.is_undisturbed()
    }

    /// Whether nothing is being typed, selected or asked over the diff.
    pub(super) fn is_undisturbed(&self) -> bool {
        matches!(self.mode, Mode::Normal)
            && self.help_scroll.is_none()
            && !self.show_verdict
            && self.walkthrough.is_none()
            && self.theme_picker.is_none()
            && self.walkthrough_menu.is_none()
            && self.comments_menu.is_none()
            && self.dismiss_prompt.is_none()
            && self.language_prompt.is_none()
            && !self.ask.confirm_clear
            && !self.confirm_reset
            && !self.confirm_quit
            && self.confirm_post.is_none()
            && self.references.is_none()
            && self.hover.is_none()
    }

    /// `view` again on `lines`, its marks from the diff as it is now, its
    /// cursor and scroll kept as near as the new text allows.
    fn reopen_file_view(&mut self, view: FileView, lines: Source) {
        let file = self.diff.files.iter().position(|f| {
            let path = match view.side {
                Side::New => &f.new_path,
                Side::Old => &f.old_path,
            };
            path.as_deref() == Some(view.path.as_str())
        });
        let marks = match file {
            Some(file) => marks(&self.diff.files[file], view.side, lines.len()),
            None => vec![None; lines.len()],
        };
        let mut fresh = FileView::new(view.path, view.side, lines, file, marks);
        fresh.caret = view.caret;
        fresh.caret.line = fresh.caret.line.min(fresh.lines.len().saturating_sub(1));
        fresh.scroll = view.scroll.min(fresh.caret.line);
        fresh.keep_in_view(self.viewport_height);
        self.file_view = Some(fresh);
    }

    /// Takes over how the session looks and what's running in it from
    /// `from`, whose diff this one is shown instead of.
    pub(super) fn take_session(&mut self, from: &mut App) {
        self.set_theme(from.theme);
        self.set_appearance(from.appearance);
        self.grammars = std::mem::take(&mut from.grammars);
        self.ask = std::mem::take(&mut from.ask);
        self.lsp_status = from.lsp_status.take();
        self.show_sidebar = from.show_sidebar;
        self.compact = from.compact;
        self.focus = from.focus;
        self.show_removals = from.show_removals;
        self.search = from.search.take();
        self.highlight_search = from.highlight_search;
        self.next_job = from.next_job;
        self.set_viewport(from.viewport_width, from.viewport_height);
    }

    fn replace_diff(&mut self, diff: Diff) {
        let review = std::mem::take(&mut self.review);
        let mut fresh = App::new(self.title.clone(), diff, review);

        // How the session looks and what's running in it.
        fresh.take_session(self);
        fresh.updated = self.updated;
        fresh.shows = self.shows;
        fresh.listing_commits = self.listing_commits;
        fresh.interdiff = self.interdiff;
        fresh.stack_order = self.stack_order;
        // Before the config, which splits the stack by it.
        fresh.by_layer = self.by_layer;
        fresh.set_arch_config(self.arch_config.take());
        fresh.source_generation = self.source_generation;
        fresh.switching = self.switching;
        fresh.walking = self.walking;
        fresh.writing = self.writing.take();
        fresh.last_walkthrough = self.last_walkthrough.take();

        // Folded files stay folded, by path, and folded or widened hunks
        // stay so, by id.
        let folded: HashMap<&str, bool> = self
            .diff
            .files
            .iter()
            .zip(&self.collapsed)
            .map(|(f, &c)| (f.path(), c))
            .collect();
        let mut hunks: HashMap<&HunkId, (usize, usize)> = HashMap::new();
        for (i, f) in self.diff.files.iter().enumerate() {
            for (j, h) in f.hunks.iter().enumerate() {
                hunks.insert(&h.id, (i, j));
            }
        }
        for (i, f) in fresh.diff.files.iter().enumerate() {
            if let Some(&c) = folded.get(f.path()) {
                fresh.collapsed[i] = c;
            }
            for (j, h) in f.hunks.iter().enumerate() {
                let Some(&(oi, oj)) = hunks.get(&h.id) else {
                    continue;
                };
                if let Some(&fold) = self.hunk_folds.get(oi).and_then(|f| f.get(oj)) {
                    fresh.hunk_folds[i][j] = fold;
                }
                if let Some(&e) = self.expanded.get(&(oi, oj)) {
                    fresh.expanded.insert((i, j), e);
                }
            }
        }
        fresh.rebuild_rows();

        let view_works = match self.view {
            View::Files => true,
            View::Stack => !fresh.stack.is_empty(),
        };
        if view_works && fresh.view != self.view {
            fresh.set_view(self.view);
        }

        let anchor = self.anchor();
        fresh.return_to(anchor);
        fresh.column = self.column;

        fresh.file_view = self.file_view.take();
        fresh.message = None;
        fresh.record_originals();
        *self = fresh;
        // The architecture is read again for the new diff.
        self.want_flow();
    }
}

/// Where the diff's cursor is, in terms that outlast a reload: indices into
/// the old diff mean nothing in the new one.
struct Anchor {
    /// The stack layer it's in, by index and title.
    layer: Option<(usize, String)>,
    /// The page, counted from the layer's first in the stack view, else
    /// from the first.
    page: usize,
    cursor: usize,
    /// How far down the screen the cursor sits.
    offset: usize,
    /// The file it's on, and the line or hunk header within it.
    file: Option<(String, Option<Spot>)>,
}

/// A row of a file that the new diff can show again.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Spot {
    /// A line of code, by number.
    Line(u32),
    /// A hunk's header, by where the hunk starts.
    Hunk(u32),
}

impl App {
    fn spot(&self, row: &Row) -> Option<Spot> {
        match *row {
            Row::Line { file, hunk, line } => {
                let l = self.line(file, hunk, line);
                l.new_no.or(l.old_no).map(Spot::Line)
            }
            Row::Context { no, .. } => Some(Spot::Line(no)),
            Row::Hunk { file, hunk } => {
                let h = &self.diff.files[file].hunks[hunk];
                let start = if h.new_lines > 0 {
                    h.new_start
                } else {
                    h.old_start
                };
                Some(Spot::Hunk(start))
            }
            _ => None,
        }
    }

    fn anchor(&self) -> Anchor {
        let layer = self.current_layer();
        let first = match self.view {
            View::Stack => layer.and_then(|l| self.layer_page(l)).unwrap_or(0),
            _ => 0,
        };
        let file = self.current_row().and_then(|row| {
            let path = self.diff.files[row.file()?].path().to_string();
            Some((path, self.spot(&row)))
        });
        Anchor {
            layer: layer.map(|l| (l, self.diff.sections[l].title.clone())),
            page: self.page.saturating_sub(first),
            cursor: self.cursor,
            offset: self.cursor.saturating_sub(self.scroll),
            file,
        }
    }

    /// The cursor back where `anchor` was: on its line in the same layer if
    /// the diff still shows it, else on its file there, else on the same
    /// page and row of that layer, as near as the new diff allows.
    fn return_to(&mut self, anchor: Anchor) {
        if self.page_count() == 0 {
            return;
        }
        // A layer keeps its title unless its description changed; then
        // its place in the stack is the best guess.
        let layer = anchor.layer.and_then(|(index, title)| {
            let sections = &self.diff.sections;
            sections
                .iter()
                .position(|s| s.title == title)
                .or((index < sections.len()).then_some(index))
        });
        let files = self.layer_files(layer);
        let file = anchor.file.as_ref().and_then(|(path, _)| {
            files
                .clone()
                .find(|&f| self.diff.files[f].path() == path.as_str())
        });
        let spot = anchor.file.and_then(|(_, spot)| spot);
        let stop = file.and_then(|file| {
            let at_spot =
                |row: &Row| row.file() == Some(file) && spot.is_some() && self.spot(row) == spot;
            let in_file = |row: &Row| row.file() == Some(file);
            self.stops(at_spot, |_| false)
                .first()
                .or(self.stops(in_file, |f| f == file).first())
                .copied()
        });
        let (page, cursor) = stop.unwrap_or_else(|| {
            let in_layer = match self.view {
                View::Stack => layer.zip(layer.and_then(|l| self.layer_page(l))),
                _ => None,
            };
            let (first, last) = match in_layer {
                Some((layer, first)) => {
                    let count = self.pages()[first..]
                        .iter()
                        .take_while(|p| p.place.layer == layer)
                        .count();
                    (first, first + count - 1)
                }
                None => (0, self.page_count() - 1),
            };
            ((first + anchor.page).min(last), anchor.cursor)
        });
        self.open_page(page, cursor);
        self.scroll = self.cursor.saturating_sub(anchor.offset);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::test_support::*;
    use super::*;
    use crate::diff::LineKind;

    fn text(lines: usize) -> Source {
        Arc::new((1..=lines).map(|i| format!("line {i}")).collect())
    }

    /// a.rs rows: 0 header, 1 hunk, 2 line 2, 3 hunk, 4 line 10.
    fn before() -> Diff {
        Diff::new(vec![
            file_at("a.rs", &[(2, "x"), (10, "y")]),
            file_at("b.rs", &[(1, "z")]),
        ])
    }

    fn app_in_file_view() -> App {
        let mut app = App::new(String::new(), before(), Default::default());
        app.set_viewport(80, 20);
        app.cursor = 4;
        let mut view = FileView::new("a.rs".into(), Side::New, text(30), Some(0), vec![None; 30]);
        view.caret.line = 9;
        app.file_view = Some(view);
        app
    }

    fn new_no(app: &App) -> Option<u32> {
        match app.current_row()? {
            Row::Line { file, hunk, line } => {
                let l = app.line(file, hunk, line);
                (l.kind == LineKind::Added).then_some(l.new_no).flatten()
            }
            _ => None,
        }
    }

    #[test]
    fn picks_up_new_hunks_and_keeps_the_review_and_the_place() {
        let mut app = app_in_file_view();
        let reviewed = app.diff.files[0].hunks[1].id.clone();
        app.review.set_reviewed(&reviewed, true);
        app.show_removals = false;
        let after = Diff::new(vec![
            file_at("a.rs", &[(2, "x"), (5, "edited"), (10, "y")]),
            file_at("b.rs", &[(1, "z")]),
        ]);

        app.reload(after, Some(text(31)));

        assert_eq!(app.diff.files[0].hunks.len(), 3);
        assert!(app.review.is_reviewed(&reviewed));
        assert!(!app.show_removals);
        assert_eq!(app.diff.files[0].path(), "a.rs");
        assert_eq!(new_no(&app), Some(10));
        let view = app.file_view.as_ref().unwrap();
        assert_eq!((view.lines.len(), view.line_no()), (31, 10));
        assert_eq!(view.file, Some(0));
    }

    #[test]
    fn the_same_hunks_only_refresh_the_file() {
        let mut app = app_in_file_view();
        app.expanded.insert((0, 0), Default::default());
        app.reload(before(), Some(text(5)));
        // Nothing the diff hangs on was rebuilt.
        assert!(app.expanded.contains_key(&(0, 0)));
        assert_eq!(app.cursor, 4);
        let view = app.file_view.as_ref().unwrap();
        assert_eq!((view.lines.len(), view.line_no()), (5, 5));
    }

    #[test]
    fn an_unchanged_diff_is_no_news() {
        let mut app = app_in_file_view();
        assert!(!app.reload_diff(before()));
        assert!(!app.reload_file(Some(text(30))));
        assert!(app.reload_file(Some(text(31))));
    }

    #[test]
    fn folded_hunks_stay_folded_by_id() {
        let mut app = app_in_file_view();
        app.file_view = None;
        app.hunk_folds[0][1] = true;
        app.expanded.insert((0, 1), Default::default());
        let after = Diff::new(vec![
            file_at("a.rs", &[(2, "x"), (5, "edited"), (10, "y")]),
            file_at("b.rs", &[(1, "z")]),
        ]);
        assert!(app.reload_diff(after));
        assert_eq!(app.hunk_folds[0], [false, false, true]);
        assert!(app.expanded.contains_key(&(0, 2)));
    }

    #[test]
    fn the_old_side_keeps_its_text_when_the_diff_changes() {
        let mut app = app_in_file_view();
        let old = text(12);
        let view = FileView::new(
            "a.rs".into(),
            Side::Old,
            old.clone(),
            Some(0),
            vec![None; 12],
        );
        app.file_view = Some(view);
        let after = Diff::new(vec![
            file_at("b.rs", &[(1, "z")]),
            file_at("a.rs", &[(2, "x")]),
        ]);
        assert!(app.reload_diff(after));
        let view = app.file_view.as_ref().unwrap();
        assert_eq!((view.side, view.file), (Side::Old, Some(1)));
        assert_eq!(view.lines, old);
    }

    #[test]
    fn waits_while_the_user_types_or_has_a_pop_up_open() {
        let mut app = app_in_file_view();
        assert!(app.can_reload());
        app.help_scroll = Some(0);
        assert!(!app.can_reload());
        app.help_scroll = None;
        app.mode = Mode::Search {
            input: Default::default(),
        };
        assert!(!app.can_reload());
    }

    #[test]
    fn a_file_that_went_away_closes() {
        let mut app = app_in_file_view();
        app.reload(Diff::new(vec![file_at("b.rs", &[(1, "z")])]), None);
        assert!(app.file_view.is_none());
        assert_eq!(app.message.as_deref(), Some("a.rs is gone"));
        assert_eq!(app.diff.files.len(), 1);
    }

    /// Two layers that both touch a.rs.
    fn stack(second: &[(u32, &str)]) -> Diff {
        Diff::sectioned(vec![
            (
                "one".into(),
                String::new(),
                vec![file_at("a.rs", &[(2, "x")]), file_at("b.rs", &[(1, "z")])],
            ),
            ("two".into(), String::new(), vec![file_at("a.rs", second)]),
        ])
    }

    fn stack_app() -> App {
        let mut app = App::new(
            String::new(),
            stack(&[(2, "x2"), (10, "y")]),
            Default::default(),
        );
        app.set_viewport(80, 20);
        assert_eq!(app.view, View::Stack);
        app
    }

    fn row_at(app: &App, page: usize, want: impl Fn(&App, &Row) -> bool) -> usize {
        app.page_rows(page)
            .iter()
            .position(|r| want(app, r))
            .unwrap()
    }

    #[test]
    fn stays_on_its_line_in_its_layer_when_another_layer_has_the_file() {
        let mut app = stack_app();
        let page = app.layer_page(1).unwrap();
        let row = row_at(&app, page, |app, r| app.spot(r) == Some(Spot::Line(10)));
        app.open_page(page, row);
        app.scroll = row - 1;

        app.reload_diff(stack(&[(2, "x2"), (5, "new"), (10, "y")]));

        assert_eq!(app.current_layer(), Some(1));
        assert_eq!(new_no(&app), Some(10));
        assert_eq!(app.cursor - app.scroll, 1);
    }

    #[test]
    fn stays_on_a_hunk_header() {
        let mut app = stack_app();
        let page = app.layer_page(1).unwrap();
        let row = row_at(&app, page, |app, r| app.spot(r) == Some(Spot::Hunk(10)));
        app.open_page(page, row);

        app.reload_diff(stack(&[(2, "x2"), (5, "new"), (10, "y")]));

        assert_eq!(app.current_layer(), Some(1));
        let Some(Row::Hunk { file, hunk }) = app.current_row() else {
            panic!("not on a hunk header");
        };
        assert_eq!(app.diff.files[file].hunks[hunk].new_start, 10);
    }

    #[test]
    fn a_layer_header_stays_on_its_layer() {
        let mut app = stack_app();
        let page = app.layer_page(1).unwrap();
        app.open_page(page, 0);
        assert!(matches!(app.current_row(), Some(Row::Group { .. })));

        app.reload_diff(stack(&[(2, "x2"), (5, "new"), (10, "y")]));

        assert_eq!((app.current_layer(), app.cursor), (Some(1), 0));
    }
}
