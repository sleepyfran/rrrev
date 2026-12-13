//! A tour of the project (`rrrev tour`): walkthroughs with no change
//! behind them. The tour menu is home: the big picture, journeys through
//! the code it suggests next, tours the team checked into `.rrrev/tours`,
//! and the map (`:arch`). A tour can be shared by writing it there.

use super::super::{App, Effect};
use super::menu::MenuEntry;
use crate::walkthrough::{Journey, SavedWalkthrough, Scope};

/// Where tours the team shares live, from the repository root.
pub const SHARED_DIR: &str = ".rrrev/tours";

/// What a tour starts with, read by the main loop.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tour {
    /// Tours checked into [`SHARED_DIR`], with their code read again.
    pub shared: Vec<SharedTour>,
    /// For each of your saved tours, how many of its code pieces show
    /// something else now than when it was written.
    pub drift: Vec<(Scope, usize)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedTour {
    /// Its file name, without `.json`.
    pub name: String,
    pub saved: SavedWalkthrough,
    /// How many of its code pieces show something else now.
    pub drift: usize,
}

impl App {
    pub fn is_tour(&self) -> bool {
        self.tour.is_some()
    }

    /// Starts a tour: follows `about` right away when given, writes the big
    /// picture when there's no tour yet, and opens the tour menu.
    pub fn start_tour(&mut self, tour: Tour, about: Option<String>) {
        let first = self.review.walkthroughs().is_empty() && tour.shared.is_empty();
        self.tour = Some(tour);
        match about.filter(|a| !a.trim().is_empty()) {
            Some(about) => self.start_walkthrough(Scope {
                layer: None,
                focus: Some(about),
            }),
            None if first => self.start_walkthrough(Scope::default()),
            None => {}
        }
        self.open_walkthrough_menu();
    }

    /// In a tour, the menu is home: it comes back whenever nothing else is
    /// open.
    pub fn tour_home(&mut self) {
        if self.is_tour()
            && self.walkthrough.is_none()
            && self.walkthrough_menu.is_none()
            && !self.arch.open
            && self.help_scroll.is_none()
            && self.theme_picker.is_none()
            && !self.is_typing()
        {
            self.open_walkthrough_menu();
        }
    }

    /// The tour menu: your tours, the team's, the big picture, journeys to
    /// follow next, one of your own, and the map.
    pub(super) fn tour_menu_entries(&self) -> Vec<MenuEntry> {
        let saved = self.review.walkthroughs();
        let mut entries: Vec<MenuEntry> = saved
            .iter()
            .rev()
            .map(|w| MenuEntry::Open(w.scope.clone()))
            .collect();
        if let Some(tour) = &self.tour {
            for (i, shared) in tour.shared.iter().enumerate() {
                if self.review.walkthrough(&shared.saved.scope).is_none() {
                    entries.push(MenuEntry::Shared(i));
                }
            }
        }
        let big_picture = Scope::default();
        if self.review.walkthrough(&big_picture).is_none() {
            entries.push(MenuEntry::Write(big_picture.clone()));
        }
        for journey in self.journeys() {
            entries.push(MenuEntry::Follow(journey));
        }
        entries.push(MenuEntry::Describe);
        if self.arch_config.is_some() {
            entries.push(MenuEntry::Map);
        }
        if self.review.walkthrough(&big_picture).is_some() {
            entries.push(MenuEntry::Write(big_picture));
        }
        entries
    }

    /// For a new tour's prompt: the journeys already taken or offered, so
    /// it suggests others.
    pub(super) fn tour_offered(&self) -> String {
        let mut offered: Vec<String> = self
            .review
            .walkthroughs()
            .iter()
            .filter_map(|w| w.scope.focus.clone())
            .collect();
        offered.extend(self.journeys().into_iter().map(|j| j.title));
        if offered.is_empty() {
            return String::new();
        }
        let list: String = offered.iter().map(|t| format!("- {t}\n")).collect();
        format!("Journeys already taken or offered; suggest others, not these again:\n{list}\n")
    }

    /// The journeys the tours so far suggest, the big picture's first,
    /// leaving out those already taken.
    fn journeys(&self) -> Vec<Journey> {
        let mut saved: Vec<&SavedWalkthrough> = self.review.walkthroughs().iter().collect();
        if let Some(tour) = &self.tour {
            saved.extend(tour.shared.iter().map(|s| &s.saved));
        }
        saved.sort_by_key(|w| w.scope.focus.is_some());
        let taken: Vec<&str> = saved
            .iter()
            .filter_map(|w| w.scope.focus.as_deref())
            .collect();
        let mut journeys: Vec<Journey> = Vec::new();
        for journey in saved.iter().flat_map(|w| &w.walkthrough.journeys) {
            let focus = journey_focus(journey);
            if !taken.contains(&focus.as_str())
                && !journeys.iter().any(|j| j.title == journey.title)
            {
                journeys.push(journey.clone());
            }
        }
        journeys
    }

    /// Whether the tour of `focus` is the one being written.
    fn is_writing(&self, focus: Option<&str>) -> bool {
        self.writing
            .as_ref()
            .is_some_and(|w| w.scope.focus.as_deref() == focus)
    }

    /// The menu's label and detail for an entry of the tour menu.
    pub(super) fn tour_label(&self, entry: &MenuEntry) -> (String, String) {
        let (label, detail) = self.tour_label_alone(entry);
        let writing = match entry {
            MenuEntry::Write(scope) => self.is_writing(scope.focus.as_deref()),
            MenuEntry::Follow(journey) => self.is_writing(Some(&journey_focus(journey))),
            _ => false,
        };
        if writing {
            (label, "being written…".to_string())
        } else {
            (label, detail)
        }
    }

    fn tour_label_alone(&self, entry: &MenuEntry) -> (String, String) {
        let name = |scope: &Scope| match &scope.focus {
            Some(focus) => format!("Follow: {}", focus.trim()),
            None => "The big picture".to_string(),
        };
        match entry {
            MenuEntry::Open(scope) => {
                let mut detail = self
                    .review
                    .walkthrough(scope)
                    .map_or(String::new(), progress);
                let drift = self
                    .tour
                    .as_ref()
                    .and_then(|t| t.drift.iter().find(|(s, _)| s == scope).map(|&(_, n)| n));
                if let Some(n @ 1..) = drift {
                    detail += &format!(" · {} changed since", pieces(n));
                }
                (name(scope), detail)
            }
            MenuEntry::Shared(i) => {
                let Some(shared) = self.tour.as_ref().and_then(|t| t.shared.get(*i)) else {
                    return (String::new(), String::new());
                };
                let detail = match shared.drift {
                    0 => format!("from the team · {SHARED_DIR}/{}.json", shared.name),
                    n => format!("from the team · {} changed since", pieces(n)),
                };
                (name(&shared.saved.scope), detail)
            }
            MenuEntry::Write(scope) => {
                let again = self.review.walkthrough(scope).is_some();
                (
                    if again {
                        "Write the big picture again".to_string()
                    } else {
                        "New: the big picture".to_string()
                    },
                    "the parts, the core ideas, where things go".to_string(),
                )
            }
            MenuEntry::Follow(journey) => (format!("Follow: {}", journey.title), "new".to_string()),
            MenuEntry::Describe => (
                "Follow something else…".to_string(),
                "say what, Claude traces it".to_string(),
            ),
            MenuEntry::Map => (
                "Map: the layers and who uses whom".to_string(),
                ":arch".to_string(),
            ),
        }
    }

    /// Picks a shared tour: it becomes one of yours, so your place in it is
    /// kept, and opens.
    pub(super) fn open_shared_tour(&mut self, index: usize) {
        let Some(shared) = self
            .tour
            .as_ref()
            .and_then(|t| t.shared.get(index))
            .cloned()
        else {
            return;
        };
        let scope = shared.saved.scope.clone();
        if let Some(tour) = &mut self.tour {
            tour.drift.push((scope.clone(), shared.drift));
        }
        self.review.save_walkthrough(SavedWalkthrough {
            slide: 0,
            seen: 0,
            ..shared.saved
        });
        self.open_saved_walkthrough(&scope);
    }

    /// `:tour share`: writes the tour open (or last open) into
    /// [`SHARED_DIR`], for the team to commit.
    pub(super) fn share_tour(&mut self) {
        let scope = self
            .walkthrough
            .as_ref()
            .map(|d| d.scope.clone())
            .or_else(|| self.last_walkthrough.clone());
        let Some(saved) = scope.and_then(|s| self.review.walkthrough(&s)) else {
            self.message = Some("Open a tour first, then :tour share".to_string());
            return;
        };
        let shared = SavedWalkthrough {
            slide: 0,
            seen: 0,
            ..saved.clone()
        };
        let name = match &shared.scope.focus {
            Some(focus) => slug(focus),
            None => "big-picture".to_string(),
        };
        match serde_json::to_string_pretty(&shared) {
            Ok(json) => {
                self.effect = Some(Effect::ShareTour {
                    path: format!("{SHARED_DIR}/{name}.json"),
                    json,
                })
            }
            Err(e) => self.message = Some(format!("error: could not share it: {e}")),
        }
    }
}

/// What a tour is asked to follow for `journey`.
pub(super) fn journey_focus(journey: &Journey) -> String {
    journey.title.trim().to_string()
}

/// How far into a saved tour you got, for the menu.
fn progress(saved: &SavedWalkthrough) -> String {
    // The overview, then a slide per step.
    let total = saved.walkthrough.steps.len() + 1;
    let seen = (saved.seen.max(saved.slide) + 1).min(total);
    if seen == total {
        format!("read all {total}")
    } else {
        format!("read {seen} of {total}")
    }
}

fn pieces(n: usize) -> String {
    format!("{n} piece{}", if n == 1 { "" } else { "s" })
}

/// A file name for a tour about `text`: its first few words, lowercase,
/// joined by dashes.
pub fn slug(text: &str) -> String {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(6)
        .map(str::to_lowercase)
        .collect();
    if words.is_empty() {
        "tour".to_string()
    } else {
        words.join("-")
    }
}
