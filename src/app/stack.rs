//! The stack view: each layer of a stack as a page, or split into the
//! layers of `.rrrev/arch.toml` its files are in (`L`), and switching
//! between it and the plain file list.

use std::collections::HashSet;
use std::ops::Range;

use super::layers::{FileFlow, group_files, sort_by_flow};
use super::{App, Row, View};
use crate::arch::Project;
use crate::diff::{Diff, HunkId};

/// A page of the stack view: a layer, or a group of one, read together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackPage {
    pub title: String,
    pub rationale: String,
    /// `(file, hunk)` in reading order.
    pub hunks: Vec<(usize, usize)>,
    pub place: StackPlace,
}

/// Where a page of the stack view sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StackPlace {
    pub layer: usize,
    /// For a layer split by `L`, which of its groups this is and how many
    /// it has; `None` for the whole layer as git shows it.
    pub group: Option<(usize, usize)>,
}

/// The stack view's pages, layer by layer: each layer as a single page of
/// its hunks, or with `split` as one page per layer of `.rrrev/arch.toml`
/// its files are in, with their files in the order the change reads in
/// where that's known. Layers with nothing to review are left out.
pub(super) fn stack_pages(
    diff: &Diff,
    split: Option<&Project>,
    flow: &[Option<FileFlow>],
) -> Vec<StackPage> {
    let mut pages = Vec::new();
    for (layer, section) in diff.sections.iter().enumerate() {
        let groups = split
            .map(|project| split_section(diff, section.files.clone(), project, flow))
            .unwrap_or_default();
        if groups.is_empty() {
            let hunks = hunks_of(diff, section.files.clone());
            if !hunks.is_empty() {
                pages.push(StackPage {
                    title: section.title.clone(),
                    rationale: section.rationale.clone(),
                    hunks,
                    place: StackPlace { layer, group: None },
                });
            }
            continue;
        }
        let count = groups.len();
        pages.extend(
            groups
                .into_iter()
                .enumerate()
                .map(|(i, (title, hunks))| StackPage {
                    title,
                    rationale: String::new(),
                    hunks,
                    place: StackPlace {
                        layer,
                        group: Some((i, count)),
                    },
                }),
        );
    }
    pages
}

/// Every `(file, hunk)` of `files`, in order.
fn hunks_of(diff: &Diff, files: impl IntoIterator<Item = usize>) -> Vec<(usize, usize)> {
    files
        .into_iter()
        .flat_map(|f| (0..diff.files[f].hunks.len()).map(move |h| (f, h)))
        .collect()
}

/// The hunks of `files` grouped by the layer of `project` they're in, as
/// `(title, hunks)`, each layer's files in the order of `flow`.
fn split_section(
    diff: &Diff,
    files: Range<usize>,
    project: &Project,
    flow: &[Option<FileFlow>],
) -> Vec<(String, Vec<(usize, usize)>)> {
    group_files(files.map(|f| (f, diff.files[f].path())), project)
        .into_iter()
        .map(|mut group| {
            sort_by_flow(&mut group.files, flow);
            (group.title, hunks_of(diff, group.files.iter().copied()))
        })
        .filter(|(_, hunks)| !hunks.is_empty())
        .collect()
}

impl App {
    pub fn is_stack(&self) -> bool {
        !self.diff.sections.is_empty()
    }

    /// The pages of the current view; none in the files view.
    pub fn pages(&self) -> &[StackPage] {
        match self.view {
            View::Stack => &self.stack,
            View::Files => &[],
        }
    }

    /// The stack layer the cursor is in.
    pub fn current_layer(&self) -> Option<usize> {
        match self.view {
            View::Stack => self.stack.get(self.page).map(|p| p.place.layer),
            View::Files => {
                let file = self.current_file()?;
                self.diff
                    .sections
                    .iter()
                    .position(|s| s.files.contains(&file))
            }
        }
    }

    /// The first stack page of `layer`.
    pub(super) fn layer_page(&self, layer: usize) -> Option<usize> {
        self.stack.iter().position(|p| p.place.layer == layer)
    }

    /// The files of `layer`, or the whole diff's without one.
    pub(super) fn layer_files(&self, layer: Option<usize>) -> Range<usize> {
        layer.map_or(0..self.diff.files.len(), |l| {
            self.diff.sections[l].files.clone()
        })
    }

    pub(super) fn hunk_ids(&self, files: Range<usize>) -> HashSet<&HunkId> {
        self.diff.files[files]
            .iter()
            .flat_map(|f| &f.hunks)
            .map(|h| &h.id)
            .collect()
    }

    /// The layer an AI run is about: the one under the cursor in a stack,
    /// none in a plain diff. `Err` when in a stack but on no layer.
    pub(super) fn target_layer(&mut self) -> Result<Option<usize>, ()> {
        if !self.is_stack() {
            return Ok(None);
        }
        match self.current_layer() {
            Some(layer) => Ok(Some(layer)),
            None => {
                self.message = Some("Move onto a layer first".to_string());
                Err(())
            }
        }
    }

    /// Rebuilds the stack's pages; a plain diff has none.
    pub(super) fn place_stack(&mut self) {
        if self.is_stack() {
            self.stack = stack_pages(&self.diff, self.stack_split(), &self.flow);
        }
    }

    /// Rebuilds the stack's pages after the files' order changed, keeping
    /// the cursor where it was; nothing happens when the pages come out the
    /// same.
    pub(super) fn replace_stack(&mut self) {
        let pages = stack_pages(&self.diff, self.stack_split(), &self.flow);
        if pages != self.stack {
            self.reland(|app| app.stack = pages);
        }
    }

    /// What the AI is told it's looking at: the diff, and the layer in a stack.
    pub(super) fn target_title(&self, layer: Option<usize>) -> String {
        match layer {
            Some(l) => {
                let (section, count) = (&self.diff.sections[l], self.diff.sections.len());
                format!(
                    "{} · layer {}/{count}: {} ({})",
                    self.title,
                    l + 1,
                    section.title,
                    section.rationale
                )
            }
            None => self.title.clone(),
        }
    }

    /// `gs` / `gf`: the stack's layers, or the files.
    pub(super) fn show_view(&mut self, view: View) {
        if view == self.view {
            return;
        }
        match view {
            View::Stack if !self.is_stack() => {
                self.message =
                    Some("Not a stack: `rrrev stack` reviews one layer by layer".to_string())
            }
            View::Stack if self.stack.is_empty() => {
                self.message = Some("Nothing to review in the stack".to_string())
            }
            _ => self.set_view(view),
        }
    }

    /// `]s` / `[s`: the start of the next / previous layer, in the stack or
    /// the files. Going back from inside a layer lands on its start first.
    pub(super) fn jump_layer(&mut self, n: usize, forward: bool) {
        if !self.is_stack() {
            self.message = Some("Not a stack".to_string());
            return;
        }
        let mut starts: Vec<usize> = (0..self.diff.sections.len())
            .filter_map(|l| match self.view {
                View::Stack => self.layer_page(l),
                View::Files => {
                    let files = &self.diff.sections[l].files;
                    (!files.is_empty()).then_some(files.start)
                }
            })
            .collect();
        starts.dedup();
        let target = if forward {
            starts.iter().filter(|&&s| s > self.page).take(n).last()
        } else {
            starts
                .iter()
                .rev()
                .filter(|&&s| s < self.page)
                .take(n)
                .last()
        };
        match target {
            Some(&page) => self.open_page(page, 0),
            None => {
                self.message = Some(if forward { "Last layer" } else { "First layer" }.to_string())
            }
        }
    }

    /// Switches view, keeping the cursor on the same row when the new view
    /// shows it, or on the same file otherwise.
    pub(super) fn set_view(&mut self, view: View) {
        self.reland(|app| app.view = view);
    }

    /// Runs `change`, which can change the view or its pages, then puts the
    /// cursor back on the same row if it's still shown, or on the same file.
    pub(super) fn reland(&mut self, change: impl FnOnce(&mut App)) {
        let current = self.current_row();
        let file = match current {
            Some(Row::Group { group, .. }) => self
                .pages()
                .get(group)
                .and_then(|g| g.hunks.first())
                .map(|&(f, _)| f),
            row => row.and_then(Row::file),
        };
        change(self);
        let find = |row: Row| {
            (0..self.page_count()).find_map(|p| {
                self.page_rows(p)
                    .iter()
                    .position(|r| *r == row)
                    .map(|i| (p, i))
            })
        };
        let (page, row) = current
            .filter(|row| !matches!(row, Row::Group { .. }))
            .and_then(find)
            .or_else(|| file.and_then(|file| find(Row::File { file })))
            .unwrap_or((0, 0));
        // Forces the page's rows to be rebuilt for the new view.
        self.rows.clear();
        self.open_page(page, row);
        self.scroll_with_above(self.viewport_height / 2);
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;
    use crate::app::Action;
    use crate::review::ReviewState;

    /// Files: 0 a.rs in layer 1; 1 a.rs and 2 b.rs in layer 2; 3 c.rs in layer 3.
    fn stacked_app() -> App {
        let diff = Diff::sectioned(vec![
            (
                "#1 types".into(),
                "Layer 1 of 3.".into(),
                vec![file("a.rs", &[3])],
            ),
            (
                "#2 logic".into(),
                "Layer 2 of 3.".into(),
                vec![file("a.rs", &[3]), file("b.rs", &[1])],
            ),
            (
                "#3 ui".into(),
                "Layer 3 of 3.".into(),
                vec![file("c.rs", &[1])],
            ),
        ]);
        App::new(String::new(), diff, ReviewState::default())
    }

    fn titles(pages: &[StackPage]) -> Vec<&str> {
        pages.iter().map(|p| p.title.as_str()).collect()
    }

    #[test]
    fn a_stack_opens_layer_by_layer() {
        let app = stacked_app();
        assert_eq!(app.view, View::Stack);
        assert_eq!(titles(&app.stack), ["#1 types", "#2 logic", "#3 ui"]);
        assert_eq!(app.stack[1].hunks, [(1, 0), (2, 0)]);
        assert_eq!(
            app.stack[1].place,
            StackPlace {
                layer: 1,
                group: None
            }
        );
        assert_eq!(app.group_header(1)[0], (true, "2/3 #2 logic".to_string()));
        assert_eq!(app.page_position(), "layer 1/3");
    }

    #[test]
    fn a_layer_page_shows_its_title_files_and_hunks() {
        let mut app = stacked_app();
        app.update(Action::NextLayer(1));
        assert_eq!(app.page, 1);
        // Unwrapped (no width yet): a title line, a rationale line.
        assert_eq!(
            app.rows[..4],
            [
                Row::Group { group: 1, line: 0 },
                Row::Group { group: 1, line: 1 },
                Row::File { file: 1 },
                Row::Hunk { file: 1, hunk: 0 },
            ]
        );
        assert_eq!(app.rows.len(), 4 + 3 + 3);
    }

    #[test]
    fn r_on_a_layer_header_reviews_the_layer() {
        let mut app = stacked_app();
        app.update(Action::NextLayer(1));
        app.update(Action::ToggleReviewed);
        assert!(app.is_reviewed(1, 0) && app.is_reviewed(2, 0));
        assert!(!app.is_reviewed(0, 0));
        assert!(app.group_progress(1).is_complete());
    }

    #[test]
    fn switching_views_keeps_the_cursor_on_its_row() {
        let mut app = stacked_app();
        app.update(Action::NextLayer(1));
        // Past the two header lines and the file header, onto the hunk's first line.
        app.update(Action::Down(4));
        let row = app.current_row();
        assert_eq!(
            row,
            Some(Row::Line {
                file: 1,
                hunk: 0,
                line: 0
            })
        );

        app.update(Action::ShowView(View::Files));
        assert_eq!(app.view, View::Files);
        assert_eq!((app.page, app.current_row()), (1, row));
        app.update(Action::ShowView(View::Stack));
        assert_eq!((app.page, app.current_row()), (1, row));

        // A header has no place in the files view: land on its first file.
        app.update(Action::Top);
        app.update(Action::ShowView(View::Files));
        assert_eq!(app.current_row(), Some(Row::File { file: 1 }));
    }

    #[test]
    fn headers_wrap_to_the_pane() {
        let mut app = stacked_app();
        app.stack[1].rationale = "Adds the stack module with its page types".into();
        app.update(Action::NextLayer(1));
        app.set_viewport(23, 10);
        assert_eq!(
            app.group_header(1),
            [
                (true, "2/3 #2 logic".to_string()),
                (false, "Adds the stack".to_string()),
                (false, "module with its page".to_string()),
                (false, "types".to_string()),
            ]
        );
        let headers = |app: &App| {
            app.rows
                .iter()
                .filter(|r| matches!(r, Row::Group { .. }))
                .count()
        };
        assert_eq!(headers(&app), 4);

        // Widening rewraps, and the cursor stays on the header.
        app.update(Action::Down(3));
        app.set_viewport(200, 10);
        assert_eq!(headers(&app), 2);
        assert!(matches!(app.current_row(), Some(Row::Group { .. })));
    }

    #[test]
    fn not_a_stack() {
        let mut app = sample_app();
        assert_eq!(app.view, View::Files);
        app.update(Action::ShowView(View::Stack));
        assert_eq!(app.view, View::Files);
        assert!(app.message.as_deref().unwrap().starts_with("Not a stack"));
        app.update(Action::NextLayer(1));
        assert_eq!(app.message.as_deref(), Some("Not a stack"));
    }

    #[test]
    fn a_selection_stays_in_its_file_when_a_page_has_several() {
        let mut app = stacked_app();
        app.update(Action::NextLayer(1));
        let at = |app: &App, row: Row| app.rows.iter().position(|r| *r == row).unwrap();
        app.cursor = at(
            &app,
            Row::Line {
                file: 1,
                hunk: 0,
                line: 1,
            },
        );
        app.update(Action::StartVisual);
        app.cursor = at(
            &app,
            Row::Line {
                file: 2,
                hunk: 0,
                line: 0,
            },
        );
        assert_eq!(app.selection(), Some((1, 0, 1, 2)));

        comment(&mut app, "range");
        let c = &app.review.comments()[0];
        assert_eq!((c.path.as_str(), c.start, c.end), ("a.rs", 1, 2));
    }

    #[test]
    fn capital_r_in_a_stack_reviews_only_the_file_under_the_cursor() {
        let mut app = stacked_app();
        app.update(Action::NextLayer(1));
        let b = app
            .rows
            .iter()
            .position(|r| *r == Row::Hunk { file: 2, hunk: 0 })
            .unwrap();
        app.cursor = b;
        app.update(Action::TogglePageReviewed);
        assert!(app.is_reviewed(2, 0));
        assert!(!app.is_reviewed(1, 0));

        app.update(Action::TogglePageReviewed);
        assert!(!app.is_reviewed(2, 0));
    }

    #[test]
    fn layer_jumps_work_in_the_stack_and_the_files() {
        let mut app = stacked_app();
        app.update(Action::NextLayer(2));
        assert_eq!(app.page, 2);
        app.update(Action::NextLayer(1));
        assert_eq!(app.message.as_deref(), Some("Last layer"));
        app.update(Action::PrevLayer(1));
        assert_eq!(app.page, 1);
        app.update(Action::PrevLayer(1));
        assert_eq!(app.page, 0);
        app.update(Action::PrevLayer(1));
        assert_eq!(app.message.as_deref(), Some("First layer"));

        // Back from inside a layer: its start first, then the layer before.
        app.update(Action::ShowView(View::Files));
        app.update(Action::NextFile(2));
        assert_eq!(app.page, 2);
        app.update(Action::PrevLayer(1));
        assert_eq!(app.page, 1);
        app.update(Action::PrevLayer(1));
        assert_eq!(app.page, 0);
        app.update(Action::NextLayer(1));
        assert_eq!(app.page, 1);
        app.update(Action::ShowView(View::Stack));
        assert_eq!(app.page, 1);
    }
}
