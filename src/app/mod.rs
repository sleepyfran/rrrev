//! Review state and everything that changes it. Nothing here touches the
//! terminal or the disk: keys arrive as [`Action`]s, and work that needs the
//! outside world leaves as an [`Effect`] for the main loop.

mod action;
mod arch;
mod ask;
mod column;
mod command;
mod comments;
mod comments_menu;
mod commits;
mod context;
mod file_finder;
mod file_view;
mod goto;
mod grammars;
mod later;
mod layers;
mod lookup;
mod marks;
mod mode;
mod navigation;
mod post;
mod reload;
mod search;
mod since;
mod stack;
mod theme;
mod verdict;
mod view;
mod walkthrough;

#[cfg(test)]
pub(crate) mod test_support;

pub use action::{Action, ArchAction, Effect, GoTo, Spot, VerdictAction, WalkthroughAction};
pub use arch::{ArchState, ArchView, CallQuery, Column};
pub use ask::{Answer, AskPanel};
pub use column::FindChar;
pub use comments_menu::{CommentsMenu, DismissCopied};
pub use commits::CommitsLook;
pub use context::{context_numbers, context_text, is_above};
pub use file_finder::{FileFinder, FinderAction};
pub use file_view::{FileView, Mark};
pub use goto::{Place, Target};
pub use grammars::{EnableLanguage, Grammars};
pub use layers::{Branch, FileFlow, LayerGroup};
pub use layers::{layer_title_of, layer_titles};
pub use lookup::{Hover, ReferencesMenu, hover_text};
pub use marks::Progress;
pub use mode::{AskTarget, CommentTarget, Focus, Mode, View};
pub use post::PostReview;
pub use search::find_matches;
pub use stack::StackPlace;
pub use theme::ThemePicker;
pub use verdict::LineStats;
pub use view::Row;
pub use walkthrough::{Deck, SHARED_DIR, SharedTour, Shown, SlideKind, Tour, WalkthroughMenu};

use std::collections::HashMap;

use crate::appearance::Appearance;
use crate::diff::{Diff, DiffLine, Hunk};
use crate::input::InputAction;
use crate::review::ReviewState;
use crate::theme::{Palette, Theme};

/// An AI run in progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Job {
    /// Matches the run's result to it, so a cancelled run's late answer is
    /// told apart from the current one's.
    pub id: u64,
    pub started: std::time::Instant,
}

pub struct App {
    pub title: String,
    pub diff: Diff,
    pub review: ReviewState,
    pub view: View,
    /// The commits (`gl`), while one of them is on screen in place of the
    /// review.
    pub commits: Option<CommitsLook>,
    /// The listing of the commits, while `gl` waits for it.
    pub listing_commits: Option<Job>,
    /// Set until the list `rrrev commits` asked for is in.
    opens_on_commits: bool,
    /// Goes up when a commit takes the review's place on screen, or gives it
    /// back, for the loop to drop what it keeps by file.
    pub shows: u64,
    /// A stack's pages, layer by layer, each split by `L` into the layers
    /// of `.rrrev/arch.toml` while that's on; empty for a plain diff.
    pub stack: Vec<stack::StackPage>,
    /// What the diff pane shows: a file index, or an index into `pages()`.
    pub page: usize,
    /// Rows of the current page.
    pub rows: Vec<Row>,
    /// Per file: whether its hunks are folded away.
    pub collapsed: Vec<bool>,
    /// Per file and hunk: whether the hunk is folded to its header, as
    /// plumbing hunks start.
    pub hunk_folds: Vec<Vec<bool>>,
    /// Plumbing runs opened by hand, by file, hunk and first line; the rest
    /// stay folded.
    pub open_runs: std::collections::HashSet<(usize, usize, usize)>,
    pub cursor: usize,
    /// The column the cursor wants on code rows; see `column.rs`.
    pub column: usize,
    /// Index of the first visible row.
    pub scroll: usize,
    pub viewport_height: usize,
    pub viewport_width: usize,
    /// Width of each line-number column, sized to the largest number in the diff.
    pub gutter_width: usize,
    pub focus: Focus,
    pub mode: Mode,
    /// Whether the user wants the docked sidebar shown.
    pub show_sidebar: bool,
    /// Too narrow to dock the sidebar; see `set_compact`.
    pub compact: bool,
    /// One-off feedback for the status line, cleared by the next action.
    pub message: Option<String>,
    /// What a language server is busy with, like indexing, for the status line.
    pub lsp_status: Option<String>,
    /// When the diff or the open file last changed under the review, for
    /// the title bar to say so for a moment.
    pub updated: Option<std::time::Instant>,
    pub effect: Option<Effect>,
    /// Id for the next walkthrough run.
    next_job: u64,
    /// The walkthrough run in progress, if any.
    pub walking: Option<Job>,
    /// What that run is about.
    writing: Option<walkthrough::Writing>,
    /// The walkthrough, while it's open.
    pub walkthrough: Option<Deck>,
    /// What the walkthrough last open covered, for `gw` to reopen.
    last_walkthrough: Option<crate::walkthrough::Scope>,
    /// The walkthrough picker, while it's open.
    pub walkthrough_menu: Option<WalkthroughMenu>,
    /// A tour of the project (`rrrev tour`) rather than a review.
    pub tour: Option<Tour>,
    /// The last `/` query, kept for `n` / `N`.
    pub search: Option<String>,
    /// Whether matches of `search` are highlighted; `Esc` turns it off.
    pub highlight_search: bool,
    /// First line shown of the `?` overlay, while it's open.
    pub help_scroll: Option<usize>,
    /// Whether removed lines are shown; `-` hides them, leaving the file as
    /// it is now.
    pub show_removals: bool,
    /// Whether a jj stack shows the change sets made to each layer since
    /// its original version, rather than the whole stack.
    pub interdiff: bool,
    /// Whether the change sets go layer by layer, rather than the latest
    /// first.
    pub stack_order: bool,
    /// The "start over from here?" question for `O`, while it waits for an
    /// answer.
    pub confirm_reset: bool,
    /// Goes up when the diff has to be loaded again for the review's sake
    /// (switching `I`, resetting the originals), for the loop to do it.
    pub source_generation: u64,
    /// Since when the diff has been loading for the review's sake, for the
    /// status line to say so; `None` when it isn't.
    pub switching: Option<std::time::Instant>,
    /// Extra lines of the file shown around hunks, by `(file, hunk)`.
    pub expanded: HashMap<(usize, usize), context::Expansion>,
    /// Questions asked about the code, and their answers.
    pub ask: AskPanel,
    /// Whether the verdict page is open.
    pub show_verdict: bool,
    pub theme: &'static Theme,
    /// The OS's dark or light mode, which picks the theme's variant.
    pub appearance: Appearance,
    /// The colours of the theme's variant for `appearance`, kept alongside them.
    pub palette: Palette,
    pub theme_picker: Option<ThemePicker>,
    /// The list of every comment, while it's open.
    pub comments_menu: Option<CommentsMenu>,
    /// The question after `Y`, while it waits for an answer.
    pub dismiss_prompt: Option<DismissCopied>,
    /// The question whether to build a language's grammar, while it waits
    /// for an answer.
    pub language_prompt: Option<EnableLanguage>,
    /// Which languages have been offered and which grammars are building.
    pub grammars: Grammars,
    /// The whole file the cursor was on, while it's open over the diff.
    pub file_view: Option<FileView>,
    /// The file finder (`<space><space>`), while it's open.
    pub file_finder: Option<FileFinder>,
    /// Where `gd` and its kin jumped from, for `C-o`.
    jumps: Vec<goto::Jump>,
    /// `gr`'s list, while it's open.
    pub references: Option<ReferencesMenu>,
    /// `gh`'s box, while it's open.
    pub hover: Option<Hover>,
    /// Where the cursor's character was drawn last frame (column, row), so
    /// the hover box can sit by the symbol it's about. `None` when it's off
    /// screen.
    pub cursor_cell: Option<(u16, u16)>,
    /// The architecture view, and whether it's open.
    pub arch: ArchView,
    /// The project's `.rrrev/arch.toml`, if it has one.
    arch_config: Option<crate::arch::Project>,
    /// The files under the config's layers; `None` without a config.
    layer_groups: Option<Vec<LayerGroup>>,
    /// Per file, its place in the order the change reads in, once the
    /// architecture is read; empty before.
    flow: Vec<Option<FileFlow>>,
    /// The architecture reads the files are in reading order for: a stack
    /// layer, or `None` for the whole review.
    flowed: std::collections::HashSet<Option<usize>>,
    /// Whether the files list is grouped by layer (`L`).
    pub by_layer: bool,
    /// The "really quit?" question, while it waits for an answer.
    pub confirm_quit: bool,
    /// The pull request under review, for `rrrev pr`.
    pub pull_request: Option<crate::github::PullRequest>,
    /// The "post it?" question, with the review it would post.
    pub confirm_post: Option<PostReview>,
    /// The comments in the review being posted, while it is.
    pub posting: Option<Vec<u64>>,
    pub should_quit: bool,
}

impl App {
    pub fn new(title: String, diff: Diff, review: ReviewState) -> Self {
        let max_line_no = diff
            .files
            .iter()
            .flat_map(|f| &f.hunks)
            .map(|h| (h.old_start + h.old_lines).max(h.new_start + h.new_lines))
            .max()
            .unwrap_or(0);
        let mut app = Self {
            title,
            diff,
            review,
            view: View::Files,
            commits: None,
            listing_commits: None,
            opens_on_commits: false,
            shows: 0,
            stack: Vec::new(),
            page: 0,
            rows: Vec::new(),
            collapsed: Vec::new(),
            hunk_folds: Vec::new(),
            open_runs: Default::default(),
            cursor: 0,
            column: 0,
            scroll: 0,
            viewport_height: 0,
            viewport_width: 0,
            gutter_width: max_line_no.to_string().len(),
            focus: Focus::Diff,
            mode: Mode::Normal,
            show_sidebar: true,
            compact: false,
            message: None,
            lsp_status: None,
            updated: None,
            effect: None,
            next_job: 0,
            walking: None,
            writing: None,
            walkthrough: None,
            last_walkthrough: None,
            walkthrough_menu: None,
            tour: None,
            search: None,
            highlight_search: false,
            help_scroll: None,
            show_removals: true,
            interdiff: false,
            stack_order: false,
            confirm_reset: false,
            source_generation: 0,
            switching: None,
            expanded: HashMap::new(),
            ask: AskPanel::default(),
            show_verdict: false,
            theme: Theme::terminal(),
            appearance: Appearance::Dark,
            palette: Theme::terminal().palette(Appearance::Dark),
            theme_picker: None,
            comments_menu: None,
            dismiss_prompt: None,
            language_prompt: None,
            grammars: Grammars::default(),
            file_view: None,
            file_finder: None,
            jumps: Vec::new(),
            references: None,
            hover: None,
            cursor_cell: None,
            arch: ArchView::default(),
            arch_config: None,
            layer_groups: None,
            flow: Vec::new(),
            flowed: Default::default(),
            by_layer: false,
            confirm_quit: false,
            pull_request: None,
            confirm_post: None,
            posting: None,
            should_quit: false,
        };
        // Plumbing, generated files and files already reviewed start out of
        // the way: a file that's all plumbing folds whole, while plumbing in
        // a file with more to it folds hunk by hunk.
        app.collapsed = (0..app.diff.files.len())
            .map(|f| app.diff.is_plumbing_file(f) || app.file_progress(f).is_complete())
            .collect();
        app.hunk_folds = (0..app.diff.files.len())
            .map(|f| app.plumbing_folds(f))
            .collect();
        // A stack follows its layers.
        app.place_stack();
        if !app.stack.is_empty() {
            app.view = View::Stack;
        }
        app.open_page(0, 0);
        app
    }

    /// True while keys should go to a text field rather than the keymap.
    pub fn is_typing(&self) -> bool {
        matches!(
            self.mode,
            Mode::Comment { .. }
                | Mode::Command { .. }
                | Mode::Search { .. }
                | Mode::Ask { .. }
                | Mode::VerdictMessage { .. }
        )
    }

    pub fn update(&mut self, action: Action) {
        self.dispatch(action);
        if self.is_stack() {
            // The cursor may have moved to a layer not read yet.
            self.want_flow();
        }
    }

    fn dispatch(&mut self, action: Action) {
        self.message = None;
        if self.help_scroll.is_some() {
            self.update_help(action);
            return;
        }
        if self.dismiss_prompt.is_some()
            || self.language_prompt.is_some()
            || self.ask.confirm_clear
            || self.confirm_reset
            || self.confirm_quit
            || self.confirm_post.is_some()
        {
            // Answered through `answer_dismiss_copied`,
            // `answer_enable_language`, `answer_clear_ask`,
            // `answer_reset_originals`, `answer_quit` or `answer_post`;
            // nothing else gets through.
            return;
        }
        // The pickers sit on top of every view, so they take the keys first.
        if self.theme_picker.is_some() {
            self.update_theme_picker(action);
            return;
        }
        if self.walkthrough_menu.is_some() {
            self.update_walkthrough_menu(action);
            return;
        }
        if self.file_finder.is_some() {
            // Its keys go to `finder_action`.
            return;
        }
        if self.arch.open {
            // It has its own keys; the help, the command line and closing
            // get through.
            match action {
                Action::ToggleHelp => self.help_scroll = Some(0),
                Action::EnterCommand => self.enter_command(),
                Action::Quit => self.arch.open = false,
                _ => {}
            }
            return;
        }
        if self.walkthrough.is_some() {
            // It has its own keys; only the help, the command line and
            // closing get through.
            match action {
                Action::ToggleHelp => self.help_scroll = Some(0),
                Action::EnterCommand => self.enter_command(),
                Action::Cancel | Action::Quit => self.walkthrough_action(WalkthroughAction::Close),
                _ => {}
            }
            return;
        }
        if self.hover.is_some() {
            self.update_hover(action);
            return;
        }
        if self.references.is_some() {
            self.update_references(action);
            return;
        }
        if action == Action::FindFile && self.comments_menu.is_none() && !self.show_verdict {
            self.find_file();
            return;
        }
        let mut action = action;
        if self.file_view.is_some() {
            if self.focus == Focus::Diff || matches!(action, Action::ToggleFocus) {
                if matches!(action, Action::ToggleFocus) {
                    self.toggle_focus();
                } else {
                    self.update_file_view(action);
                }
                return;
            }
            match self.sidebar_action_in_file_view(action) {
                Some(next) => action = next,
                None => return,
            }
        }
        if self.comments_menu.is_some() {
            self.update_comments_menu(action);
            self.scroll_into_view();
            return;
        }
        if self.show_verdict {
            // Only closing it, or the help, gets through.
            match action {
                Action::ToggleVerdict | Action::Cancel | Action::Quit => self.show_verdict = false,
                Action::ToggleHelp => self.help_scroll = Some(0),
                _ => {}
            }
            return;
        }
        let action = match self.focus {
            Focus::Diff => action,
            Focus::Sidebar if action.is_horizontal() => return,
            Focus::Sidebar => {
                navigation::sidebar_action(action, self.compact, self.lists_commits())
            }
        };
        let Some(action) = self.action_in_commits(action) else {
            self.scroll_into_view();
            return;
        };
        match action {
            Action::Down(n) => self.move_by(n as isize),
            Action::Up(n) => self.move_by(-(n as isize)),
            action @ (Action::Left(_)
            | Action::Right(_)
            | Action::WordForward { .. }
            | Action::WordBackward { .. }
            | Action::WordEnd { .. }
            | Action::LineStart
            | Action::FirstNonBlank
            | Action::LineEnd
            | Action::FindChar { .. }) => self.move_along(action),
            Action::HalfPageDown => self.move_by(self.half_page()),
            Action::HalfPageUp => self.move_by(-self.half_page()),
            Action::Top => self.cursor = 0,
            Action::Bottom => self.cursor = self.rows.len().saturating_sub(1),
            Action::NextHunk(n) => self.next_hunk(n),
            Action::PrevHunk(n) => self.prev_hunk(n),
            Action::NextFile(n) => self.next_page(n),
            Action::PrevFile(n) => self.prev_page(n),
            Action::NextUnreviewed(n) => self.jump_unreviewed(n, true),
            Action::PrevUnreviewed(n) => self.jump_unreviewed(n, false),
            Action::NextComment(n) => self.jump_comment(n, true),
            Action::PrevComment(n) => self.jump_comment(n, false),
            Action::ScrollCursorTop => self.scroll = self.cursor,
            Action::ScrollCursorCenter => self.scroll_with_above(self.viewport_height / 2),
            Action::ScrollCursorBottom => {
                let cursor = self.current_row().map_or(1, |row| self.row_height(row));
                self.scroll_with_above(self.viewport_height.saturating_sub(cursor))
            }
            Action::ToggleFold => self.toggle_fold(),
            Action::OpenFold => self.set_fold(false),
            Action::CloseFold => self.set_fold(true),
            Action::OpenAllFolds => self.set_all_folds(false),
            Action::CloseAllFolds => self.set_all_folds(true),
            Action::ToggleReviewed => self.toggle_reviewed(),
            Action::TogglePageReviewed => self.toggle_page_or_file_reviewed(),
            Action::ShowView(view) => self.show_view(view),
            Action::ToggleCommits => self.toggle_commits(),
            // Taken by `action_in_commits`.
            Action::NextCommit(_) | Action::PrevCommit(_) => {}
            Action::NextLayer(n) => self.jump_layer(n, true),
            Action::PrevLayer(n) => self.jump_layer(n, false),
            Action::StartVisual => self.toggle_visual(),
            Action::StartComment => self.start_comment(false),
            Action::CommentInEditor => self.start_comment(true),
            Action::DeleteComment => self.delete_comment_under_cursor(),
            Action::EnterCommand => self.enter_command(),
            Action::StartSearch => self.start_search(),
            Action::SearchNext(n) => self.search_next(n, true),
            Action::SearchPrev(n) => self.search_next(n, false),
            Action::SearchWord => self.search_word(),
            Action::ToggleHelp => self.help_scroll = Some(0),
            Action::ToggleFocus => self.toggle_focus(),
            Action::FocusDiff => self.focus = Focus::Diff,
            Action::ToggleSidebar => self.toggle_sidebar(),
            Action::ExpandAbove(n) => self.expand(n, true),
            Action::ExpandBelow(n) => self.expand(n, false),
            Action::ExpandScope => self.expand_scope(),
            Action::ResetContext => self.reset_context(),
            Action::ToggleRemovals => self.toggle_removals(),
            Action::ToggleInterdiff => self.toggle_interdiff(),
            Action::ToggleChangeSetOrder => self.toggle_change_set_order(),
            Action::ToggleByLayer => self.toggle_by_layer(),
            Action::ResetOriginals => self.ask_to_reset_originals(),
            Action::Ask => self.start_ask(),
            Action::ToggleAskPanel => self.toggle_ask_panel(),
            Action::ClearAsk => self.ask_to_clear(),
            Action::PanelDown(n) => self.ask.scroll = self.ask.scroll.saturating_add(n),
            Action::PanelUp(n) => self.ask.scroll = self.ask.scroll.saturating_sub(n),
            Action::Yank => self.yank(),
            Action::CopyForAgent => self.copy_for_agent(),
            Action::ListComments => self.open_comments_menu(),
            Action::ToggleVerdict => self.show_verdict = true,
            Action::OpenWalkthrough => self.open_walkthrough(),
            Action::OpenArch => self.open_arch(),
            Action::PickTheme => self.open_theme_picker(),
            Action::FindFile => self.find_file(),
            Action::Select => match self.current_row() {
                Some(Row::File { .. } | Row::Hunk { .. } | Row::Plumbing { .. }) => {
                    self.toggle_fold()
                }
                Some(Row::Line { .. } | Row::Context { .. }) => self.open_file_view(),
                _ => {}
            },
            Action::GoTo(kind) => self.go_to(kind),
            Action::References => self.references(),
            Action::Hover => self.hover(),
            Action::JumpBack => self.jump_back(),
            Action::GoLater => self.go_later(),
            Action::Cancel => {
                if self.focus == Focus::Sidebar {
                    self.focus = Focus::Diff;
                } else if self.mode == Mode::Normal {
                    // Esc puts things away one at a time: the search
                    // highlight, then the ask panel.
                    if self.highlighted_search().is_some() {
                        self.clear_search_highlight();
                    } else {
                        self.ask.open = false;
                    }
                }
                self.mode = Mode::Normal;
            }
            Action::Quit => self.confirm_quit = true,
        }
        self.scroll_into_view();
    }

    /// Answers the "really quit?" question.
    pub fn answer_quit(&mut self, quit: bool) {
        self.message = None;
        if std::mem::take(&mut self.confirm_quit) && quit {
            self.should_quit = true;
        }
    }

    /// Handles a key typed into the comment box, the `:` line or the `/` line.
    pub fn update_input(&mut self, action: InputAction) {
        self.message = None;
        match self.mode {
            Mode::Command { .. } => self.command_input(action),
            Mode::Comment { .. } => self.comment_input(action),
            Mode::Search { .. } => self.search_input(action),
            Mode::Ask { .. } => self.ask_input(action),
            Mode::VerdictMessage { .. } => self.verdict_message_input(action),
            Mode::Normal | Mode::Visual { .. } => {}
        }
    }

    /// While `?` is open, motions scroll it and anything that closes things
    /// closes it; everything else waits. How far it can scroll depends on how
    /// the help wraps, so the UI caps the scroll when it draws.
    fn update_help(&mut self, action: Action) {
        let Some(scroll) = self.help_scroll else {
            return;
        };
        let half = self.half_page().unsigned_abs();
        self.help_scroll = match action {
            Action::Down(n) => Some(scroll.saturating_add(n)),
            Action::Up(n) => Some(scroll.saturating_sub(n)),
            Action::HalfPageDown => Some(scroll.saturating_add(half)),
            Action::HalfPageUp => Some(scroll.saturating_sub(half)),
            Action::Top => Some(0),
            Action::Bottom => Some(usize::MAX),
            Action::ToggleHelp | Action::Cancel | Action::Quit => None,
            _ => Some(scroll),
        };
    }

    pub fn current_row(&self) -> Option<Row> {
        self.rows.get(self.cursor).copied()
    }

    /// The file under the cursor: the page itself in the files view, the
    /// cursor row's file in the stack view (none on a page header).
    pub fn current_file(&self) -> Option<usize> {
        match self.view {
            View::Files => (self.page < self.diff.files.len()).then_some(self.page),
            View::Stack => self.current_row().and_then(Row::file),
        }
    }

    pub fn hunk(&self, file: usize, hunk: usize) -> &Hunk {
        &self.diff.files[file].hunks[hunk]
    }

    pub fn line(&self, file: usize, hunk: usize, line: usize) -> &DiffLine {
        &self.hunk(file, hunk).lines[line]
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    #[test]
    fn quitting_asks_first() {
        let mut app = sample_app();
        app.update(Action::Quit);
        assert!(app.confirm_quit && !app.should_quit);
        // While it's up, nothing else gets through.
        app.update(Action::Down(1));
        assert_eq!(app.cursor, 0);
        // No stays.
        app.answer_quit(false);
        assert!(!app.confirm_quit && !app.should_quit);
        // Yes quits.
        app.update(Action::Quit);
        app.answer_quit(true);
        assert!(app.should_quit);
    }

    #[test]
    fn help_scrolls_and_closes_without_acting() {
        let mut app = sample_app();
        app.update(Action::ToggleHelp);
        assert_eq!(app.help_scroll, Some(0));
        app.update(Action::Down(3));
        app.update(Action::NextFile(1));
        assert_eq!(app.help_scroll, Some(3));
        assert_eq!(app.page, 0);
        app.update(Action::Bottom);
        assert_eq!(app.help_scroll, Some(usize::MAX));
        // `q` closes the help rather than quitting.
        app.update(Action::Quit);
        assert_eq!(app.help_scroll, None);
        assert!(!app.should_quit);
    }

    #[test]
    fn empty_diff_is_harmless() {
        let mut app = app_with(Vec::new());
        assert!(app.rows.is_empty());
        for action in [
            Action::Down(1),
            Action::NextFile(1),
            Action::NextUnreviewed(1),
            Action::TogglePageReviewed,
            Action::ShowView(View::Stack),
            Action::NextLayer(1),
            Action::StartComment,
            Action::NextComment(1),
        ] {
            app.update(action);
        }
        assert_eq!(app.current_file(), None);
    }
}
