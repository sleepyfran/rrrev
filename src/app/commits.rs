//! Looking at a review's commits one by one (`gl`): the sidebar lists them,
//! by layer in a stack, and the one picked there is a page of its own.
//!
//! It's only a look. The review is set aside whole while it lasts and comes
//! back as it was, and nothing done meanwhile is saved: a commit shows
//! changes a later one may have undone, so marks and comments on it would
//! have nowhere to go.

use std::time::Instant;

use super::arch::ArchState;
use super::{Action, App, Effect, Focus, Job, Row, View};
use crate::arch::Callers;
use crate::diff::commits::{CommitList, MOST};
use crate::diff::{Diff, UNCOMMITTED};
use crate::review::ReviewState;

const REVIEW_ONLY: &str = "Commits are only for looking: nothing is marked or saved here";

/// The commits being looked at.
pub struct CommitsLook {
    pub list: CommitList,
    /// The commit picked, counted across the groups.
    pub selected: usize,
    /// The commit on screen, which lags behind while the picked one loads.
    shown: Option<usize>,
    /// Whether the sidebar lists the commits, rather than the files of the
    /// one on screen (`gf`).
    pub listed: bool,
    /// Whether `q` quits, as rrrev started here (`rrrev commits`).
    pub quits: bool,
    /// The load of the picked commit, while it's on its way.
    pub loading: Option<Job>,
    /// The review, to go back to.
    review: Box<App>,
}

impl App {
    /// Whether a commit is on screen in place of the review.
    pub fn in_commits(&self) -> bool {
        self.commits.is_some()
    }

    /// Whether the sidebar lists commits.
    pub fn lists_commits(&self) -> bool {
        self.commits.as_ref().is_some_and(|look| look.listed)
    }

    /// `gl`: the commits in the sidebar; pressed there again, the review.
    pub(super) fn toggle_commits(&mut self) {
        if self.is_tour() {
            self.message = Some("A tour has no commits to list".to_string());
            return;
        }
        match &mut self.commits {
            Some(look) if look.listed => self.leave_commits(),
            Some(look) => {
                look.listed = true;
                if !self.stack.is_empty() {
                    self.set_view(View::Stack);
                }
                self.focus_commits();
            }
            None if self.listing_commits.is_some() => {}
            None => {
                let job = self.new_job();
                self.listing_commits = Some(job);
                self.effect = Some(Effect::ListCommits { job: job.id });
            }
        }
    }

    /// `rrrev commits`: straight to the list, where `q` quits.
    pub fn start_on_commits(&mut self) {
        self.opens_on_commits = true;
        self.toggle_commits();
    }

    fn new_job(&mut self) -> Job {
        let id = self.next_job;
        self.next_job += 1;
        Job {
            id,
            started: Instant::now(),
        }
    }

    fn focus_commits(&mut self) {
        self.show_sidebar = true;
        self.focus = Focus::Sidebar;
    }

    /// Whether the diff can be swapped for a commit's right now, without
    /// pulling something open out from under the user.
    pub fn can_show_commits(&self) -> bool {
        self.is_undisturbed()
            && self.file_finder.is_none()
            && self.file_view.is_none()
            && !self.arch.open
    }

    /// Takes the commits asked for with `Effect::ListCommits` and picks the
    /// newest one, or in a stack the newest of the layer the cursor is in.
    pub fn finish_commits(&mut self, job: u64, result: anyhow::Result<CommitList>) {
        if self.listing_commits.is_none_or(|j| j.id != job) {
            return;
        }
        self.listing_commits = None;
        let quits = std::mem::take(&mut self.opens_on_commits);
        let list = match result {
            Ok(list) if list.len() > 0 => list,
            Ok(_) => {
                self.message = Some("There are no commits in this review".to_string());
                return;
            }
            Err(e) => {
                self.message = Some(format!("error: cannot list the commits: {e:#}"));
                return;
            }
        };
        let selected = self.commit_here(&list);
        let message = if list.latest {
            Some("This review has no commits, so these are the latest ones".to_string())
        } else {
            list.cut
                .then(|| format!("Too many commits to list: only the latest {MOST} are here"))
        };

        let blank = App::new(String::new(), Diff::default(), ReviewState::default());
        let mut review = std::mem::replace(self, blank);
        self.take_session(&mut review);
        self.shows = review.shows + 1;
        review.drop_unfinished_arch();
        self.commits = Some(CommitsLook {
            list,
            selected,
            shown: None,
            listed: true,
            quits,
            loading: None,
            review: Box::new(review),
        });
        self.focus_commits();
        self.load_commit();
        self.message = message;
    }

    /// An architecture still being read, or asked about, would be answered
    /// while the review is away: it's read again once it's needed instead.
    fn drop_unfinished_arch(&mut self) {
        let unfinished = match &self.arch.state {
            ArchState::Loading { .. } => true,
            ArchState::Ready(views) => views
                .iter()
                .flat_map(|v| v.arch.functions.iter().flatten())
                .any(|f| matches!(f.callers, Callers::Asking(_))),
            _ => false,
        };
        if unfinished {
            self.arch.state = ArchState::NotLoaded;
        }
    }

    /// The commit to start on: in a stack, the newest of the cursor's layer,
    /// or of the nearest one below with any. On what isn't committed yet,
    /// its own entry, which is the first.
    fn commit_here(&self, list: &CommitList) -> usize {
        let Some(layer) = self.current_layer() else {
            return 0;
        };
        let on_uncommitted = self.diff.sections[layer].title == UNCOMMITTED;
        if on_uncommitted && list.get(0).is_some_and(|c| c.is_uncommitted()) {
            return 0;
        }
        self.diff.sections[..=layer]
            .iter()
            .rev()
            .find_map(|section| {
                let mut first = 0;
                for group in &list.groups {
                    let titled = group.title.as_deref() == Some(section.title.as_str());
                    if titled && !group.commits.is_empty() {
                        return Some(first);
                    }
                    // In a jj stack each layer is a change, listed as one.
                    let own = group
                        .commits
                        .iter()
                        .position(|c| c.title() == section.title);
                    if let Some(at) = own {
                        return Some(first + at);
                    }
                    first += group.commits.len();
                }
                None
            })
            .unwrap_or(0)
    }

    /// Asks for the picked commit, unless it's on screen already.
    fn load_commit(&mut self) {
        let job = self.new_job();
        let Some(look) = &mut self.commits else {
            return;
        };
        look.loading = None;
        if look.shown == Some(look.selected) {
            return;
        }
        if let Some(commit) = look.list.get(look.selected) {
            look.loading = Some(job);
            self.effect = Some(Effect::LoadCommit {
                job: job.id,
                id: commit.id.clone(),
            });
        }
    }

    /// Takes the commit asked for with `Effect::LoadCommit` and shows it.
    pub fn finish_commit(&mut self, job: u64, result: anyhow::Result<Diff>) {
        let Some(look) = &mut self.commits else {
            return;
        };
        if look.loading.is_none_or(|j| j.id != job) {
            return;
        }
        look.loading = None;
        let diff = match result {
            Ok(diff) => diff,
            Err(e) => {
                self.message = Some(format!("error: cannot show that commit: {e:#}"));
                return;
            }
        };
        look.shown = Some(look.selected);
        let listed = look.listed;
        let title = look.list.get(look.selected).map_or_else(String::new, |c| {
            if c.is_uncommitted() {
                c.title()
            } else {
                format!("commit {}", c.title())
            }
        });
        let mut fresh = App::new(title, diff, ReviewState::default());
        fresh.commits = self.commits.take();
        fresh.message = self.message.take();
        fresh.take_session(self);
        fresh.shows = self.shows + 1;
        fresh.rebuild_rows();
        if !listed {
            fresh.set_view(View::Files);
        }
        *self = fresh;
    }

    /// Back to the review, as it was left.
    fn leave_commits(&mut self) {
        let Some(look) = self.commits.take() else {
            return;
        };
        let mut review = *look.review;
        let (focus, show_sidebar) = (review.focus, review.show_sidebar);
        review.take_session(self);
        (review.focus, review.show_sidebar) = (focus, show_sidebar);
        review.shows = self.shows + 1;
        review.message = None;
        *self = review;
        self.rebuild_rows();
        self.scroll_into_view();
        self.want_flow();
    }

    /// Moves `n` commits on or back.
    fn move_commit(&mut self, n: usize, forward: bool) {
        let Some(look) = &mut self.commits else {
            self.message = Some("gl lists the commits first".to_string());
            return;
        };
        let last = look.list.len().saturating_sub(1);
        let to = if forward {
            look.selected.saturating_add(n).min(last)
        } else {
            look.selected.saturating_sub(n)
        };
        if to == look.selected {
            self.message = Some(
                if forward {
                    "Last commit"
                } else {
                    "First commit"
                }
                .to_string(),
            );
            return;
        }
        look.selected = to;
        self.load_commit();
    }

    /// `]s` / `[s`: the first commit of the next layer, or back to the start
    /// of this one, then of the one before.
    fn move_commit_layer(&mut self, n: usize, forward: bool) {
        let Some(look) = &mut self.commits else {
            return;
        };
        if look.list.groups.iter().all(|g| g.title.is_none()) {
            self.message = Some("Not a stack".to_string());
            return;
        }
        let starts = look.list.starts();
        let here = look.selected;
        let to = if forward {
            starts.iter().filter(|&&s| s > here).take(n).last()
        } else {
            starts.iter().rev().filter(|&&s| s < here).take(n).last()
        };
        match to {
            Some(&to) => {
                look.selected = to;
                self.load_commit();
            }
            None => {
                self.message = Some(if forward { "Last layer" } else { "First layer" }.to_string())
            }
        }
    }

    /// `]f` / `[f` on a commit's page, which has all its files: the next or
    /// previous one's header.
    fn jump_file_header(&mut self, n: usize, forward: bool) {
        let is_file = |row: &Row| matches!(row, Row::File { .. });
        let rows = self.rows.iter().enumerate();
        let to = if forward {
            rows.skip(self.cursor + 1)
                .filter(|(_, r)| is_file(r))
                .take(n)
                .last()
        } else {
            rows.take(self.cursor)
                .rev()
                .filter(|(_, r)| is_file(r))
                .take(n)
                .last()
        };
        match to {
            Some((row, _)) => {
                self.cursor = row;
                self.scroll = row;
            }
            None => {
                let edge = if forward { "Last" } else { "First" };
                self.message = Some(format!("{edge} file in this commit (]l / [l for others)"));
            }
        }
    }

    /// What a key does while looking at commits, when it isn't the same as
    /// in the review: hands back the actions that are.
    pub(super) fn action_in_commits(&mut self, action: Action) -> Option<Action> {
        match action {
            Action::NextCommit(n) => self.move_commit(n, true),
            Action::PrevCommit(n) => self.move_commit(n, false),
            _ if !self.in_commits() => return Some(action),
            Action::Quit => {
                let quits = self.commits.as_ref().is_some_and(|look| look.quits);
                self.leave_commits();
                self.should_quit |= quits;
            }
            Action::ShowView(View::Files) => {
                if let Some(look) = &mut self.commits {
                    look.listed = false;
                }
                self.show_view(View::Files);
            }
            Action::ShowView(View::Stack) => {
                let stack = self.commits.as_ref().is_some_and(|l| l.review.is_stack());
                if stack {
                    self.leave_commits();
                    self.show_view(View::Stack);
                } else {
                    self.message = Some("Not a stack: gl lists the commits".to_string());
                }
            }
            Action::NextLayer(n) => self.move_commit_layer(n, true),
            Action::PrevLayer(n) => self.move_commit_layer(n, false),
            Action::NextFile(n) if self.view == View::Stack => self.jump_file_header(n, true),
            Action::PrevFile(n) if self.view == View::Stack => self.jump_file_header(n, false),
            Action::ToggleReviewed
            | Action::TogglePageReviewed
            | Action::NextUnreviewed(_)
            | Action::PrevUnreviewed(_)
            | Action::NextComment(_)
            | Action::PrevComment(_)
            | Action::StartComment
            | Action::CommentInEditor
            | Action::DeleteComment
            | Action::ListComments
            | Action::CopyForAgent
            | Action::ToggleVerdict
            | Action::OpenWalkthrough
            | Action::ToggleInterdiff
            | Action::ToggleChangeSetOrder
            | Action::ToggleByLayer
            | Action::ResetOriginals
            | Action::GoLater => self.message = Some(REVIEW_ONLY.to_string()),
            _ => return Some(action),
        }
        None
    }

    /// Whether a `:` command or a key elsewhere has to wait for the review,
    /// which it then says.
    pub(super) fn is_review_only(&mut self) -> bool {
        if self.in_commits() {
            self.message = Some(REVIEW_ONLY.to_string());
        }
        self.in_commits()
    }

    /// A grammar built while a commit is on screen: the review set aside
    /// picks it up too.
    pub(super) fn enable_language_in_review(&mut self, name: &str) {
        if let Some(look) = &mut self.commits {
            look.review.diff.forget_outlines(name);
            look.review.fold_new_plumbing();
        }
    }

    /// `commit 2/5`, for the title and the status line.
    pub fn commit_position(&self) -> Option<String> {
        let look = self.commits.as_ref()?;
        Some(format!("commit {}/{}", look.selected + 1, look.list.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;
    use crate::diff::commits::{Commit, CommitGroup};

    fn commit(id: &str) -> Commit {
        Commit {
            id: id.into(),
            short: id.into(),
            summary: "change".into(),
            age: "1h".into(),
            files: 2,
            added: 3,
            removed: 0,
        }
    }

    fn group(title: Option<&str>, ids: &[&str]) -> CommitGroup {
        CommitGroup {
            title: title.map(str::to_string),
            commits: ids.iter().map(|id| commit(id)).collect(),
        }
    }

    fn list(groups: Vec<CommitGroup>) -> CommitList {
        CommitList {
            groups,
            ..Default::default()
        }
    }

    fn open(app: &mut App, list: CommitList) {
        app.update(Action::ToggleCommits);
        let Some(Effect::ListCommits { job }) = app.effect.take() else {
            panic!("no list asked for");
        };
        app.finish_commits(job, Ok(list));
    }

    /// Answers the load of a commit, which has to be of `id`.
    fn answer(app: &mut App, id: &str) {
        let Some(Effect::LoadCommit { job, id: asked }) = app.effect.take() else {
            panic!("no commit asked for");
        };
        assert_eq!(asked, id);
        app.finish_commit(job, Ok(diff_of(id)));
    }

    fn diff_of(id: &str) -> Diff {
        Diff::sectioned(vec![(
            format!("{id} change"),
            "Ana, 2 days ago\n\nBody".into(),
            vec![file("a.rs", &[1]), file(&format!("{id}.rs"), &[2])],
        )])
    }

    fn looking() -> App {
        let mut app = sample_app();
        app.set_viewport(80, 20);
        app.update(Action::Down(3));
        open(&mut app, list(vec![group(None, &["one", "two", "three"])]));
        answer(&mut app, "one");
        app
    }

    #[test]
    fn picks_commits_in_the_sidebar_and_goes_back_to_the_same_place() {
        let mut app = looking();
        assert!(app.lists_commits());
        assert_eq!(app.focus, Focus::Sidebar);
        assert_eq!(app.title, "commit one change");
        assert_eq!(app.view, View::Stack);
        assert_eq!(app.page_position(), "commit 1/3");

        app.update(Action::Down(1));
        answer(&mut app, "two");
        assert_eq!(app.diff.files[1].path(), "two.rs");
        app.update(Action::Bottom);
        answer(&mut app, "three");
        app.update(Action::Down(1));
        assert_eq!(app.message.as_deref(), Some("Last commit"));
        assert!(app.effect.is_none());

        app.update(Action::Quit);
        assert!(!app.in_commits() && !app.confirm_quit);
        assert_eq!(app.focus, Focus::Diff);
        assert_eq!((app.view, position(&app)), (View::Files, (0, 3)));
        assert_eq!(app.diff.files[1].path(), "b.rs");
        // And `gl` in the list does the same.
        let mut app = looking();
        app.update(Action::ToggleCommits);
        assert!(!app.in_commits());
    }

    #[test]
    fn q_quits_when_rrrev_started_on_the_commits() {
        let mut app = sample_app();
        app.start_on_commits();
        let Some(Effect::ListCommits { job }) = app.effect.take() else {
            panic!("no list asked for");
        };
        app.finish_commits(job, Ok(list(vec![group(None, &["one"])])));
        answer(&mut app, "one");
        app.update(Action::Quit);
        assert!(app.should_quit);
    }

    #[test]
    fn only_the_last_commit_picked_is_shown() {
        let mut app = looking();
        app.update(Action::Down(1));
        let Some(Effect::LoadCommit { job: two, .. }) = app.effect.take() else {
            panic!("no commit asked for");
        };
        app.update(Action::Down(1));
        app.finish_commit(two, Ok(diff_of("two")));
        assert_eq!(app.title, "commit one change");
        answer(&mut app, "three");
        assert_eq!(app.title, "commit three change");

        // Back on the one shown, there's nothing to load, nor to wait for.
        app.update(Action::Up(1));
        let Some(Effect::LoadCommit { job, .. }) = app.effect.take() else {
            panic!("no commit asked for");
        };
        app.update(Action::Down(1));
        assert!(app.effect.is_none());
        app.finish_commit(job, Ok(diff_of("two")));
        assert_eq!(app.title, "commit three change");
    }

    #[test]
    fn nothing_done_on_a_commit_reaches_the_review() {
        let mut app = looking();
        app.update(Action::ToggleFocus);
        app.update(Action::NextHunk(1));
        for action in [
            Action::ToggleReviewed,
            Action::TogglePageReviewed,
            Action::StartComment,
            Action::ToggleVerdict,
            Action::OpenWalkthrough,
        ] {
            app.update(action);
            assert_eq!(app.message.as_deref(), Some(REVIEW_ONLY), "{action:?}");
        }
        for text in ["export", "verdict", "comments", "walkthrough"] {
            command(&mut app, text);
            assert_eq!(app.message.as_deref(), Some(REVIEW_ONLY), "{text}");
        }
        assert!(app.effect.is_none() && !app.show_verdict);
        let rows = app.rows.clone();
        app.mark_seen(&rows);
        app.update(Action::Quit);
        assert_eq!(app.progress().reviewed, 0);
        assert!(!app.review.take_dirty());
    }

    #[test]
    fn moves_around_a_commit_and_between_them_from_the_diff() {
        let mut app = looking();
        app.update(Action::ToggleFocus);
        app.update(Action::NextFile(1));
        assert_eq!(app.current_row(), Some(Row::File { file: 0 }));
        app.update(Action::NextFile(1));
        assert_eq!(app.current_row(), Some(Row::File { file: 1 }));
        app.update(Action::NextFile(1));
        assert!(app.message.as_deref().unwrap().starts_with("Last file"));
        app.update(Action::PrevFile(1));
        assert_eq!(app.current_row(), Some(Row::File { file: 0 }));

        // `gf` lists the commit's files, and stays on them across commits.
        app.update(Action::ShowView(View::Files));
        assert!(app.in_commits() && !app.lists_commits());
        app.update(Action::NextFile(1));
        assert_eq!(app.page, 1);
        app.update(Action::NextCommit(1));
        answer(&mut app, "two");
        assert_eq!(app.view, View::Files);
        assert_eq!(app.focus, Focus::Diff);
        app.update(Action::ToggleCommits);
        assert!(app.lists_commits());
        assert_eq!(app.view, View::Stack);
    }

    #[test]
    fn a_stack_starts_on_the_cursors_layer_and_jumps_by_layer() {
        let mut app = stacked_fix_app();
        // On what isn't committed yet, which has no commits: the layer below.
        app.update(Action::NextLayer(1));
        let groups = vec![
            group(Some("#0 base"), &["zero"]),
            group(Some("#1 layer"), &["one", "two"]),
        ];
        open(&mut app, list(groups));
        answer(&mut app, "one");
        app.update(Action::NextCommit(1));
        answer(&mut app, "two");
        app.update(Action::PrevLayer(1));
        answer(&mut app, "one");
        app.update(Action::PrevLayer(1));
        answer(&mut app, "zero");
        app.update(Action::PrevLayer(1));
        assert_eq!(app.message.as_deref(), Some("First layer"));

        app.update(Action::ShowView(View::Stack));
        assert!(!app.in_commits());
        assert_eq!((app.view, app.page), (View::Stack, 1));
    }

    #[test]
    fn no_commits_or_a_failure_stay_on_the_review() {
        let mut app = sample_app();
        open(&mut app, CommitList::default());
        assert!(!app.in_commits() && app.message.is_some());
        app.update(Action::ToggleCommits);
        let Some(Effect::ListCommits { job }) = app.effect.take() else {
            panic!("no list asked for");
        };
        app.finish_commits(job, Err(anyhow::anyhow!("nope")));
        assert!(app.message.as_deref().unwrap().starts_with("error:"));

        app.update(Action::NextCommit(1));
        assert_eq!(app.message.as_deref(), Some("gl lists the commits first"));
    }

    #[test]
    fn a_commit_with_no_files_is_harmless() {
        let mut app = app_with(Vec::new());
        open(&mut app, list(vec![group(None, &["one"])]));
        let Some(Effect::LoadCommit { job, .. }) = app.effect.take() else {
            panic!("no commit asked for");
        };
        let empty = Diff::sectioned(vec![("one".into(), String::new(), Vec::new())]);
        app.finish_commit(job, Ok(empty));
        for action in [
            Action::ToggleFocus,
            Action::Down(1),
            Action::NextFile(1),
            Action::PrevFile(1),
            Action::NextHunk(1),
            Action::ShowView(View::Files),
            Action::ToggleCommits,
            Action::Quit,
        ] {
            app.update(action);
        }
        assert!(!app.in_commits());
    }

    #[test]
    fn the_review_waits_for_edits_until_its_back() {
        let mut app = looking();
        assert!(!app.can_reload() && app.can_show_commits());
        app.update(Action::Quit);
        assert!(app.can_reload());
    }
}
