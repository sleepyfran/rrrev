use std::path::PathBuf;

use super::View;
use super::column::FindChar;
use crate::ask::AskRequest;
use crate::diff::{Source, Span};
use crate::export::Format;
use crate::theme::Theme;
use crate::walkthrough::WalkthroughRequest;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Down(usize),
    Up(usize),
    /// `h` / `l`: along the line, on code rows.
    Left(usize),
    Right(usize),
    /// `w` / `W`: to the next word's (or WORD's) start.
    WordForward {
        n: usize,
        big: bool,
    },
    /// `b` / `B`: back to a word's start.
    WordBackward {
        n: usize,
        big: bool,
    },
    /// `e` / `E`: to a word's end.
    WordEnd {
        n: usize,
        big: bool,
    },
    /// `0`: the start of the line.
    LineStart,
    /// `^`: the line's first non-blank character.
    FirstNonBlank,
    /// `$`: the end of the line.
    LineEnd,
    /// `f` / `F` / `t` and a character.
    FindChar {
        n: usize,
        find: FindChar,
    },
    HalfPageDown,
    HalfPageUp,
    Top,
    Bottom,
    NextHunk(usize),
    PrevHunk(usize),
    NextFile(usize),
    PrevFile(usize),
    NextUnreviewed(usize),
    PrevUnreviewed(usize),
    NextComment(usize),
    PrevComment(usize),
    ScrollCursorTop,
    ScrollCursorCenter,
    ScrollCursorBottom,
    ToggleFold,
    OpenFold,
    CloseFold,
    OpenAllFolds,
    CloseAllFolds,
    ToggleReviewed,
    /// `R`: the file under the cursor, on the current page; on a stack
    /// page's header, the whole page.
    TogglePageReviewed,
    /// `gs` / `gf`: the stack's layers, or the files.
    ShowView(View),
    /// `gl`: the commits in the sidebar, or the review again.
    ToggleCommits,
    /// `]l` / `[l`: the next / previous commit, once they're listed.
    NextCommit(usize),
    PrevCommit(usize),
    /// `]s` / `[s`: the next / previous stack layer.
    NextLayer(usize),
    PrevLayer(usize),
    StartVisual,
    StartComment,
    CommentInEditor,
    DeleteComment,
    EnterCommand,
    StartSearch,
    SearchNext(usize),
    SearchPrev(usize),
    /// `*`: search for the word under the cursor, without moving.
    SearchWord,
    ToggleHelp,
    ToggleFocus,
    FocusDiff,
    ToggleSidebar,
    /// `[e` / `]e`: more of the file above / below the hunk, in steps.
    ExpandAbove(usize),
    ExpandBelow(usize),
    /// `ze`: the whole function the hunk is in.
    ExpandScope,
    /// `zE`: drop all the extra context.
    ResetContext,
    /// `-`: show / hide removed lines, leaving the file as it is now.
    ToggleRemovals,
    /// `I`: in a jj stack, the change sets made to each layer since its
    /// original version, or the whole stack again.
    ToggleInterdiff,
    /// `o`: in the change sets, the latest first, or layer by layer.
    ToggleChangeSetOrder,
    /// `L`: the files list grouped by the architecture's layers, or flat.
    ToggleByLayer,
    /// `O`: asks before the stack as it is now becomes what `I` lists
    /// change sets since.
    ResetOriginals,
    /// `a`: ask the AI about the line, selection or hunk.
    Ask,
    /// `A`: show / hide the ask panel.
    ToggleAskPanel,
    /// Asks whether to forget every question and answer in the ask panel.
    ClearAsk,
    /// `C-e` / `C-y`: scroll the ask panel.
    PanelDown(usize),
    PanelUp(usize),
    /// `y`: copy the line, selection or comment to the clipboard.
    Yank,
    /// `Y`: copy every comment, as `path:line` and its text, for an agent.
    CopyForAgent,
    /// `gc` / `:comments`: the list of every comment.
    ListComments,
    /// `S`: the summary of the review, and its verdict.
    ToggleVerdict,
    /// `gw`: the saved walkthrough.
    OpenWalkthrough,
    /// `ga`: the architecture view.
    OpenArch,
    /// `T`: the theme picker.
    PickTheme,
    /// `<space><space>`: the file finder.
    FindFile,
    Select,
    /// `gd` / `gy` / `gi`: ask the language server where the symbol under
    /// the cursor is defined.
    GoTo(GoTo),
    /// `gr`: every reference to the symbol under the cursor.
    References,
    /// `gh`: what the language server says about the symbol under the cursor.
    Hover,
    /// `C-o`: back to where the cursor jumped from.
    JumpBack,
    /// `gu`: in a stack, to where a layer above changes the lines under
    /// the cursor.
    GoLater,
    Cancel,
    Quit,
}

impl Action {
    /// Motions along a line, which mean nothing in the sidebar.
    pub fn is_horizontal(self) -> bool {
        matches!(
            self,
            Action::Left(_)
                | Action::Right(_)
                | Action::WordForward { .. }
                | Action::WordBackward { .. }
                | Action::WordEnd { .. }
                | Action::LineStart
                | Action::FirstNonBlank
                | Action::LineEnd
                | Action::FindChar { .. }
        )
    }
}

/// Keys on the verdict page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerdictAction {
    Approve,
    RequestChanges,
    Comment,
    /// Write or edit the message to the author.
    Message,
    /// Take the verdict back.
    Clear,
    CopyForAgent,
    Export,
    /// Post the review to the pull request it's of.
    Post,
    Close,
}

/// Keys in the walkthrough.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkthroughAction {
    Next(usize),
    Prev(usize),
    First,
    Last,
    /// Scroll the code.
    CodeDown(usize),
    CodeUp(usize),
    CodeHalfDown,
    CodeHalfUp,
    /// Scroll the explanation.
    TextDown(usize),
    TextUp(usize),
    /// Mark the slide's hunks reviewed.
    Review,
    /// Close it on the code at the top of the slide, in the diff.
    Open,
    Close,
}

/// Keys in the architecture view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchAction {
    Left,
    Right,
    Up,
    Down,
    /// Into the focus view, or onto the module highlighted in it, or the
    /// diff of the one in the middle.
    Enter,
    /// The highlighted module's changes, in the diff.
    OpenDiff,
    ToggleReviewed,
    /// Which modules the bands show.
    Filter,
    /// Shows or hides the functions the review touches.
    ToggleFunctions,
    /// Back to the module centred before.
    Back,
    /// `Tab` / `S-Tab`: the config's next or previous view.
    NextView,
    PrevView,
    Close,
}

/// Work `update` can't do itself, for the main loop to carry out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Edit the comment being written in `$EDITOR`, then call `finish_editor`.
    OpenEditor {
        initial: String,
    },
    /// Enter in the file view: open the file in Neovim at `line` (1-based)
    /// and `column` (a 1-based byte), handing it the terminal until it
    /// quits, then reload the diff. `contents` is the text the view shows:
    /// a file on disk that isn't that version doesn't open, as its edits
    /// wouldn't be to what's on screen.
    OpenInNeovim {
        path: String,
        line: u32,
        column: usize,
        contents: Source,
    },
    Export {
        format: Format,
        path: Option<PathBuf>,
    },
    /// Write a walkthrough in the background, then call `finish_walkthrough`
    /// with the same `job`.
    /// `span` is where to read the files it shows, when it's about a
    /// stack layer.
    WalkThrough {
        job: u64,
        request: WalkthroughRequest,
        span: Option<Span>,
    },
    /// In a tour, `Enter` on a slide: open `path` in the editor at `line`.
    OpenInEditor {
        path: String,
        line: u32,
    },
    /// `:tour share`: write `json` to `path`, from the repository root.
    ShareTour {
        path: String,
        json: String,
    },
    /// Stop that job; its result, if one still arrives, is ignored.
    CancelWalkThrough {
        job: u64,
    },
    /// Answer a question in the background, then call `finish_ask` with the
    /// same `job`.
    Ask {
        job: u64,
        request: AskRequest,
    },
    CancelAsk {
        job: u64,
    },
    /// Put `text` on the system clipboard.
    Copy {
        text: String,
    },
    /// Keep `theme` for the next session.
    SaveTheme {
        theme: &'static Theme,
    },
    /// `:lsp`: say how the language servers are doing, or restart them.
    Lsp {
        restart: bool,
    },
    /// Ask the language server for `spot`'s definition, then call
    /// `finish_go_to`.
    GoTo {
        kind: GoTo,
        spot: Spot,
    },
    /// Ask for `spot`'s references, then call `finish_references`.
    References {
        spot: Spot,
    },
    /// Ask about `spot`, then call `finish_hover`.
    Hover {
        spot: Spot,
    },
    /// Build the language's grammar in the background, then call
    /// `finish_enable_language`.
    EnableLanguage {
        name: String,
    },
    /// Read the architecture at both ends of `span`, or of the whole review
    /// without one, in the background, then call `finish_arch` with the
    /// same `job`. `moves` are the renames in it, old path to new.
    LoadArch {
        job: u64,
        moves: std::collections::BTreeMap<String, String>,
        span: Option<crate::diff::Span>,
    },
    /// List the review's commits in the background, then call
    /// `finish_commits` with the same `job`.
    ListCommits {
        job: u64,
    },
    /// Load what one of them changed in the background, then call
    /// `finish_commit` with the same `job`.
    LoadCommit {
        job: u64,
        id: String,
    },
    /// List the repository's files, then call `finish_list_files`.
    ListFiles,
    /// Read a file outside the review from disk, then call
    /// `finish_open_file`.
    OpenFile {
        path: String,
    },
    /// Post the review to the pull request in the background, then call
    /// `finish_post`.
    PostReview {
        pr: Box<crate::github::PullRequest>,
        post: Box<super::PostReview>,
    },
}

/// What `gd` and its kin look for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoTo {
    Definition,
    TypeDefinition,
    Implementation,
}

impl GoTo {
    pub fn method(self) -> &'static str {
        match self {
            GoTo::Definition => "textDocument/definition",
            GoTo::TypeDefinition => "textDocument/typeDefinition",
            GoTo::Implementation => "textDocument/implementation",
        }
    }

    pub fn noun(self) -> &'static str {
        match self {
            GoTo::Definition => "definition",
            GoTo::TypeDefinition => "type definition",
            GoTo::Implementation => "implementation",
        }
    }
}

/// A place in the code as the user sees it: a file relative to the working
/// folder, a 0-based line, the byte the cursor is on and that line's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spot {
    pub path: String,
    pub line: u32,
    pub column: usize,
    pub text: String,
}
