//! The walkthrough picker (`:walkthrough`, or `gw` with none open yet): a
//! saved walkthrough to open, or a new one of everything, of the stack
//! layer under the cursor, or of a part of the change the reviewer
//! describes.

use super::super::{Action, App, Mode};
use crate::input::TextInput;
use crate::walkthrough::Scope;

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
}

/// What the command line starts with after picking “a specific part”.
pub(super) const ABOUT: &str = "walkthrough about ";

impl App {
    pub(super) fn open_walkthrough_menu(&mut self) {
        self.drop_stale_walkthroughs();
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
                        self.mode = Mode::Command {
                            input: TextInput::new(ABOUT),
                        };
                    }
                }
            }
            Action::ToggleHelp => self.help_scroll = Some(0),
            Action::OpenWalkthrough | Action::Cancel | Action::Quit => self.walkthrough_menu = None,
            _ => {}
        }
    }
}
