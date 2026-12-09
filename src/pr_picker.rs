//! Picking which open pull request `rrrev pr` reviews, when it isn't
//! named: type to narrow the list down, move, and Enter.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::github::PrSummary;
use crate::input::{InputAction, TextInput};
use crate::keymap;

#[derive(Debug, Clone)]
pub struct PrPicker {
    pub prs: Vec<PrSummary>,
    pub query: TextInput,
    /// Indices into `prs` of those the query matches, in list order.
    pub shown: Vec<usize>,
    /// Position in `shown`.
    pub selected: usize,
}

/// What a key did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Picked {
    /// The PR with this number.
    Pr(u64),
    /// Nothing, and rrrev should leave.
    Cancelled,
}

impl PrPicker {
    pub fn new(prs: Vec<PrSummary>) -> Self {
        let shown = (0..prs.len()).collect();
        Self {
            prs,
            query: TextInput::default(),
            shown,
            selected: 0,
        }
    }

    pub fn selected_pr(&self) -> Option<&PrSummary> {
        self.shown.get(self.selected).map(|&i| &self.prs[i])
    }

    /// Handles a key; `Some` once the picking is done.
    pub fn handle(&mut self, key: KeyEvent) -> Option<Picked> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Down | KeyCode::Tab => self.move_by(1),
            KeyCode::Up | KeyCode::BackTab => self.move_by(-1),
            KeyCode::Char('j' | 'n') if ctrl => self.move_by(1),
            KeyCode::Char('k' | 'p') if ctrl => self.move_by(-1),
            KeyCode::PageDown => self.move_by(10),
            KeyCode::PageUp => self.move_by(-10),
            _ => match keymap::input_action(key)? {
                InputAction::Submit => return self.selected_pr().map(|pr| Picked::Pr(pr.number)),
                InputAction::Cancel => return Some(Picked::Cancelled),
                InputAction::Newline | InputAction::OpenEditor => {}
                action => {
                    self.query.apply(action);
                    self.filter();
                }
            },
        }
        None
    }

    fn move_by(&mut self, delta: isize) {
        let last = self.shown.len().saturating_sub(1) as isize;
        self.selected = (self.selected as isize + delta).clamp(0, last) as usize;
    }

    /// Keeps the PRs every word of the query is in, by number, title,
    /// author or branch, case aside. The selection stays on the same PR
    /// when it's still shown.
    fn filter(&mut self) {
        let kept = self.shown.get(self.selected).copied();
        let words: Vec<String> = self
            .query
            .text()
            .split_whitespace()
            .map(|w| w.trim_start_matches('#').to_lowercase())
            .filter(|w| !w.is_empty())
            .collect();
        self.shown = (0..self.prs.len())
            .filter(|&i| {
                let pr = &self.prs[i];
                let haystack = format!(
                    "{} {} {} {}",
                    pr.number, pr.title, pr.author.login, pr.head_ref_name
                )
                .to_lowercase();
                words.iter().all(|w| haystack.contains(w.as_str()))
            })
            .collect();
        self.selected = kept
            .and_then(|k| self.shown.iter().position(|&i| i == k))
            .unwrap_or(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::Author;

    fn pr(number: u64, title: &str, author: &str, branch: &str) -> PrSummary {
        PrSummary {
            number,
            title: title.into(),
            author: Author {
                login: author.into(),
            },
            head_ref_name: branch.into(),
            base_ref_name: "main".into(),
            is_draft: false,
            updated_at: "2026-12-09T10:11:12Z".into(),
        }
    }

    fn picker() -> PrPicker {
        PrPicker::new(vec![
            pr(12, "Fix the parser", "ana", "fix-parser"),
            pr(31, "Add a theme", "bo", "themes"),
            pr(120, "Parser speedups", "bo", "fast"),
        ])
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn typed(picker: &mut PrPicker, text: &str) {
        for c in text.chars() {
            assert_eq!(picker.handle(key(KeyCode::Char(c))), None);
        }
    }

    #[test]
    fn every_word_narrows_the_list() {
        let mut p = picker();
        typed(&mut p, "parser");
        assert_eq!(p.shown, vec![0, 2]);
        typed(&mut p, " bo");
        assert_eq!(p.shown, vec![2]);
        assert_eq!(p.handle(key(KeyCode::Enter)), Some(Picked::Pr(120)));
    }

    #[test]
    fn numbers_match_with_or_without_a_hash() {
        let mut p = picker();
        typed(&mut p, "#12");
        assert_eq!(p.shown, vec![0, 2]);
    }

    #[test]
    fn moves_within_what_is_shown_and_keeps_the_selection_while_typing() {
        let mut p = picker();
        p.handle(key(KeyCode::Down));
        p.handle(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL));
        p.handle(key(KeyCode::Down));
        assert_eq!(p.selected_pr().unwrap().number, 120);
        typed(&mut p, "bo");
        assert_eq!(p.selected_pr().unwrap().number, 120);
        p.handle(key(KeyCode::Up));
        assert_eq!(p.selected_pr().unwrap().number, 31);
    }

    #[test]
    fn nothing_matching_picks_nothing() {
        let mut p = picker();
        typed(&mut p, "zzz");
        assert!(p.shown.is_empty());
        assert_eq!(p.handle(key(KeyCode::Enter)), None);
        assert_eq!(p.handle(key(KeyCode::Esc)), Some(Picked::Cancelled));
    }
}
