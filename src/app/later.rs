//! In a stack, what layers above do to the lines a layer adds: marked on
//! its hunks, lines and comments, and `gu` to go and see it.

use super::{App, Row};
use crate::diff::later::Touch;
use crate::review::Comment;

impl App {
    /// The titles of the layers above that change a hunk's lines, nearest
    /// first.
    pub fn changed_later_in(&self, file: usize, hunk: usize) -> Vec<&str> {
        self.diff
            .later()
            .sections(file, hunk)
            .into_iter()
            .filter_map(|s| self.diff.sections.get(s).map(|s| s.title.as_str()))
            .collect()
    }

    /// Whether a layer above rewrites or takes out this line.
    pub fn is_changed_later(&self, file: usize, hunk: usize, line: usize) -> bool {
        self.diff.later().of_line(file, hunk, line).is_some()
    }

    /// The title of the nearest layer above that changes the lines a
    /// comment is on, as a sign it may have been dealt with there.
    pub fn comment_changed_later(&self, comment: &Comment) -> Option<&str> {
        let touch = self.comment_touch(comment)?;
        self.diff
            .sections
            .get(touch.section)
            .map(|s| s.title.as_str())
    }

    /// `(maybe addressed in #14 auth) `, leading the first line of a
    /// comment whose lines a layer above changes; empty otherwise, and for
    /// an outdated comment, which says so instead.
    pub fn changed_later_label(&self, comment: &Comment) -> String {
        if self.is_outdated(comment) {
            return String::new();
        }
        self.comment_changed_later(comment)
            .map_or_else(String::new, |title| {
                format!("(maybe addressed in {title}) ")
            })
    }

    fn comment_touch(&self, comment: &Comment) -> Option<Touch> {
        self.diff
            .changed_later(&comment.hunk, comment.start, comment.end)
    }

    /// `gu`: to where a layer above changes what's under the cursor: the
    /// line, the lines a comment is on, or else anything in the hunk.
    /// Pressed there again, it goes further up. `C-o` comes back.
    pub(super) fn go_later(&mut self) {
        if !self.is_stack() {
            self.message = Some("Only a stack has layers above".to_string());
            return;
        }
        let later = self.diff.later();
        let touch = match self.current_row() {
            Some(Row::Line { file, hunk, line }) => later
                .of_line(file, hunk, line)
                .or_else(|| later.of_hunk(file, hunk).first())
                .copied(),
            Some(Row::Comment { id, .. }) => {
                self.review.comment(id).and_then(|c| self.comment_touch(c))
            }
            Some(row) => row
                .file()
                .zip(row.hunk())
                .and_then(|(file, hunk)| later.of_hunk(file, hunk).first())
                .copied(),
            None => None,
        };
        match touch {
            Some(touch) => self.go_to_touch(touch),
            None => self.message = Some("Nothing above changes these lines".to_string()),
        }
    }

    /// Puts the cursor on the line of the layer above that `touch` points
    /// at, or its hunk's header when that line is hidden.
    fn go_to_touch(&mut self, touch: Touch) {
        let to = touch.upper;
        let from = self.here();
        self.unfold_hunk(to.file, to.hunk);
        self.open_runs.extend(
            self.diff
                .plumbing_runs(to.file, to.hunk)
                .into_iter()
                .filter(|r| r.contains(&to.line))
                .map(|r| (to.file, to.hunk, r.start)),
        );
        self.rebuild_rows();
        let line = Row::Line {
            file: to.file,
            hunk: to.hunk,
            line: to.line,
        };
        let header = Row::Hunk {
            file: to.file,
            hunk: to.hunk,
        };
        let stop = self
            .stops(|row| *row == line, |_| false)
            .first()
            .or(self.stops(|row| *row == header, |_| false).first())
            .copied();
        let Some((page, row)) = stop else {
            self.message = Some("That change isn't shown here".to_string());
            return;
        };
        self.jumps.push(from);
        self.open_page(page, row);
        self.scroll = row.saturating_sub(self.viewport_height / 2);
        let title = self
            .diff
            .sections
            .get(touch.section)
            .map_or("", |s| s.title.as_str());
        let what = if touch.inserted {
            "Lines put in"
        } else {
            "Changed"
        };
        self.message = Some(format!("{what} in {title} · C-o to go back"));
    }
}

#[cfg(test)]
mod tests {
    use super::super::Action;
    use super::super::test_support::*;

    #[test]
    fn marks_what_the_layer_above_changes() {
        let app = stacked_fix_app();
        assert_eq!(app.changed_later_in(0, 0), ["Not committed yet"]);
        assert!(app.changed_later_in(1, 0).is_empty());
        assert!(app.is_changed_later(0, 0, 2));
        assert!(!app.is_changed_later(0, 0, 1));
    }

    #[test]
    fn gu_goes_to_the_change_above_and_back() {
        let mut app = stacked_fix_app();
        app.update(Action::Down(5));
        assert_eq!(
            app.current_row(),
            Some(super::Row::Line {
                file: 0,
                hunk: 0,
                line: 1
            })
        );
        // Line `1` stays; the hunk still has a change above, so it goes there.
        app.update(Action::GoLater);
        assert_eq!(app.page, 1);
        assert_eq!(
            app.current_row(),
            Some(super::Row::Line {
                file: 1,
                hunk: 0,
                line: 1
            })
        );
        assert_eq!(
            app.message.as_deref(),
            Some("Changed in Not committed yet · C-o to go back")
        );
        app.update(Action::JumpBack);
        assert_eq!(position(&app), (0, 5));

        // Nothing above the top.
        app.update(Action::GoLater);
        app.update(Action::GoLater);
        assert_eq!(app.page, 1);
        assert_eq!(
            app.message.as_deref(),
            Some("Nothing above changes these lines")
        );
    }

    #[test]
    fn a_comment_on_changed_lines_may_be_addressed() {
        let mut app = stacked_fix_app();
        app.update(Action::Down(6));
        comment(&mut app, "use 3");
        let c = app.review.comments()[0].clone();
        assert_eq!(app.comment_changed_later(&c), Some("Not committed yet"));
        assert_eq!(
            app.changed_later_label(&c),
            "(maybe addressed in Not committed yet) "
        );
        app.update(Action::Top);
        app.update(Action::Down(4));
        comment(&mut app, "name it");
        let c = app
            .review
            .comments()
            .iter()
            .find(|c| c.text == "name it")
            .unwrap()
            .clone();
        assert_eq!(app.comment_changed_later(&c), None);

        // `gu` from the comment goes to what changed its lines.
        app.update(Action::Top);
        app.update(Action::NextComment(2));
        app.update(Action::GoLater);
        assert_eq!(
            app.current_row(),
            Some(super::Row::Line {
                file: 1,
                hunk: 0,
                line: 1
            })
        );
    }

    #[test]
    fn a_plain_diff_has_nothing_above() {
        let mut app = sample_app();
        app.update(Action::Down(2));
        app.update(Action::GoLater);
        assert_eq!(
            app.message.as_deref(),
            Some("Only a stack has layers above")
        );
    }
}
