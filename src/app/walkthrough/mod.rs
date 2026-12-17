//! The walkthrough: asking the AI for one, of everything, of a stack
//! layer or of a part of the change the reviewer describes; keeping it
//! with the review until the change moves on; laying it out as slides and
//! moving through them. The deck covers the screen, explanation on the
//! left and the code it shows on the right. A tour of the project is the
//! same with no change behind it; see `tour.rs`.

mod deck;
mod menu;
mod tour;

use std::collections::BTreeSet;
use std::ops::Range;
use std::time::Instant;

use super::layers::{layer_title_of, layer_titles};
use super::{App, Effect, Job, Row, WalkthroughAction};
use crate::agent::DiffRequest;
use crate::diff::HunkId;
use crate::walkthrough::{SavedWalkthrough, Scope, Walkthrough, WalkthroughRequest};
pub use deck::{Deck, Shown, SlideKind};
use deck::{deck, hunks};
pub use menu::WalkthroughMenu;
pub use tour::{SHARED_DIR, SharedTour, Tour};

/// The walkthrough being written: what it covers and the hunks that were
/// in scope when it was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Writing {
    pub scope: Scope,
    pub hunks: BTreeSet<HunkId>,
}

impl App {
    pub fn is_walking_through(&self) -> bool {
        self.walking.is_some()
    }

    /// The files `scope` covers; `None` when its stack layer is gone.
    fn scope_files(&self, scope: &Scope) -> Option<Range<usize>> {
        match &scope.layer {
            None => Some(0..self.diff.files.len()),
            Some(title) => self
                .diff
                .sections
                .iter()
                .find(|s| &s.title == title)
                .map(|s| s.files.clone()),
        }
    }

    /// The hunks in `scope` now.
    fn scope_hunks(&self, scope: &Scope) -> Option<BTreeSet<HunkId>> {
        let files = self.scope_files(scope)?;
        Some(self.hunk_ids(files).into_iter().cloned().collect())
    }

    /// Forgets walkthroughs of hunks that have changed since.
    fn drop_stale_walkthroughs(&mut self) {
        let stale: Vec<Scope> = self
            .review
            .walkthroughs()
            .iter()
            .filter(|w| self.scope_hunks(&w.scope).as_ref() != Some(&w.hunks))
            .map(|w| w.scope.clone())
            .collect();
        if !stale.is_empty() {
            self.review
                .retain_walkthroughs(|w| !stale.contains(&w.scope));
        }
    }

    /// `:walkthrough [all|layer|about <what>|cancel|clear]`.
    pub(super) fn walkthrough_command(&mut self, args: &[&str]) {
        match args {
            [] => self.open_walkthrough_menu(),
            ["all"] => self.start_walkthrough(Scope::default()),
            ["layer"] => {
                if !self.is_stack() {
                    self.message =
                        Some("Not a stack: :walkthrough all walks through everything".to_string());
                    return;
                }
                if let Ok(Some(layer)) = self.target_layer() {
                    self.start_walkthrough(Scope {
                        layer: Some(self.diff.sections[layer].title.clone()),
                        focus: None,
                    });
                }
            }
            ["about", what @ ..] if !what.is_empty() => self.start_walkthrough(Scope {
                layer: None,
                focus: Some(what.join(" ")),
            }),
            ["cancel"] => self.cancel_walkthrough(),
            ["share"] if self.is_tour() => self.share_tour(),
            ["clear"] => {
                let count = self.review.walkthroughs().len();
                self.review.retain_walkthroughs(|_| false);
                self.message = Some(match count {
                    0 => "No walkthroughs to clear".to_string(),
                    1 => "Walkthrough cleared".to_string(),
                    n => format!("{n} walkthroughs cleared"),
                });
            }
            _ if self.is_tour() => {
                self.message =
                    Some("error: usage: :tour [about <what>|share|cancel|clear]".to_string())
            }
            _ => {
                self.message = Some(
                    "error: usage: :walkthrough [all|layer|about <what>|cancel|clear]".to_string(),
                )
            }
        }
    }

    /// `:tour …`: the walkthrough commands, in a tour.
    pub(super) fn tour_command(&mut self, args: &[&str]) {
        if !self.is_tour() {
            self.message = Some(
                "Tours are of the whole project, not a change: run rrrev tour to start one"
                    .to_string(),
            );
            return;
        }
        self.walkthrough_command(args);
    }

    /// `gw`: the walkthrough last open, on the slide it was left at, or the
    /// picker when there's none.
    pub(super) fn open_walkthrough(&mut self) {
        self.drop_stale_walkthroughs();
        let last = self
            .last_walkthrough
            .clone()
            .filter(|scope| self.review.walkthrough(scope).is_some())
            .or_else(|| self.review.walkthroughs().last().map(|w| w.scope.clone()));
        match last {
            Some(scope) => self.open_saved_walkthrough(&scope),
            None => self.open_walkthrough_menu(),
        }
    }

    /// Opens the saved walkthrough of `scope`, on the slide it was left at.
    fn open_saved_walkthrough(&mut self, scope: &Scope) {
        self.drop_stale_walkthroughs();
        let Some(saved) = self.review.walkthrough(scope) else {
            self.message =
                Some("That walkthrough is out of date: the change has moved on".to_string());
            return;
        };
        let Some(files) = self.scope_files(scope) else {
            return;
        };
        let mut deck = deck(saved, self, files);
        deck.go(saved.slide);
        self.walkthrough = Some(deck);
        self.last_walkthrough = Some(scope.clone());
        self.arch.open = false;
    }

    /// Asks for a walkthrough of `scope` in the background.
    fn start_walkthrough(&mut self, scope: Scope) {
        if self.is_walking_through() {
            self.message = Some(if self.is_tour() {
                "Already writing a tour… (:tour cancel to stop)".to_string()
            } else {
                "Already writing a walkthrough… (:walkthrough cancel to stop)".to_string()
            });
            return;
        }
        let Some(files) = self.scope_files(&scope) else {
            self.message = Some("That layer is no longer in the stack".to_string());
            return;
        };
        if !self.is_tour()
            && self.diff.files[files.clone()]
                .iter()
                .all(|f| f.hunks.is_empty())
        {
            self.message = Some("Nothing to walk through".to_string());
            return;
        }
        let layer = scope
            .layer
            .as_ref()
            .and_then(|title| self.diff.sections.iter().position(|s| &s.title == title));
        let mut diff =
            DiffRequest::from_files(&self.target_title(layer), &self.diff, files.clone());
        let mut layers = Vec::new();
        if let Some(project) = &self.arch_config {
            diff = diff.with_layers(|path| layer_title_of(project, path));
            layers = layer_titles(project);
        }
        // A journey an earlier tour suggested says where it starts.
        let hints = scope
            .focus
            .as_deref()
            .and_then(|focus| {
                self.review
                    .walkthroughs()
                    .iter()
                    .flat_map(|w| &w.walkthrough.journeys)
                    .chain(
                        self.tour
                            .iter()
                            .flat_map(|t| &t.shared)
                            .flat_map(|s| &s.saved.walkthrough.journeys),
                    )
                    .find(|j| tour::journey_focus(j) == focus)
            })
            .map_or(String::new(), |j| {
                format!("Where it starts: {}\n\n", j.about)
            });
        let hints = if self.is_tour() {
            hints + &self.tour_offered()
        } else {
            hints
        };
        self.next_job += 1;
        let job = Job {
            id: self.next_job,
            started: Instant::now(),
        };
        self.effect = Some(Effect::WalkThrough {
            job: job.id,
            request: WalkthroughRequest {
                diff,
                focus: scope.focus.clone(),
                layers,
                tour: self.is_tour(),
                hints,
            },
            span: layer.and_then(|l| self.diff.sections[l].span.clone()),
        });
        self.walking = Some(job);
        self.message = Some(match (&scope.focus, self.is_tour()) {
            (Some(focus), true) => format!(
                "Following “{}” through the code… it reads the code, so it takes a few minutes",
                focus.trim()
            ),
            (None, true) => {
                "Writing the big picture… it reads the code, so it takes a few minutes".to_string()
            }
            _ => format!(
                "Writing a walkthrough of {}… it reads the code, so it takes a while",
                scope.label()
            ),
        });
        self.writing = Some(Writing {
            hunks: self.hunk_ids(files).into_iter().cloned().collect(),
            scope,
        });
    }

    fn cancel_walkthrough(&mut self) {
        match self.walking.take() {
            Some(job) => {
                self.writing = None;
                self.effect = Some(Effect::CancelWalkThrough { job: job.id });
                self.message = Some("Walkthrough cancelled".to_string());
            }
            None => self.message = Some("Not writing a walkthrough".to_string()),
        }
    }

    /// Takes the AI's walkthrough for `job`, saves it and opens it, unless
    /// something else is open. Answers for cancelled runs are ignored, and
    /// so are those the change moved on from while they were written.
    pub fn finish_walkthrough(&mut self, job: u64, result: anyhow::Result<Walkthrough>) {
        if self.walking.is_none_or(|current| current.id != job) {
            return;
        }
        self.walking = None;
        let Some(Writing { scope, hunks: ids }) = self.writing.take() else {
            return;
        };
        let walkthrough = match result {
            Ok(walkthrough) => walkthrough,
            Err(e) => {
                let what = if self.is_tour() {
                    "tour"
                } else {
                    "walkthrough"
                };
                self.message = Some(format!("error: {what} failed: {e:#}"));
                return;
            }
        };
        if self.scope_hunks(&scope).as_ref() != Some(&ids) {
            self.message = Some(
                "The change moved on while the walkthrough was written: run it again".to_string(),
            );
            return;
        }
        let walkthrough = walkthrough.sanitize(&ids.iter().collect());
        if walkthrough.steps.is_empty() {
            self.message = Some(match walkthrough.summary.lines().next() {
                Some(line) if !line.trim().is_empty() => format!("Nothing to show: {line}"),
                _ => "error: the walkthrough came back without steps".to_string(),
            });
            return;
        }
        let saved = SavedWalkthrough {
            scope: scope.clone(),
            hunks: ids,
            walkthrough,
            slide: 0,
            seen: 0,
        };
        let Some(files) = self.scope_files(&scope) else {
            return;
        };
        let deck = deck(&saved, self, files);
        let steps = deck
            .slides
            .iter()
            .filter(|s| s.kind == SlideKind::Step)
            .count();
        let plumbing = saved.walkthrough.plumbing.len();
        self.review.save_walkthrough(saved);
        let left = match plumbing {
            0 => String::new(),
            n => format!(", {} of plumbing left out", hunks(n)),
        };
        // In a tour the menu is where you wait for it, so it opens over it.
        let waiting = self.is_tour() && self.walkthrough_menu.is_some();
        if self.is_typing()
            || self.walkthrough.is_some()
            || (self.walkthrough_menu.is_some() && !waiting)
            || self.arch.open
        {
            self.message = Some(format!(
                "Walkthrough ready: {steps} steps{left} · gw opens it"
            ));
            return;
        }
        self.walkthrough_menu = None;
        self.walkthrough = Some(deck);
        self.last_walkthrough = Some(scope);
        self.message = Some(format!(
            "{steps} steps{left} · l / h next / previous · q close"
        ));
    }

    /// A key pressed while the walkthrough is open.
    pub fn walkthrough_action(&mut self, action: WalkthroughAction) {
        self.message = None;
        let Some(deck) = &mut self.walkthrough else {
            return;
        };
        let last = deck.slides.len() - 1;
        let half = (deck.code_height / 2).max(1);
        match action {
            WalkthroughAction::Next(n) => {
                if deck.slide == last {
                    self.message = Some("Last slide · q closes the walkthrough".to_string());
                }
                deck.go(deck.slide.saturating_add(n));
            }
            WalkthroughAction::Prev(n) => {
                if deck.slide == 0 {
                    self.message = Some("First slide".to_string());
                }
                deck.go(deck.slide.saturating_sub(n));
            }
            WalkthroughAction::First => deck.go(0),
            WalkthroughAction::Last => deck.go(last),
            WalkthroughAction::CodeDown(n) => deck.code_scroll = deck.code_scroll.saturating_add(n),
            WalkthroughAction::CodeUp(n) => deck.code_scroll = deck.code_scroll.saturating_sub(n),
            WalkthroughAction::CodeHalfDown => {
                deck.code_scroll = deck.code_scroll.saturating_add(half)
            }
            WalkthroughAction::CodeHalfUp => {
                deck.code_scroll = deck.code_scroll.saturating_sub(half)
            }
            WalkthroughAction::TextDown(n) => deck.text_scroll = deck.text_scroll.saturating_add(n),
            WalkthroughAction::TextUp(n) => deck.text_scroll = deck.text_scroll.saturating_sub(n),
            WalkthroughAction::Review => self.review_slide(),
            WalkthroughAction::Open => self.leave_walkthrough_for_code(),
            WalkthroughAction::Close => self.close_walkthrough(),
        }
        // Kept as it goes, for how far you got.
        if let Some(deck) = &self.walkthrough {
            let (scope, slide) = (deck.scope.clone(), deck.slide);
            self.review.set_walkthrough_slide(&scope, slide);
        }
    }

    fn close_walkthrough(&mut self) {
        if let Some(deck) = self.walkthrough.take() {
            self.review.set_walkthrough_slide(&deck.scope, deck.slide);
        }
    }

    /// `r`: marks the slide's hunks reviewed, or unmarks them when they all are.
    fn review_slide(&mut self) {
        let Some(deck) = &self.walkthrough else {
            return;
        };
        let hunks = deck.current().hunks.clone();
        if hunks.is_empty() {
            self.message = Some("Nothing to mark on this slide".to_string());
            return;
        }
        self.toggle_hunks_reviewed(&hunks);
        let marked = hunks.iter().all(|&(f, h)| self.is_reviewed(f, h));
        self.message = Some(match (marked, hunks.len()) {
            (true, 1) => "Marked its hunk reviewed".to_string(),
            (true, n) => format!("Marked its {n} hunks reviewed"),
            (false, _) => "Unmarked".to_string(),
        });
    }

    /// `Enter`: closes the walkthrough on the hunk at the top of the code,
    /// in the diff, to read around it, comment on it or ask about it.
    fn leave_walkthrough_for_code(&mut self) {
        let Some(deck) = &self.walkthrough else {
            return;
        };
        let slide = deck.current();
        if self.is_tour() {
            return self.open_tour_file();
        }
        let target = deck
            .code_top
            .or_else(|| slide.code.iter().find_map(Shown::hunk))
            .or_else(|| {
                slide.files.first().and_then(|f| {
                    (!self.diff.files[f.file].hunks.is_empty()).then_some((f.file, 0))
                })
            });
        let Some((file, hunk)) = target else {
            self.message = Some("No changes on this slide to go to".to_string());
            return;
        };
        self.close_walkthrough();
        self.collapsed[file] = false;
        self.unfold_hunk(file, hunk);
        self.rebuild_rows();
        let stops = self.stops(|row| *row == Row::Hunk { file, hunk }, |_| false);
        if let Some(&(page, row)) = stops.first() {
            self.open_page(page, row);
            self.scroll = row;
        }
    }
}

impl App {
    /// `Enter` in a tour: opens the file of the slide's first code piece in
    /// the editor, at its first highlighted line.
    fn open_tour_file(&mut self) {
        let Some(deck) = &self.walkthrough else {
            return;
        };
        let file = deck.current().code.iter().find_map(|shown| match shown {
            Shown::File {
                path,
                from,
                highlight,
                ..
            } => Some((path.clone(), highlight.first().map_or(*from, |h| h.from))),
            _ => None,
        });
        match file {
            Some((path, line)) => self.effect = Some(Effect::OpenInEditor { path, line }),
            None => self.message = Some("No file on this slide to open".to_string()),
        }
    }
}

#[cfg(test)]
mod tests;
