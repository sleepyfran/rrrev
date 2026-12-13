//! The walkthrough picker (`:walkthrough`, or `gw` with none open yet): a
//! saved walkthrough to open, or a new one of everything, of the stack
//! layer under the cursor, or of a part of the change the reviewer
//! describes. In a tour it's the tour menu instead; see `tour.rs`.

use super::super::{Action, App, Mode};
use crate::input::TextInput;
use crate::walkthrough::{Journey, Scope};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkthroughMenu {
    pub entries: Vec<MenuEntry>,
    pub selected: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    /// A saved walkthrough.
    Open(Scope),
    /// A new walkthrough of that scope.
    Write(Scope),
    /// A new walkthrough of a part of the change, described next.
    Describe,
    /// A tour the team shared, by its index in the tour's list.
    Shared(usize),
    /// A new tour following a journey an earlier one suggested.
    Follow(Journey),
    /// The architecture view, as the tour's map.
    Map,
}

/// What the command line starts with after picking “a specific part”.
pub(super) const ABOUT: &str = "walkthrough about ";
/// The same, in a tour.
pub(super) const TOUR_ABOUT: &str = "tour about ";

impl App {
    pub(super) fn open_walkthrough_menu(&mut self) {
        self.drop_stale_walkthroughs();
        if self.is_tour() {
            let entries = self.tour_menu_entries();
            let selected = self
                .walkthrough_menu
                .as_ref()
                .map_or(0, |m| m.selected.min(entries.len() - 1));
            self.walkthrough_menu = Some(WalkthroughMenu { entries, selected });
            return;
        }
        let mut entries: Vec<MenuEntry> = self
            .review
            .walkthroughs()
            .iter()
            .rev()
            .map(|w| MenuEntry::Open(w.scope.clone()))
            .collect();
        entries.push(MenuEntry::Write(Scope::default()));
        if let Some(layer) = self.current_layer() {
            entries.push(MenuEntry::Write(Scope {
                layer: Some(self.diff.sections[layer].title.clone()),
                focus: None,
            }));
        }
        entries.push(MenuEntry::Describe);
        self.walkthrough_menu = Some(WalkthroughMenu {
            entries,
            selected: 0,
        });
    }

    /// The entry's label and what it adds, for the picker.
    pub fn menu_label(&self, entry: &MenuEntry) -> (String, String) {
        if self.is_tour() {
            return self.tour_label(entry);
        }
        let steps = |scope: &Scope| {
            self.review
                .walkthrough(scope)
                .map_or(0, |w| w.walkthrough.steps.len())
        };
        let whole = |scope: &Scope| match (&scope.layer, self.is_stack()) {
            (None, true) => "all layers".to_string(),
            (None, false) => "everything in the change".to_string(),
            (Some(layer), _) => format!("this layer, {layer}"),
        };
        match entry {
            MenuEntry::Open(scope) => {
                let what = match &scope.focus {
                    Some(_) => scope.label(),
                    None => whole(scope),
                };
                let n = steps(scope);
                (
                    format!("Open: {what}"),
                    format!("{n} step{}", if n == 1 { "" } else { "s" }),
                )
            }
            MenuEntry::Write(scope) => {
                let again = if self.review.walkthrough(scope).is_some() {
                    "writes it again"
                } else {
                    ""
                };
                (format!("New: {}", whole(scope)), again.to_string())
            }
            MenuEntry::Describe => (
                "New: a specific part…".to_string(),
                "say which, Claude finds it".to_string(),
            ),
            MenuEntry::Shared(_) | MenuEntry::Follow(_) | MenuEntry::Map => {
                (String::new(), String::new())
            }
        }
    }

    /// While the picker is open, motions move through it, Enter picks, and
    /// anything that closes things closes it.
    pub(in crate::app) fn update_walkthrough_menu(&mut self, action: Action) {
        let Some(menu) = &mut self.walkthrough_menu else {
            return;
        };
        let last = menu.entries.len() - 1;
        match action {
            Action::Down(n) => menu.selected = menu.selected.saturating_add(n).min(last),
            Action::Up(n) => menu.selected = menu.selected.saturating_sub(n),
            Action::Top => menu.selected = 0,
            Action::Bottom => menu.selected = last,
            Action::Select => {
                let entry = menu.entries[menu.selected].clone();
                self.walkthrough_menu = None;
                match entry {
                    MenuEntry::Open(scope) => self.open_saved_walkthrough(&scope),
                    MenuEntry::Write(scope) => self.start_walkthrough(scope),
                    MenuEntry::Describe => {
                        let about = if self.is_tour() { TOUR_ABOUT } else { ABOUT };
                        self.mode = Mode::Command {
                            input: TextInput::new(about),
                        };
                    }
                    MenuEntry::Shared(i) => self.open_shared_tour(i),
                    MenuEntry::Follow(journey) => self.start_walkthrough(Scope {
                        layer: None,
                        focus: Some(super::tour::journey_focus(&journey)),
                    }),
                    MenuEntry::Map => self.open_arch(),
                }
                // A tour comes back to its menu while one is being written.
                self.tour_home();
            }
            Action::ToggleHelp => self.help_scroll = Some(0),
            Action::EnterCommand if self.is_tour() => {
                self.walkthrough_menu = None;
                self.enter_command();
            }
            // In a tour the menu is home: there's nothing under it.
            Action::Quit if self.is_tour() => self.should_quit = true,
            Action::OpenWalkthrough | Action::Cancel if self.is_tour() => {}
            Action::OpenWalkthrough | Action::Cancel | Action::Quit => self.walkthrough_menu = None,
            _ => {}
        }
    }
}
