//! Listing the commits of a review, and loading what one of them changed.

use git2::{Commit as GitCommit, DiffOptions, Oid, Sort, Tree};

use anyhow::{Context, Result, bail};

use super::{DiffSpec, GitSource, point, read_files};
use crate::diff::commits::{Commit, CommitGroup, CommitList, LATEST, MOST, UNCOMMITTED_ID};
use crate::diff::{Diff, FileDiff, Point, Span, jj};
use crate::text::{ago, ago_short};

/// What a commit with no message is called, as jj does.
const NO_MESSAGE: &str = "(no description)";
/// What the entry for the changes in the working folder is called.
const UNCOMMITTED_TITLE: &str = "Uncommitted";

impl GitSource {
    /// The commits the review covers, newest first, grouped by layer in a
    /// stack. A review of what isn't committed yet has none, so it lists
    /// the ones the branch adds, or failing that its latest. What isn't
    /// committed goes on top when the list ends at what's checked out.
    pub fn commits(&self) -> Result<CommitList> {
        let mut list = self.committed()?;
        if self.ends_at_checkout()
            && let Some(commit) = self.uncommitted()?
        {
            let group = CommitGroup {
                title: None,
                commits: vec![commit],
            };
            list.groups.insert(0, group);
        }
        Ok(list)
    }

    fn committed(&self) -> Result<CommitList> {
        let one = |from: Option<Oid>, to: Oid| -> Result<CommitList> {
            let (group, cut) = self.commit_group(None, from, to)?;
            Ok(CommitList {
                groups: vec![group],
                latest: false,
                cut,
            })
        };
        let id = |rev: &str| -> Result<Oid> { Ok(self.commit(rev)?.id()) };
        let head = || id("HEAD").context("there are no commits yet");
        match &self.spec {
            DiffSpec::Tour => bail!("a tour has no commits to list"),
            DiffSpec::WorkTree | DiffSpec::Staged => {
                let head = head()?;
                if let Some(trunk) = self.trunk()
                    && trunk != head
                {
                    let own = one(Some(trunk), head)?;
                    if own.len() > 0 {
                        return Ok(own);
                    }
                }
                self.latest_commits(head)
            }
            DiffSpec::RevToWorkTree(rev) => one(Some(id(rev)?), head()?),
            DiffSpec::Range { from, to }
            | DiffSpec::MergeBase { from, to }
            | DiffSpec::PullRequest {
                base: from,
                head: to,
                ..
            } => one(Some(id(from)?), id(to)?),
            DiffSpec::Branch { base } => one(Some(id(base)?), head()?),
            DiffSpec::Last(n) => {
                let head = head()?;
                let mut before = Some(self.repo.find_commit(head)?);
                for _ in 0..*n {
                    before = before.and_then(|c| c.parent(0).ok());
                }
                one(before.map(|c| c.id()), head)
            }
            DiffSpec::Commit(rev) => {
                let commit = self.commit(rev)?;
                one(commit.parent_id(0).ok(), commit.id())
            }
            DiffSpec::Stack(stack) => {
                let mut list = CommitList::default();
                for layer in &stack.layers {
                    let (group, cut) = self.commit_group(
                        Some(layer.title()),
                        Some(id(&layer.base)?),
                        id(&layer.branch)?,
                    )?;
                    list.groups.push(group);
                    list.cut |= cut;
                }
                list.groups.reverse();
                Ok(list)
            }
            DiffSpec::Jj { revset, .. } => {
                let mut group = CommitGroup::default();
                for change in jj::changes(self.workdir(), revset)? {
                    let (diff, ..) = self.jj_change_diff(&change)?;
                    // Like the empty working copy jj keeps on top.
                    if diff.deltas().len() == 0 {
                        continue;
                    }
                    let summary = summary(&change.description);
                    let commit = self.repo.find_commit(Oid::from_str(&change.commit_id)?)?;
                    group.commits.push(counted(
                        &commit,
                        change.change_id.clone(),
                        change.short.clone(),
                        summary,
                        &diff,
                    )?);
                }
                group.commits.reverse();
                Ok(CommitList {
                    groups: vec![group],
                    ..Default::default()
                })
            }
        }
    }

    /// Whether the newest commit listed is the one checked out, so that the
    /// changes in the working folder come right after it. jj lists its
    /// working copy as a change already, and a pull request is someone
    /// else's work.
    fn ends_at_checkout(&self) -> bool {
        let id = |rev: &str| self.commit(rev).ok().map(|c| c.id());
        let is_head = |rev: &str| id(rev).is_some_and(|to| id("HEAD") == Some(to));
        match &self.spec {
            DiffSpec::WorkTree
            | DiffSpec::Staged
            | DiffSpec::RevToWorkTree(_)
            | DiffSpec::Last(_)
            | DiffSpec::Branch { .. } => true,
            DiffSpec::Range { to, .. } | DiffSpec::MergeBase { to, .. } => is_head(to),
            DiffSpec::Commit(rev) => is_head(rev),
            DiffSpec::Stack(stack) => self
                .current_branch()
                .is_some_and(|current| stack.layers.iter().any(|l| l.branch == current)),
            DiffSpec::Jj { .. } | DiffSpec::PullRequest { .. } | DiffSpec::Tour => false,
        }
    }

    /// The changes not committed yet, staged or not, as an entry of the
    /// list. `None` when there are none.
    fn uncommitted(&self) -> Result<Option<Commit>> {
        let mut diff = self.workdir_diff(self.head_tree().as_ref())?;
        diff.find_similar(None)?;
        if diff.deltas().len() == 0 {
            return Ok(None);
        }
        let stats = diff.stats()?;
        Ok(Some(Commit {
            id: UNCOMMITTED_ID.to_string(),
            summary: UNCOMMITTED_TITLE.to_string(),
            files: diff.deltas().len(),
            added: stats.insertions(),
            removed: stats.deletions(),
            ..Default::default()
        }))
    }

    fn load_uncommitted(&self) -> Result<Diff> {
        let old = self.head_tree();
        let mut diff = self.workdir_diff(old.as_ref())?;
        diff.find_similar(None)?;
        let (files, sources) = read_files(&self.repo, &diff)?;
        let span = Span {
            old: point(old.as_ref()),
            new: Point::Disk,
        };
        let about = format!("{} · as it is on disk", size(&files));
        Ok(
            Diff::sectioned(vec![(UNCOMMITTED_TITLE.to_string(), about, files)])
                .with_spans(vec![span])
                .with_sources(sources),
        )
    }

    /// What one commit of `commits` changed, by its id, as a page of its
    /// own headed by its message.
    pub fn load_commit(&self, id: &str) -> Result<Diff> {
        if id == UNCOMMITTED_ID {
            return self.load_uncommitted();
        }
        let (diff, span, title, commit, mut notes) = if let DiffSpec::Jj { revset, .. } = &self.spec
        {
            let changes = jj::changes(self.workdir(), revset)?;
            let change = changes
                .iter()
                .find(|c| c.change_id == id)
                .context("that change isn't in the stack any more")?;
            let (diff, old, new) = self.jj_change_diff(change)?;
            let mut notes = Vec::new();
            if change.working_copy {
                notes.push("The working copy, as it is on disk.");
            }
            if change.conflict {
                notes.push("Has conflicts: their markers show as added lines.");
            }
            let commit = self.repo.find_commit(Oid::from_str(&change.commit_id)?)?;
            let old = point(old.as_ref());
            (diff, Span { old, new }, change.title(), commit, notes)
        } else {
            let commit = self.repo.find_commit(Oid::from_str(id)?)?;
            let (diff, old, new) = self.commit_diff(&commit)?;
            let span = Span {
                old: point(old.as_ref()),
                new: point(Some(&new)),
            };
            let title = format!("{} {}", short(&commit), summary(&message(&commit)));
            (diff, span, title, commit, Vec::new())
        };
        if commit.parent_count() > 1 {
            notes.push("A merge, shown against its first parent.");
        }
        let (files, sources) = read_files(&self.repo, &diff)?;
        let about = format!("{} · {}", size(&files), about(&commit, &notes));
        Ok(Diff::sectioned(vec![(title, about, files)])
            .with_spans(vec![span])
            .with_sources(sources))
    }

    /// `main` or `master`, or the remote's when there's no local one.
    fn trunk(&self) -> Option<Oid> {
        [
            "refs/heads/main",
            "refs/heads/master",
            "refs/remotes/origin/main",
            "refs/remotes/origin/master",
        ]
        .into_iter()
        .find_map(|name| self.repo.find_reference(name).ok()?.peel_to_commit().ok())
        .map(|c| c.id())
    }

    /// The commits in `to`'s history that aren't in `from`'s, newest first,
    /// and whether there were too many to list them all.
    fn commit_group(
        &self,
        title: Option<String>,
        from: Option<Oid>,
        to: Oid,
    ) -> Result<(CommitGroup, bool)> {
        let mut walk = self.repo.revwalk()?;
        walk.set_sorting(Sort::TOPOLOGICAL)?;
        walk.push(to)?;
        if let Some(from) = from {
            walk.hide(from)?;
        }
        let mut ids = walk.take(MOST + 1).collect::<Result<Vec<_>, _>>()?;
        let cut = ids.len() > MOST;
        ids.truncate(MOST);
        let commits = self.read_commits(&ids)?;
        Ok((CommitGroup { title, commits }, cut))
    }

    /// The last commits up to `head`, newest first.
    fn latest_commits(&self, head: Oid) -> Result<CommitList> {
        let mut walk = self.repo.revwalk()?;
        walk.push(head)?;
        let ids = walk.take(LATEST).collect::<Result<Vec<_>, _>>()?;
        Ok(CommitList {
            groups: vec![CommitGroup {
                title: None,
                commits: self.read_commits(&ids)?,
            }],
            latest: true,
            cut: false,
        })
    }

    fn read_commits(&self, ids: &[Oid]) -> Result<Vec<Commit>> {
        ids.iter()
            .map(|&id| {
                let commit = self.repo.find_commit(id)?;
                let (diff, ..) = self.commit_diff(&commit)?;
                counted(
                    &commit,
                    id.to_string(),
                    short(&commit),
                    summary(&message(&commit)),
                    &diff,
                )
            })
            .collect()
    }

    /// What a commit changed against its first parent, and both trees.
    fn commit_diff(
        &self,
        commit: &GitCommit<'_>,
    ) -> Result<(git2::Diff<'_>, Option<Tree<'_>>, Tree<'_>)> {
        let tree = |id| self.repo.find_tree(id);
        let old = match commit.parent(0) {
            Ok(parent) => Some(tree(parent.tree_id())?),
            Err(_) => None,
        };
        let new = tree(commit.tree_id())?;
        let mut diff =
            self.repo
                .diff_tree_to_tree(old.as_ref(), Some(&new), Some(&mut DiffOptions::new()))?;
        diff.find_similar(None)?;
        Ok((diff, old, new))
    }

    /// What a jj change changed against its first parent, the parent's
    /// tree, and where the change ends: on disk for the working copy.
    pub(super) fn jj_change_diff(
        &self,
        change: &jj::Change,
    ) -> Result<(git2::Diff<'_>, Option<Tree<'_>>, Point)> {
        let old = self.jj_parent_tree(change)?;
        let (mut diff, new) = if change.working_copy {
            (self.workdir_diff(old.as_ref())?, Point::Disk)
        } else {
            let new = self.jj_tree(&change.commit_id)?;
            let diff = self.repo.diff_tree_to_tree(
                old.as_ref(),
                Some(&new),
                Some(&mut DiffOptions::new()),
            )?;
            (diff, point(Some(&new)))
        };
        diff.find_similar(None)?;
        Ok((diff, old, new))
    }
}

fn counted(
    commit: &GitCommit,
    id: String,
    short: String,
    summary: String,
    diff: &git2::Diff,
) -> Result<Commit> {
    let stats = diff.stats()?;
    Ok(Commit {
        id,
        short,
        summary,
        age: ago_short(seconds_since(commit)),
        files: diff.deltas().len(),
        added: stats.insertions(),
        removed: stats.deletions(),
    })
}

/// `2 files +10 -3`.
fn size(files: &[FileDiff]) -> String {
    let s = if files.len() == 1 { "" } else { "s" };
    let (added, removed) = files
        .iter()
        .map(FileDiff::stats)
        .fold((0, 0), |sum, f| (sum.0 + f.0, sum.1 + f.1));
    format!("{} file{s} +{added} -{removed}", files.len())
}

fn short(commit: &GitCommit) -> String {
    commit
        .as_object()
        .short_id()
        .ok()
        .and_then(|id| id.as_str().ok().map(str::to_string))
        .unwrap_or_else(|| commit.id().to_string())
}

fn message(commit: &GitCommit) -> String {
    String::from_utf8_lossy(commit.message_bytes()).into_owned()
}

fn summary(message: &str) -> String {
    match message.trim().lines().next() {
        Some(line) => line.trim().to_string(),
        None => NO_MESSAGE.to_string(),
    }
}

/// How long it is since the commit was written.
fn seconds_since(commit: &GitCommit) -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    now - commit.author().when().seconds()
}

/// What goes under a commit's title: who made it and when, anything worth
/// knowing about it, then the rest of its message.
fn about(commit: &GitCommit, notes: &[&str]) -> String {
    let author = commit.author();
    let name = String::from_utf8_lossy(author.name_bytes()).into_owned();
    let mut text = format!("{name}, {}", ago(seconds_since(commit)));
    for note in notes {
        text += &format!(". {}", note.trim_end_matches('.'));
    }
    let message = message(commit);
    if let Some((_, body)) = message.trim().split_once('\n')
        && !body.trim().is_empty()
    {
        text += &format!("\n\n{}", body.trim_matches('\n').trim_end());
    }
    text
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use git2::Repository;

    use super::super::tests::commit_all;
    use super::*;
    use crate::diff::stack::{Layer, Stack};

    fn commit(repo: &Repository, file: &str, text: &str, message: &str) {
        fs::write(repo.workdir().unwrap().join(file), text).unwrap();
        commit_all(repo, message);
    }

    fn branch(repo: &Repository, name: &str) {
        let head = repo.head().unwrap().peel_to_commit().unwrap();
        repo.branch(name, &head, true).unwrap();
        repo.set_head(&format!("refs/heads/{name}")).unwrap();
    }

    fn summaries(group: &CommitGroup) -> Vec<&str> {
        group.commits.iter().map(|c| c.summary.as_str()).collect()
    }

    fn list(dir: &Path, spec: DiffSpec) -> CommitList {
        GitSource::discover(dir, spec).unwrap().commits().unwrap()
    }

    /// `main` with one commit, then `one` with two more and `two` with one.
    fn stacked() -> (tempfile::TempDir, Repository) {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        commit(&repo, "a.txt", "1\n", "init");
        branch(&repo, "main");
        branch(&repo, "one");
        commit(&repo, "a.txt", "1\n2\n", "first\n\nWhy it's\nneeded.");
        commit(&repo, "b.txt", "b\nb\n", "second");
        branch(&repo, "two");
        commit(&repo, "a.txt", "2\n", "third");
        (dir, repo)
    }

    #[test]
    fn lists_what_the_branch_adds_with_its_counts() {
        let (dir, _repo) = stacked();
        for spec in [
            DiffSpec::WorkTree,
            DiffSpec::Branch {
                base: "main".into(),
            },
            DiffSpec::Last(3),
        ] {
            let list = list(dir.path(), spec);
            assert!(!list.latest && !list.cut);
            assert_eq!(list.groups.len(), 1);
            assert_eq!(list.groups[0].title, None);
            assert_eq!(summaries(&list.groups[0]), ["third", "second", "first"]);
            let third = list.get(0).unwrap();
            assert_eq!((third.files, third.added, third.removed), (1, 0, 1));
        }
        let one = list(dir.path(), DiffSpec::Commit("HEAD~1".into()));
        assert_eq!(summaries(&one.groups[0]), ["second"]);
    }

    #[test]
    fn groups_a_stacks_commits_by_layer() {
        let (dir, _repo) = stacked();
        let layer = |branch: &str, base: &str, pr| Layer {
            branch: branch.into(),
            base: base.into(),
            pr,
            needs_rebase: false,
        };
        let stack = Stack {
            trunk: "main".into(),
            layers: vec![layer("one", "main", Some(7)), layer("two", "one", None)],
        };
        let list = list(dir.path(), DiffSpec::Stack(stack));
        assert_eq!(list.groups[0].title.as_deref(), Some("two"));
        assert_eq!(summaries(&list.groups[0]), ["third"]);
        assert_eq!(list.groups[1].title.as_deref(), Some("#7 one"));
        assert_eq!(summaries(&list.groups[1]), ["second", "first"]);
        assert_eq!(list.starts(), [0, 1]);
    }

    #[test]
    fn on_main_lists_its_latest_commits_newest_first() {
        let (dir, repo) = stacked();
        repo.set_head("refs/heads/main").unwrap();
        let latest = list(dir.path(), DiffSpec::WorkTree);
        assert!(latest.latest);
        // Only `HEAD` moved, so the files differ from it.
        let all: Vec<_> = latest.commits().map(|c| c.summary.as_str()).collect();
        assert_eq!(all, ["Uncommitted", "init"]);
    }

    #[test]
    fn whats_not_committed_goes_on_top() {
        let (dir, _repo) = stacked();
        fs::write(dir.path().join("new.txt"), "n\n").unwrap();
        let source = GitSource::discover(dir.path(), DiffSpec::WorkTree).unwrap();
        let listed = source.commits().unwrap();
        let top = listed.get(0).unwrap();
        assert!(top.is_uncommitted());
        assert_eq!((top.files, top.added, top.removed), (1, 1, 0));
        assert_eq!(listed.get(1).unwrap().summary, "third");
        let diff = source.load_commit(&top.id).unwrap();
        assert_eq!(diff.sections[0].title, "Uncommitted");
        assert_eq!(diff.files[0].path(), "new.txt");
        // Not on a list that ends before what's checked out.
        let older = list(dir.path(), DiffSpec::Commit("HEAD~1".into()));
        assert_eq!(summaries(&older.groups[0]), ["second"]);
        assert_eq!(older.len(), 1);
    }

    #[test]
    fn no_commits_yet_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        Repository::init(dir.path()).unwrap();
        let source = GitSource::discover(dir.path(), DiffSpec::WorkTree).unwrap();
        assert!(source.commits().is_err());
    }

    #[test]
    fn loads_one_commit_under_its_message() {
        let (dir, _repo) = stacked();
        let source = GitSource::discover(dir.path(), DiffSpec::WorkTree).unwrap();
        let list = source.commits().unwrap();
        // Not what's on disk.
        fs::write(dir.path().join("a.txt"), "edited\n").unwrap();
        let first = list.get(2).unwrap();
        let diff = source.load_commit(&first.id).unwrap();
        assert_eq!(diff.files.len(), 1);
        assert_eq!(diff.files[0].stats(), (1, 0));
        assert_eq!(diff.sections[0].title, first.title());
        assert_eq!(
            diff.sections[0].rationale,
            "1 file +1 -0 · test, just now\n\nWhy it's\nneeded."
        );
        assert!(diff.sections[0].span.is_some());

        // The very first commit has nothing before it.
        let root = source.commit("main").unwrap().id().to_string();
        let diff = source.load_commit(&root).unwrap();
        assert_eq!(diff.files[0].stats(), (1, 0));
    }
}
