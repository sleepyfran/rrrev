mod commits;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use git2::{Commit, Delta, DiffOptions, Patch, Repository, Tree};

use super::jj;
use super::stack::Stack;
use super::{
    Diff, DiffLine, DiffSource, FileDiff, FileStatus, Hunk, LineKind, Point, Revision, Sources,
    Span, UNCOMMITTED,
};

/// Which two snapshots of the repository to compare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffSpec {
    /// HEAD vs the working tree, staged and unstaged changes plus untracked files.
    WorkTree,
    /// HEAD vs the index.
    Staged,
    /// A revision vs the working tree.
    RevToWorkTree(String),
    /// `from..to`: tree to tree.
    Range { from: String, to: String },
    /// `from...to`: merge base of both vs `to`.
    MergeBase { from: String, to: String },
    /// The last `n` commits on the checked-out branch.
    Last(u32),
    /// What one commit changed, against the commit before it.
    Commit(String),
    /// Everything the checked-out branch adds since it split off `base`,
    /// uncommitted changes included.
    Branch { base: String },
    /// Each layer of a stack against the one below, in order.
    Stack(Stack),
    /// Each jj change `revset` names against its parent, bottom first.
    /// `root` is the bottom change's id, which names the saved state: it
    /// stays put as the stack gets rewritten.
    Jj { revset: String, root: String },
    /// A GitHub pull request, checked out in a worktree: as GitHub shows
    /// it, the merge base of its `base` commit and `head` vs `head`.
    PullRequest {
        number: u64,
        /// `PR #12 Title (feature → main)`.
        label: String,
        base: String,
        head: String,
    },
    /// No change at all: the code as it is on disk, for a tour of the
    /// project. Both ends are the working tree, so the diff is empty.
    Tour,
}

impl DiffSpec {
    pub fn from_args(spec: Option<&str>, staged: bool) -> Self {
        let Some(spec) = spec else {
            return if staged {
                DiffSpec::Staged
            } else {
                DiffSpec::WorkTree
            };
        };
        let or_head = |s: &str| {
            if s.is_empty() {
                "HEAD".to_string()
            } else {
                s.to_string()
            }
        };
        if let Some((from, to)) = spec.split_once("...") {
            DiffSpec::MergeBase {
                from: or_head(from),
                to: or_head(to),
            }
        } else if let Some((from, to)) = spec.split_once("..") {
            DiffSpec::Range {
                from: or_head(from),
                to: or_head(to),
            }
        } else {
            DiffSpec::RevToWorkTree(spec.to_string())
        }
    }
}

pub struct GitSource {
    repo: Repository,
    spec: DiffSpec,
    /// For jj: what the reviewer has reviewed and how they're looking,
    /// shared with the handles `reopen` makes, so the watcher's loads
    /// follow along.
    jj_review: Arc<Mutex<JjReview>>,
    /// For jj: the tree `materialize` made for each conflicted commit, as
    /// one comes up again and again while loading change sets.
    materialized: Mutex<HashMap<String, git2::Oid>>,
}

/// What a jj source needs from the review to load: each layer's original
/// version, and whether to show the change sets since rather than the stack.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JjReview {
    pub originals: BTreeMap<String, String>,
    pub interdiff: bool,
    /// Lists the change sets layer by layer, as in the stack, rather than
    /// the latest first.
    pub stack_order: bool,
    /// Goes up with every change, and stamps the diffs loaded with it.
    pub generation: u64,
}

impl GitSource {
    pub fn discover(path: impl AsRef<Path>, spec: DiffSpec) -> Result<Self> {
        let repo = Repository::discover(path).context("not inside a git repository")?;
        Self::open(repo, spec)
    }

    /// What the checked-out branch adds since it split off `base`, or off
    /// `main` / `master` when no base is given.
    pub fn branch(path: impl AsRef<Path>, base: Option<String>) -> Result<Self> {
        let repo = Repository::discover(path).context("not inside a git repository")?;
        let base = match base {
            Some(base) => base,
            None => ["main", "master"]
                .into_iter()
                .find(|b| repo.find_branch(b, git2::BranchType::Local).is_ok())
                .context("no `main` or `master` branch, name the one to compare with: `rrrev branch <base>`")?
                .to_string(),
        };
        let source = Self::open(repo, DiffSpec::Branch { base })?;
        if let DiffSpec::Branch { base } = &source.spec
            && source.current_branch().as_deref() == Some(base.as_str())
        {
            bail!("you are on `{base}` itself, switch to the branch you want to review");
        }
        Ok(source)
    }

    /// The stack the checked-out branch belongs to (`gh stack`), layer by layer.
    pub fn stack(path: impl AsRef<Path>) -> Result<Self> {
        let repo = Repository::discover(path).context("not inside a git repository")?;
        let workdir = repo.workdir().unwrap_or(repo.path()).to_path_buf();
        let branch = repo
            .head()
            .ok()
            .filter(|h| h.is_branch())
            .and_then(|h| h.shorthand().ok().map(str::to_string));
        let contains = |base: &str, branch: &str| {
            let tip = |name: &str| {
                let branch = repo.find_branch(name, git2::BranchType::Local).ok()?;
                branch.get().peel_to_commit().ok().map(|c| c.id())
            };
            let (base, branch) = (tip(base)?, tip(branch)?);
            Some(base == branch || repo.graph_descendant_of(branch, base).ok()?)
        };
        let stack = branch
            .and_then(|b| Stack::from_metadata(repo.commondir(), &b, contains))
            .or_else(|| Stack::detect(repo.commondir(), &workdir))
            .context("the current branch is not part of a stack (see `gh stack view`)")?;
        Self::open(repo, DiffSpec::Stack(stack))
    }

    /// The jj stack around the working copy (or the changes `revset`
    /// names), one change per layer against its parent. jj's commits are
    /// read from git, so the workspace has to be colocated with it.
    pub fn jj(path: impl AsRef<Path>, revset: Option<String>) -> Result<Self> {
        let root = jj::workspace_root(path.as_ref()).context("not inside a jj workspace")?;
        let same = |a: &Path| fs_canonical(a) == fs_canonical(&root);
        let repo = Repository::discover(&root)
            .ok()
            .filter(|r| r.workdir().is_some_and(same))
            .with_context(|| {
                format!(
                    "`{}` isn't colocated with git, where rrrev reads jj's commits from: \
                     run `jj git colocation enable` there",
                    root.display()
                )
            })?;
        let revset = revset.unwrap_or_else(|| jj::DEFAULT_REVSET.to_string());
        let changes = jj::changes(&root, &revset)?;
        let first = changes
            .first()
            .with_context(|| format!("no changes to review in `{revset}`"))?;
        let root = first.change_id.chars().take(12).collect();
        Self::open(repo, DiffSpec::Jj { revset, root })
    }

    /// A source on `repo`. For jj, the trees made up for conflicted commits
    /// are written to memory rather than to the repository.
    fn open(repo: Repository, spec: DiffSpec) -> Result<Self> {
        if matches!(spec, DiffSpec::Jj { .. }) {
            repo.odb()?.add_new_mempack_backend(1000)?;
        }
        Ok(Self {
            repo,
            spec,
            jj_review: Default::default(),
            materialized: Default::default(),
        })
    }

    /// The same source on a repository handle of its own, for another
    /// thread to load from.
    pub fn reopen(&self) -> Result<Self> {
        let repo = Repository::discover(self.workdir()).context("not inside a git repository")?;
        let mut source = Self::open(repo, self.spec.clone())?;
        source.jj_review = Arc::clone(&self.jj_review);
        Ok(source)
    }

    /// Whether this is a jj stack, whose layers can be compared with the
    /// versions last reviewed.
    pub fn is_jj(&self) -> bool {
        matches!(self.spec, DiffSpec::Jj { .. })
    }

    /// What the next loads go by, for a jj source.
    pub fn set_jj_review(&self, review: JjReview) {
        *self.jj_review.lock().unwrap_or_else(|e| e.into_inner()) = review;
    }

    /// Where jj records its operations, for a jj source: any change there
    /// can rewrite the stack, even with no file or git ref touched.
    pub fn jj_dirs(&self) -> Vec<PathBuf> {
        match self.spec {
            DiffSpec::Jj { .. } => vec![self.workdir().join(".jj/repo/op_heads")],
            _ => Vec::new(),
        }
    }

    /// The folders git keeps its own files in: this checkout's (where
    /// `HEAD` and the index are) and, in a linked worktree, the shared one
    /// (where the branches are). The same folder once when they're one.
    pub fn git_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = vec![self.repo.path().to_path_buf()];
        let common = self.repo.commondir();
        if common != self.repo.path() {
            dirs.push(common.to_path_buf());
        }
        dirs
    }

    /// Whether git ignores `path`, relative to the working folder, as it
    /// does a build's output. A path it can't tell about isn't.
    pub fn is_ignored(&self, path: &Path) -> bool {
        self.repo.is_path_ignored(path).unwrap_or(false)
    }

    /// The working folder, which diff paths are relative to.
    pub fn workdir(&self) -> &Path {
        self.repo.workdir().unwrap_or(self.repo.path())
    }

    fn tree(&self, rev: &str) -> Result<Tree<'_>> {
        self.repo
            .revparse_single(rev)
            .and_then(|obj| obj.peel_to_tree())
            .with_context(|| format!("cannot resolve `{rev}` to a tree"))
    }

    /// HEAD's tree, or `None` in a repository with no commits yet.
    fn head_tree(&self) -> Option<Tree<'_>> {
        self.repo.head().ok()?.peel_to_tree().ok()
    }

    /// `from...to`: the merge base of both vs `to`.
    fn merge_base_diff(
        &self,
        from: &str,
        to: &str,
        opts: &mut DiffOptions,
    ) -> Result<git2::Diff<'_>> {
        let mut diff = self.repo.diff_tree_to_tree(
            Some(&self.merge_base(from, to)?),
            Some(&self.tree(to)?),
            Some(opts),
        )?;
        diff.find_similar(None)?;
        Ok(diff)
    }

    /// The tree of the commit `from` and `to` last had in common.
    fn merge_base(&self, from: &str, to: &str) -> Result<Tree<'_>> {
        let base = self
            .repo
            .merge_base(self.commit(from)?.id(), self.commit(to)?.id())
            .with_context(|| format!("no merge base between `{from}` and `{to}`"))?;
        Ok(self.repo.find_commit(base)?.tree()?)
    }

    fn commit(&self, rev: &str) -> Result<Commit<'_>> {
        self.repo
            .revparse_single(rev)
            .and_then(|obj| obj.peel_to_commit())
            .with_context(|| format!("cannot find the commit `{rev}`"))
    }

    /// The tree `n` commits before `commit`, following first parents, or
    /// `None` when history is shorter than that.
    fn tree_before<'r>(commit: &Commit<'r>, n: u32) -> Result<Option<Tree<'r>>> {
        let mut commit = commit.clone();
        for _ in 0..n {
            match commit.parent(0) {
                Ok(parent) => commit = parent,
                Err(_) => return Ok(None),
            }
        }
        Ok(Some(commit.tree()?))
    }

    /// `abc1234 Subject line`, or the revision as given if it can't be read.
    fn commit_label(&self, rev: &str) -> String {
        let Ok(commit) = self.commit(rev) else {
            return rev.to_string();
        };
        let id = commit
            .as_object()
            .short_id()
            .ok()
            .and_then(|id| id.as_str().ok().map(str::to_string));
        let id = id.unwrap_or_else(|| commit.id().to_string());
        match commit.summary() {
            Ok(Some(summary)) => format!("{id} {summary}"),
            _ => id,
        }
    }

    /// The branch checked out, if HEAD is on one.
    fn current_branch(&self) -> Option<String> {
        let head = self.repo.head().ok()?;
        head.is_branch()
            .then(|| head.shorthand().ok().map(str::to_string))
            .flatten()
    }

    /// Whether the working tree or index differ from HEAD, untracked files included.
    fn has_uncommitted_changes(&self) -> Result<bool> {
        if let Some(dirty) = self.dirty_paths() {
            return Ok(!dirty.is_empty());
        }
        let mut opts = git2::StatusOptions::new();
        opts.include_untracked(true).include_ignored(false);
        Ok(!self.repo.statuses(Some(&mut opts))?.is_empty())
    }

    /// Runs git in the working folder, for what it does faster than libgit2
    /// in a big repository: it has the file system monitor and the
    /// untracked cache. Its output, or `None` when it can't run or fails.
    fn git(&self, args: &[&str]) -> Option<Vec<u8>> {
        let output = std::process::Command::new("git")
            // Not even refreshing the index, which would wake the watcher.
            .arg("--no-optional-locks")
            .args(args)
            .current_dir(self.workdir())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())?;
        Some(output.stdout)
    }

    /// The paths `git status` lists: staged, changed in the working tree,
    /// or untracked, a folder with nothing tracked in it as the folder.
    fn dirty_paths(&self) -> Option<Vec<String>> {
        let out = self.git(&["status", "--porcelain=v1", "-z", "--no-renames"])?;
        Some(
            out.split(|&b| b == 0)
                .filter_map(|entry| entry.get(3..))
                .filter(|path| !path.is_empty())
                .map(|path| String::from_utf8_lossy(path).into_owned())
                .collect(),
        )
    }

    /// Every path whose working tree text can differ from `old`'s: the ones
    /// `old` and the index disagree on, and the ones `git status` lists.
    /// `None` when git can't say.
    fn changed_paths(&self, old: Option<&Tree<'_>>) -> Option<Vec<String>> {
        // The empty tree, for a repository with no commits yet.
        let old = old.map_or_else(|| EMPTY_TREE.to_string(), |t| t.id().to_string());
        let staged = self.git(&[
            "diff-index",
            "--cached",
            "--name-only",
            "-z",
            "--no-renames",
            &old,
        ])?;
        let mut paths: Vec<String> = staged
            .split(|&b| b == 0)
            .filter(|path| !path.is_empty())
            .map(|path| String::from_utf8_lossy(path).into_owned())
            .collect();
        paths.extend(self.dirty_paths()?);
        paths.sort();
        paths.dedup();
        Some(paths)
    }

    /// `old` against the working tree, through the index, untracked files
    /// included. Only the paths `changed_paths` names are looked at on
    /// disk, rather than every file in the working tree.
    fn workdir_diff(&self, old: Option<&Tree<'_>>) -> Result<git2::Diff<'_>> {
        self.workdir_diff_among(old, self.changed_paths(old))
    }

    /// `workdir_diff` within `paths` (files, or folders and everything in
    /// them), or looking at every file on disk for `None`.
    fn workdir_diff_among(
        &self,
        old: Option<&Tree<'_>>,
        paths: Option<Vec<String>>,
    ) -> Result<git2::Diff<'_>> {
        let mut opts = worktree_options();
        if let Some(paths) = paths {
            if paths.is_empty() {
                // No pathspec means every path; nothing changed, so it's
                // the empty diff.
                return Ok(self.repo.diff_tree_to_tree(old, old, None)?);
            }
            opts.disable_pathspec_match(true);
            for path in paths {
                opts.pathspec(path);
            }
        }
        Ok(self
            .repo
            .diff_tree_to_workdir_with_index(old, Some(&mut opts))?)
    }

    fn git_diff(&self) -> Result<git2::Diff<'_>> {
        let mut opts = worktree_options();

        let repo = &self.repo;
        let mut diff = match &self.spec {
            DiffSpec::WorkTree => self.workdir_diff(self.head_tree().as_ref())?,
            DiffSpec::Staged => {
                repo.diff_tree_to_index(self.head_tree().as_ref(), None, Some(&mut opts))?
            }
            DiffSpec::RevToWorkTree(rev) => self.workdir_diff(Some(&self.tree(rev)?))?,
            DiffSpec::Range { from, to } => repo.diff_tree_to_tree(
                Some(&self.tree(from)?),
                Some(&self.tree(to)?),
                Some(&mut opts),
            )?,
            DiffSpec::MergeBase { from, to }
            | DiffSpec::PullRequest {
                base: from,
                head: to,
                ..
            } => return self.merge_base_diff(from, to, &mut opts),
            DiffSpec::Last(n) => {
                let head = self.commit("HEAD").context("there are no commits yet")?;
                let old = Self::tree_before(&head, *n)?;
                repo.diff_tree_to_tree(old.as_ref(), Some(&head.tree()?), Some(&mut opts))?
            }
            DiffSpec::Commit(rev) => {
                let commit = self.commit(rev)?;
                let old = Self::tree_before(&commit, 1)?;
                repo.diff_tree_to_tree(old.as_ref(), Some(&commit.tree()?), Some(&mut opts))?
            }
            DiffSpec::Branch { base } => {
                self.workdir_diff(Some(&self.merge_base(base, "HEAD")?))?
            }
            DiffSpec::Stack(_) | DiffSpec::Jj { .. } => {
                unreachable!("stacks are loaded layer by layer")
            }
            DiffSpec::Tour => unreachable!("a tour has no diff"),
        };
        diff.find_similar(None)?;
        Ok(diff)
    }

    /// File name for this spec's saved state. Revisions stay symbolic so the
    /// state follows a branch as it gets new commits.
    fn state_key(&self) -> String {
        let key = match &self.spec {
            DiffSpec::WorkTree => "worktree".to_string(),
            DiffSpec::Staged => "staged".to_string(),
            DiffSpec::RevToWorkTree(rev) => format!("rev-{rev}"),
            DiffSpec::Range { from, to } => format!("range-{from}..{to}"),
            DiffSpec::MergeBase { from, to } => format!("mergebase-{from}...{to}"),
            DiffSpec::Last(n) => format!("last-{n}"),
            DiffSpec::Commit(rev) => format!("commit-{rev}"),
            DiffSpec::Branch { base } => {
                format!(
                    "branch-{}-{base}",
                    self.current_branch()
                        .unwrap_or_else(|| "detached".to_string())
                )
            }
            DiffSpec::Stack(stack) => format!("stack-{}-{}", stack.trunk, stack.top()),
            DiffSpec::Jj { root, .. } => format!("jj-{root}"),
            DiffSpec::PullRequest { number, .. } => format!("pr-{number}"),
            DiffSpec::Tour => "tour".to_string(),
        };
        key.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "-_.".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    }
}

impl DiffSource for GitSource {
    fn describe(&self) -> String {
        match &self.spec {
            DiffSpec::WorkTree => "uncommitted changes".to_string(),
            DiffSpec::Tour => format!(
                "a tour of {}",
                self.workdir()
                    .file_name()
                    .map_or("this project".into(), |n| n.to_string_lossy())
            ),
            DiffSpec::Staged => "staged changes".to_string(),
            DiffSpec::RevToWorkTree(rev) => format!(
                "since {}, uncommitted changes included",
                self.commit_label(rev)
            ),
            DiffSpec::Range { from, to } => format!("{from} → {to}"),
            DiffSpec::MergeBase { from, to } => format!("{from}...{to}"),
            DiffSpec::PullRequest { label, .. } => label.clone(),
            DiffSpec::Last(1) => format!("last commit: {}", self.commit_label("HEAD")),
            DiffSpec::Last(n) => format!("last {n} commits"),
            DiffSpec::Commit(rev) => format!("commit {}", self.commit_label(rev)),
            DiffSpec::Branch { base } => {
                let branch = self
                    .current_branch()
                    .unwrap_or_else(|| "this checkout".to_string());
                let uncommitted = self.has_uncommitted_changes().unwrap_or(false);
                format!(
                    "{branch} since it left {base}{}",
                    if uncommitted {
                        ", uncommitted changes included"
                    } else {
                        ""
                    }
                )
            }
            DiffSpec::Stack(stack) => {
                let layers = stack.layers.iter().map(|l| l.branch.as_str());
                format!(
                    "stack {}",
                    std::iter::once(stack.trunk.as_str())
                        .chain(layers)
                        .collect::<Vec<_>>()
                        .join(" ← ")
                )
            }
            DiffSpec::Jj { revset, .. } => match jj::changes(self.workdir(), revset) {
                Ok(changes) if !changes.is_empty() => {
                    // Not the empty working copy jj keeps on top.
                    let layers = changes
                        .iter()
                        .filter(|c| !(c.working_copy && c.description.is_empty()))
                        .map(|c| c.short.as_str());
                    let (interdiff, stack_order) = self
                        .jj_review
                        .lock()
                        .map_or((false, false), |r| (r.interdiff, r.stack_order));
                    format!(
                        "jj stack {}{}",
                        std::iter::once(changes[0].base.as_str())
                            .chain(layers)
                            .collect::<Vec<_>>()
                            .join(" ← "),
                        if interdiff && stack_order {
                            " · change sets since the original, by layer"
                        } else if interdiff {
                            " · change sets since the original, latest first"
                        } else {
                            ""
                        }
                    )
                }
                _ => format!("jj {revset}"),
            },
        }
    }

    fn load(&self) -> Result<Diff> {
        if let DiffSpec::Jj { revset, .. } = &self.spec {
            return self.load_jj(revset);
        }
        if self.spec == DiffSpec::Tour {
            return Ok(Diff::default());
        }
        let DiffSpec::Stack(stack) = &self.spec else {
            let (files, sources) = read_files(&self.repo, &self.git_diff()?)?;
            return Ok(Diff::new(files).with_sources(sources));
        };
        let count = stack.layers.len();
        let current = self.current_branch();
        let mut parts = Vec::with_capacity(count);
        let mut all_sources = Vec::new();
        let mut spans = Vec::with_capacity(count);
        for (i, layer) in stack.layers.iter().enumerate() {
            let mut rationale = format!(
                "Layer {} of {count}: {} → {}.",
                i + 1,
                layer.base,
                layer.branch
            );
            if layer.needs_rebase {
                rationale += " Needs a rebase onto the layer below.";
            }
            let base = self.merge_base(&layer.base, &layer.branch)?;
            let tip = self.tree(&layer.branch)?;
            spans.push(Span {
                old: point(Some(&base)),
                new: point(Some(&tip)),
            });
            let diff = self.merge_base_diff(&layer.base, &layer.branch, &mut DiffOptions::new())?;
            let (files, sources) = read_files(&self.repo, &diff)?;
            all_sources.extend(sources);
            parts.push((layer.title(), rationale, files));
            // What isn't committed yet goes on top of the checked-out layer
            // as a group of its own, so a fix made after a review comment
            // can be read apart from what the layer already had.
            if current.as_deref() == Some(layer.branch.as_str())
                && self.has_uncommitted_changes()?
            {
                spans.push(Span {
                    old: point(Some(&tip)),
                    new: Point::Disk,
                });
                let mut diff = self.workdir_diff(Some(&tip))?;
                diff.find_similar(None)?;
                let (files, sources) = read_files(&self.repo, &diff)?;
                all_sources.extend(sources);
                parts.push((
                    UNCOMMITTED.to_string(),
                    format!("What isn't committed yet, on top of {}.", layer.branch),
                    files,
                ));
            }
        }
        Ok(Diff::sectioned(parts)
            .with_spans(spans)
            .with_sources(all_sources))
    }

    fn state_file(&self) -> PathBuf {
        // `.git` itself, or `.git/worktrees/<name>` in a linked worktree;
        // a pull request's worktree comes and goes, so its review is kept
        // with the repository's.
        let dir = match self.spec {
            DiffSpec::PullRequest { .. } => self.repo.commondir(),
            _ => self.repo.path(),
        };
        dir.join("rrrev").join(format!("{}.json", self.state_key()))
    }
}

/// A tree as one end of a review.
fn point(tree: Option<&Tree<'_>>) -> Point {
    Point::Tree(tree.map(|t| t.id().to_string()))
}

impl GitSource {
    /// The review's two ends: what it starts from and where it ends up,
    /// across every layer of a stack.
    fn ends(&self) -> Result<(Point, Point)> {
        let tree = |t: Option<Tree<'_>>| point(t.as_ref());
        let at = |rev: &str| -> Result<Point> { Ok(tree(Some(self.tree(rev)?))) };
        Ok(match &self.spec {
            DiffSpec::WorkTree | DiffSpec::Staged => (tree(self.head_tree()), Point::Disk),
            DiffSpec::Tour => (Point::Disk, Point::Disk),
            DiffSpec::RevToWorkTree(rev) => (at(rev)?, Point::Disk),
            DiffSpec::Range { from, to } => (at(from)?, at(to)?),
            DiffSpec::MergeBase { from, to }
            | DiffSpec::PullRequest {
                base: from,
                head: to,
                ..
            } => (tree(Some(self.merge_base(from, to)?)), at(to)?),
            DiffSpec::Last(n) => {
                let head = self.commit("HEAD").context("there are no commits yet")?;
                (
                    tree(Self::tree_before(&head, *n)?),
                    tree(Some(head.tree()?)),
                )
            }
            DiffSpec::Commit(rev) => {
                let commit = self.commit(rev)?;
                (
                    tree(Self::tree_before(&commit, 1)?),
                    tree(Some(commit.tree()?)),
                )
            }
            DiffSpec::Branch { base } => (tree(Some(self.merge_base(base, "HEAD")?)), Point::Disk),
            DiffSpec::Stack(stack) => {
                let first = &stack.layers[0];
                let base = tree(Some(self.merge_base(&first.base, &first.branch)?));
                let head = if self.current_branch().as_deref() == Some(stack.top())
                    && self.has_uncommitted_changes()?
                {
                    Point::Disk
                } else {
                    at(stack.top())?
                };
                (base, head)
            }
            DiffSpec::Jj { revset, .. } => {
                let changes = jj::changes(self.workdir(), revset)?;
                let (Some(first), Some(last)) = (changes.first(), changes.last()) else {
                    bail!("no jj changes in `{revset}`");
                };
                let base = tree(self.jj_parent_tree(first)?);
                let head = if last.working_copy {
                    Point::Disk
                } else {
                    tree(Some(self.jj_tree(&last.commit_id)?))
                };
                (base, head)
            }
        })
    }

    /// Both ends of `span`, or of the whole review without one, for the
    /// architecture view: every path, and the text of the files `keep`
    /// wants.
    pub fn arch_snapshots(
        &self,
        span: Option<&Span>,
        keep: &dyn Fn(&str) -> bool,
    ) -> Result<(crate::arch::Snapshot, crate::arch::Snapshot)> {
        let (base, head) = match span {
            Some(span) => (span.old.clone(), span.new.clone()),
            None => self.ends()?,
        };
        Ok((self.snapshot(&base, keep)?, self.snapshot(&head, keep)?))
    }

    /// The text of `path` at one end of `span`, or of the whole review
    /// without one: the old end when `old`, else the new. `None` when it
    /// isn't there, isn't text, or the path leaves the repository.
    pub fn read_file(&self, span: Option<&Span>, path: &str, old: bool) -> Option<String> {
        let relative = Path::new(path);
        if relative.is_absolute()
            || relative
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            return None;
        }
        let (base, head) = match span {
            Some(span) => (span.old.clone(), span.new.clone()),
            None => self.ends().ok()?,
        };
        let bytes = match if old { base } else { head } {
            Point::Tree(None) => return None,
            Point::Tree(Some(id)) => {
                let tree = self.repo.find_tree(git2::Oid::from_str(&id).ok()?).ok()?;
                let entry = tree.get_path(relative).ok()?;
                let blob = self.repo.find_blob(entry.id()).ok()?;
                blob.content().to_vec()
            }
            Point::Disk => std::fs::read(self.workdir().join(relative)).ok()?,
        };
        (!bytes.contains(&0)).then(|| String::from_utf8_lossy(&bytes).into_owned())
    }

    fn snapshot(&self, end: &Point, keep: &dyn Fn(&str) -> bool) -> Result<crate::arch::Snapshot> {
        let mut snapshot = crate::arch::Snapshot::default();
        match end {
            Point::Tree(None) => {}
            Point::Tree(Some(id)) => {
                let tree = self.repo.find_tree(git2::Oid::from_str(id)?)?;
                let mut blobs = Vec::new();
                tree.walk(git2::TreeWalkMode::PreOrder, |dir, entry| {
                    if entry.kind() == Some(git2::ObjectType::Blob)
                        && let Ok(name) = entry.name()
                    {
                        blobs.push((format!("{dir}{name}"), entry.id()));
                    }
                    git2::TreeWalkResult::Ok
                })?;
                for (path, id) in blobs {
                    if keep(&path)
                        && let Ok(blob) = self.repo.find_blob(id)
                        && !blob.is_binary()
                    {
                        let text = String::from_utf8_lossy(blob.content()).into_owned();
                        snapshot.files.insert(path.clone(), text);
                    }
                    snapshot.all.insert(path);
                }
            }
            Point::Disk => {
                let listed = self
                    .git(&[
                        "ls-files",
                        "-z",
                        "--cached",
                        "--others",
                        "--exclude-standard",
                    ])
                    .context("cannot list the working tree's files with git")?;
                for path in listed.split(|&b| b == 0).filter(|p| !p.is_empty()) {
                    let path = String::from_utf8_lossy(path).into_owned();
                    let full = self.workdir().join(&path);
                    // Deleted but still in the index.
                    if !full.is_file() {
                        continue;
                    }
                    if keep(&path)
                        && let Ok(bytes) = std::fs::read(&full)
                        && !bytes.contains(&0)
                    {
                        snapshot
                            .files
                            .insert(path.clone(), String::from_utf8_lossy(&bytes).into_owned());
                    }
                    snapshot.all.insert(path);
                }
            }
        }
        Ok(snapshot)
    }

    /// Each change `revset` names against its first parent, or, when the
    /// review asks, the change sets made to each since its original
    /// version. The working copy's change is read from disk, as jj hasn't
    /// necessarily seen the latest edits; the others are commits.
    fn load_jj(&self, revset: &str) -> Result<Diff> {
        let review = self
            .jj_review
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let changes = jj::changes(self.workdir(), revset)?;
        // The working copy has no version to come back to.
        let layers = changes
            .iter()
            .filter(|c| !c.working_copy)
            .map(|c| Revision {
                change: c.change_id.clone(),
                version: c.commit_id.clone(),
            })
            .collect();
        let mut diff = if review.interdiff {
            self.load_change_sets(&changes, &review.originals, review.stack_order)?
        } else {
            self.load_layers(&changes)?
        };
        diff.layers = layers;
        diff.generation = review.generation;
        Ok(diff)
    }

    /// The stack, one section per change against its first parent.
    fn load_layers(&self, changes: &[jj::Change]) -> Result<Diff> {
        let mut layers = Vec::new();
        let mut spans = Vec::new();
        let mut all_sources = Vec::new();
        for change in changes {
            let (diff, old, new) = self.jj_change_diff(change)?;
            let (files, sources) = read_files(&self.repo, &diff)?;
            // Nothing to review, like the empty working copy jj keeps on top.
            if files.is_empty() {
                continue;
            }
            all_sources.extend(sources);
            spans.push(Span {
                old: point(old.as_ref()),
                new,
            });
            layers.push((change, files));
        }
        let count = layers.len();
        let parts = layers
            .into_iter()
            .enumerate()
            .map(|(i, (change, files))| {
                let mut rationale = format!(
                    "Layer {} of {count}: {} → {}.",
                    i + 1,
                    change.base,
                    change.short
                );
                if change.working_copy {
                    rationale += " The working copy, as it is on disk.";
                }
                if change.parents.len() > 1 {
                    rationale += " A merge, shown against its first parent.";
                }
                if change.conflict {
                    rationale += " Has conflicts: their markers show as added lines.";
                }
                if !change.bookmarks.is_empty() {
                    rationale += &format!(" Bookmarks: {}.", change.bookmarks.join(", "));
                }
                (change.title(), rationale, files)
            })
            .collect();
        Ok(Diff::sectioned(parts)
            .with_spans(spans)
            .with_sources(all_sources))
    }

    /// The change sets made to each layer since its original version, one
    /// section each: the latest first, or layer by layer, oldest first
    /// within a layer, with `stack_order`. A change set that only moved the
    /// layer onto a new parent has nothing of its own and is left out.
    fn load_change_sets(
        &self,
        changes: &[jj::Change],
        originals: &BTreeMap<String, String>,
        stack_order: bool,
    ) -> Result<Diff> {
        let mut parts = Vec::new();
        let mut all_sources = Vec::new();
        for change in changes.iter().filter(|c| !c.working_copy) {
            let Some(original) = originals.get(&change.change_id) else {
                continue;
            };
            if *original == change.commit_id {
                continue;
            }
            let sets = jj::change_sets(self.workdir(), change, original).unwrap_or_else(|| {
                vec![jj::ChangeSet {
                    from: original.clone(),
                    to: change.commit_id.clone(),
                    label: "everything since the original".to_string(),
                    started: None,
                    ended: None,
                }]
            });
            let mut shown = Vec::new();
            for set in sets {
                let Some(interdiff) = self.interdiff(&set.from, &set.to)? else {
                    continue;
                };
                if !interdiff.files.is_empty() {
                    shown.push((set, interdiff));
                }
            }
            let count = shown.len();
            for (i, (set, interdiff)) in shown.into_iter().enumerate() {
                let mut rationale = format!(
                    "Change set {} of {count} to {} since rrrev first saw it.",
                    i + 1,
                    change.title()
                );
                if interdiff.approximate {
                    rationale += " Roughly: replaying the version before onto this one's parent conflicts, so changes underneath may show too.";
                }
                let title = match set.when() {
                    Some(when) => format!("{when} · {} ▸ {}", change.short, set.label),
                    None => format!("{} ▸ {}", change.short, set.label),
                };
                let ended = set.ended.as_ref().map_or(i64::MIN, |s| s.epoch);
                // The sources go with their files, wherever the sort puts them.
                parts.push((
                    ended,
                    (title, rationale, interdiff.files),
                    interdiff.sources,
                ));
            }
        }
        if !stack_order {
            // Reversed first, so that sets made in the same second still
            // come latest-in-the-stack first.
            parts.reverse();
            parts.sort_by_key(|(ended, ..)| std::cmp::Reverse(*ended));
        }
        let mut sections = Vec::with_capacity(parts.len());
        for (_, part, sources) in parts {
            sections.push(part);
            all_sources.extend(sources);
        }
        Ok(Diff::sectioned(sections).with_sources(all_sources))
    }

    /// The tree a jj change is shown against: its first parent's, or none
    /// on top of jj's root.
    fn jj_parent_tree(&self, change: &jj::Change) -> Result<Option<Tree<'_>>> {
        match change.parents.first() {
            Some(parent) if parent != jj::ROOT_PARENT => Ok(Some(self.jj_tree(parent)?)),
            _ => Ok(None),
        }
    }

    /// What a jj change changed from its version `from` to its version
    /// `to`, as `jj interdiff` has it: `from` replayed onto `to`'s parent,
    /// against `to`, so that what moved underneath doesn't show. `None`
    /// when either version is gone from the repository.
    fn interdiff(&self, from: &str, to: &str) -> Result<Option<Interdiff>> {
        let commit = |id: &str| {
            git2::Oid::from_str(id)
                .ok()
                .and_then(|id| self.repo.find_commit(id).ok())
        };
        let (Some(old), Some(new)) = (commit(from), commit(to)) else {
            return Ok(None);
        };
        let empty = self.repo.find_tree(self.repo.treebuilder(None)?.write()?)?;
        let parent_tree = |c: &Commit<'_>| -> Result<Tree<'_>> {
            match c.parent_id(0) {
                Ok(id) => self.jj_tree(&id.to_string()),
                Err(_) => Ok(empty.clone()),
            }
        };
        let (old_parent, new_parent) = (parent_tree(&old)?, parent_tree(&new)?);
        let old_tree = self.jj_tree(from)?;
        let new_tree = self.jj_tree(to)?;
        // A file neither version touches is its parent's on both sides, so
        // it can't show: everything happens on the files they do touch,
        // which keeps a merge in a big repository from going through all
        // of it.
        let mut paths = BTreeSet::new();
        differing_paths(
            &self.repo,
            &[old_parent.clone(), old_tree.clone()],
            "",
            &mut paths,
        )?;
        differing_paths(
            &self.repo,
            &[new_parent.clone(), new_tree.clone()],
            "",
            &mut paths,
        )?;
        let only = |tree: &Tree<'_>| -> Result<Tree<'_>> {
            let files: Vec<_> = paths
                .iter()
                .map(|path| {
                    let entry = tree
                        .get_path(Path::new(path))
                        .ok()
                        .filter(|e| e.kind() != Some(git2::ObjectType::Tree));
                    (path.as_str(), entry.map(|e| (e.id(), e.filemode())))
                })
                .collect();
            match with_files(&self.repo, None, &files)? {
                Some(id) => Ok(self.repo.find_tree(id)?),
                None => Ok(empty.clone()),
            }
        };
        let (old_parent, new_parent) = (only(&old_parent)?, only(&new_parent)?);
        let (old_tree, new_tree) = (only(&old_tree)?, only(&new_tree)?);
        let mut merged = self
            .repo
            .merge_trees(&old_parent, &new_parent, &old_tree, None)?;
        let (replayed, approximate) = if merged.has_conflicts() {
            // Then the old version as it was, against the new.
            (old_tree, true)
        } else {
            let id = merged.write_tree_to(&self.repo)?;
            (self.repo.find_tree(id)?, false)
        };
        let mut diff = self
            .repo
            .diff_tree_to_tree(Some(&replayed), Some(&new_tree), None)?;
        diff.find_similar(None)?;
        let (files, sources) = read_files(&self.repo, &diff)?;
        Ok(Some(Interdiff {
            files,
            sources,
            approximate,
        }))
    }

    /// A jj commit's tree, with any conflict as jj would check it out.
    fn jj_tree(&self, commit: &str) -> Result<Tree<'_>> {
        let id = git2::Oid::from_str(commit)?;
        let tree = self
            .repo
            .find_commit(id)
            .with_context(|| format!("jj's commit {commit} isn't in git"))?
            .tree()?;
        let conflicted = tree
            .iter()
            .any(|e| e.name().is_ok_and(|n| n.starts_with(JJ_CONFLICT_PREFIX)));
        if !conflicted {
            return Ok(tree);
        }
        let cached = self
            .materialized
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(commit)
            .copied();
        if let Some(id) = cached {
            return Ok(self.repo.find_tree(id)?);
        }
        let tree = self.materialize(commit, &tree)?;
        self.materialized
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(commit.to_string(), tree.id());
        Ok(tree)
    }

    /// A conflicted commit's tree with each conflicted file's text as jj
    /// writes it to the working copy, markers included. In git jj keeps
    /// every side in a folder of its own (`.jjconflict-side-0/…`) and one
    /// side's text at the file's path, which would read as if the layer
    /// left the file alone. What this writes goes to memory only.
    fn materialize(&self, commit: &str, tree: &Tree<'_>) -> Result<Tree<'_>> {
        // Only the top of the tree has jj's folders and note: the rest of
        // it is left as it is, however big the repository.
        let mut root = self.repo.treebuilder(Some(tree))?;
        let mut terms = Vec::new();
        for entry in tree.iter() {
            let Ok(name) = entry.name() else {
                continue;
            };
            if name == JJ_CONFLICT_README {
                root.remove(name)?;
            } else if name.starts_with(JJ_CONFLICT_PREFIX) {
                root.remove(name)?;
                if let Ok(term) = entry.to_object(&self.repo)?.peel_to_tree() {
                    terms.push(term);
                }
            }
        }
        let clean = self.repo.find_tree(root.write()?)?;
        // Each term (base or side) is a whole tree, but only the files
        // where they differ are conflicted: those are what jj is asked
        // for, one process each, rather than every file in the repository.
        let mut paths = BTreeSet::new();
        differing_paths(&self.repo, &terms, "", &mut paths)?;
        let mut files = Vec::with_capacity(paths.len());
        for path in &paths {
            let Some(text) = jj::file_at(self.workdir(), commit, path) else {
                files.push((path.as_str(), None));
                continue;
            };
            // An executable stays one.
            let mode = clean
                .get_path(Path::new(path))
                .ok()
                .filter(|e| e.kind() == Some(git2::ObjectType::Blob))
                .map_or(0o100644, |e| e.filemode());
            files.push((path.as_str(), Some((self.repo.blob(&text)?, mode))));
        }
        let id = with_files(&self.repo, Some(&clean), &files)?;
        match id {
            Some(id) => Ok(self.repo.find_tree(id)?),
            None => Ok(self.repo.find_tree(self.repo.treebuilder(None)?.write()?)?),
        }
    }
}

/// A file to put in a tree: its blob and mode.
type FileEntry = (git2::Oid, i32);

/// `tree` with each of `files` (paths within it) set to its blob, or gone
/// where it has none. Only the folders on the way to them are written
/// again. `None` when nothing is left.
fn with_files(
    repo: &Repository,
    tree: Option<&Tree<'_>>,
    files: &[(&str, Option<FileEntry>)],
) -> Result<Option<git2::Oid>> {
    let mut builder = repo.treebuilder(tree)?;
    let mut folders: BTreeMap<&str, Vec<(&str, Option<FileEntry>)>> = BTreeMap::new();
    for &(path, file) in files {
        if let Some((folder, rest)) = path.split_once('/') {
            folders.entry(folder).or_default().push((rest, file));
            continue;
        }
        match file {
            Some((id, mode)) => {
                builder.insert(path, id, mode)?;
            }
            None => {
                if builder.get(path)?.is_some() {
                    builder.remove(path)?;
                }
            }
        }
    }
    for (folder, files) in folders {
        let sub = tree
            .and_then(|t| t.get_name(folder))
            .filter(|e| e.kind() == Some(git2::ObjectType::Tree))
            .map(|e| repo.find_tree(e.id()))
            .transpose()?;
        match with_files(repo, sub.as_ref(), &files)? {
            Some(id) => {
                builder.insert(folder, id, 0o040000)?;
            }
            None => {
                if builder.get(folder)?.is_some() {
                    builder.remove(folder)?;
                }
            }
        }
    }
    if builder.is_empty() {
        return Ok(None);
    }
    Ok(Some(builder.write()?))
}

/// The files under `prefix` that aren't the same in every one of `terms`,
/// added to `paths`. A folder that is the same tree in all of them isn't
/// looked into, so this costs what the terms differ by, not their size.
fn differing_paths(
    repo: &Repository,
    terms: &[Tree<'_>],
    prefix: &str,
    paths: &mut BTreeSet<String>,
) -> Result<()> {
    let names: BTreeSet<Vec<u8>> = terms
        .iter()
        .flat_map(|t| t.iter().map(|e| e.name_bytes().to_vec()))
        .collect();
    for name in names {
        let Ok(name) = String::from_utf8(name) else {
            continue;
        };
        let entries: Vec<_> = terms.iter().map(|t| t.get_name(&name)).collect();
        let key = |e: &Option<git2::TreeEntry<'_>>| e.as_ref().map(|e| (e.id(), e.filemode()));
        if entries.iter().all(|e| key(e) == key(&entries[0])) {
            continue;
        }
        let path = format!("{prefix}{name}");
        let subtrees: Vec<_> = entries
            .iter()
            .map(|e| {
                e.as_ref()
                    .filter(|e| e.kind() == Some(git2::ObjectType::Tree))
                    .map(|e| repo.find_tree(e.id()))
                    .transpose()
            })
            .collect::<Result<_, _>>()?;
        if subtrees.iter().all(Option::is_some) {
            let subtrees: Vec<_> = subtrees.into_iter().flatten().collect();
            differing_paths(repo, &subtrees, &format!("{path}/"), paths)?;
            continue;
        }
        // A file in some terms, a folder or nothing in others: the file,
        // and everything in the folders.
        if entries
            .iter()
            .flatten()
            .any(|e| e.kind() == Some(git2::ObjectType::Blob))
        {
            paths.insert(path.clone());
        }
        for tree in subtrees.into_iter().flatten() {
            tree.walk(git2::TreeWalkMode::PreOrder, |dir, e| {
                if e.kind() == Some(git2::ObjectType::Blob)
                    && let Ok(file) = e.name()
                {
                    paths.insert(format!("{path}/{dir}{file}"));
                }
                git2::TreeWalkResult::Ok
            })?;
        }
    }
    Ok(())
}

/// What a jj change changed between two of its versions.
struct Interdiff {
    files: Vec<FileDiff>,
    sources: Vec<Sources>,
    /// Whether the old version couldn't be replayed onto the new parent
    /// cleanly, so changes underneath may show too.
    approximate: bool,
}

/// What the folders jj keeps a conflict's sides in start with.
const JJ_CONFLICT_PREFIX: &str = ".jjconflict-";
/// The note jj leaves at the top of a conflicted commit's tree in git.
const JJ_CONFLICT_README: &str = "JJ-CONFLICT-README";

/// `path` as the file system resolves it, or as given if it can't.
fn fs_canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The id of git's empty tree.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// Options for diffs against the working tree: untracked files included, in full.
fn worktree_options() -> DiffOptions {
    let mut opts = DiffOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true);
    opts
}

/// Files bigger than this aren't read whole: no breadcrumbs or extra
/// context for them, which they'd be slow to give anyway.
const MAX_SOURCE_BYTES: usize = 4 << 20;

/// Each file's text on both sides, from the object database, or from the
/// working tree for a side that isn't stored yet.
fn read_sources(repo: &Repository, delta: &git2::DiffDelta) -> Sources {
    let read = |file: git2::DiffFile, workdir_fallback: bool| -> Option<super::Source> {
        if !file.exists() || file.size() as usize > MAX_SOURCE_BYTES {
            return None;
        }
        let from_odb = (!file.id().is_zero())
            .then(|| repo.find_blob(file.id()).ok())
            .flatten();
        if let Some(blob) = from_odb {
            return (!blob.is_binary()).then(|| Sources::lines(blob.content()));
        }
        let path = repo.workdir()?.join(file.path()?);
        let bytes = std::fs::read(path)
            .ok()
            .filter(|b| workdir_fallback && b.len() <= MAX_SOURCE_BYTES)?;
        (!bytes.contains(&0)).then(|| Sources::lines(&bytes))
    };
    Sources {
        old: read(delta.old_file(), false),
        new: read(delta.new_file(), true),
    }
}

fn read_files(repo: &Repository, diff: &git2::Diff) -> Result<(Vec<FileDiff>, Vec<Sources>)> {
    let mut files = Vec::with_capacity(diff.deltas().len());
    let mut sources = Vec::with_capacity(diff.deltas().len());
    for idx in 0..diff.deltas().len() {
        let delta = diff.get_delta(idx).expect("index within deltas()");
        let path = |file: git2::DiffFile| file.path().map(|p| p.to_string_lossy().into_owned());
        let mut file = FileDiff {
            old_path: path(delta.old_file()),
            new_path: path(delta.new_file()),
            status: map_status(delta.status()),
            is_binary: delta.flags().is_binary(),
            hunks: Vec::new(),
        };
        match Patch::from_diff(diff, idx)? {
            Some(patch) => file.hunks = read_hunks(&patch)?,
            None => file.is_binary = true,
        }
        sources.push(if file.is_binary {
            Sources::default()
        } else {
            read_sources(repo, &delta)
        });
        files.push(file);
    }
    Ok((files, sources))
}

fn map_status(delta: Delta) -> FileStatus {
    match delta {
        Delta::Added | Delta::Untracked => FileStatus::Added,
        Delta::Deleted => FileStatus::Deleted,
        Delta::Modified => FileStatus::Modified,
        Delta::Renamed => FileStatus::Renamed,
        Delta::Copied => FileStatus::Copied,
        _ => FileStatus::Other,
    }
}

fn read_hunks(patch: &Patch) -> Result<Vec<Hunk>> {
    let mut hunks = Vec::with_capacity(patch.num_hunks());
    for h in 0..patch.num_hunks() {
        let (hunk, line_count) = patch.hunk(h)?;
        let mut lines = Vec::with_capacity(line_count);
        for l in 0..line_count {
            let line = patch.line_in_hunk(h, l)?;
            let kind = match line.origin() {
                '+' => LineKind::Added,
                '-' => LineKind::Removed,
                ' ' => LineKind::Context,
                _ => LineKind::NoNewline,
            };
            lines.push(DiffLine {
                kind,
                old_no: line.old_lineno(),
                new_no: line.new_lineno(),
                content: clean(line.content()),
            });
        }
        hunks.push(Hunk {
            id: Default::default(),
            header: clean(hunk.header()),
            old_start: hunk.old_start(),
            old_lines: hunk.old_lines(),
            new_start: hunk.new_start(),
            new_lines: hunk.new_lines(),
            lines,
        });
    }
    Ok(hunks)
}

/// Decodes a raw diff line for display: lossy UTF-8, no trailing newline.
fn clean(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .trim_matches(|c| c == '\n' || c == '\r')
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    pub(super) fn commit_all(repo: &Repository, message: &str) {
        let mut index = repo.index().unwrap();
        index
            .add_all(["*"], git2::IndexAddOption::DEFAULT, None)
            .unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("test", "test@example.com").unwrap();
        let parent = repo.head().ok().map(|h| h.peel_to_commit().unwrap());
        let parents: Vec<_> = parent.iter().collect();
        repo.commit(Some("HEAD"), &sig, &sig, message, &tree, &parents)
            .unwrap();
    }

    #[test]
    fn parses_specs() {
        assert_eq!(DiffSpec::from_args(None, false), DiffSpec::WorkTree);
        assert_eq!(DiffSpec::from_args(None, true), DiffSpec::Staged);
        assert_eq!(
            DiffSpec::from_args(Some("main..feat"), false),
            DiffSpec::Range {
                from: "main".into(),
                to: "feat".into()
            }
        );
        assert_eq!(
            DiffSpec::from_args(Some("main..."), false),
            DiffSpec::MergeBase {
                from: "main".into(),
                to: "HEAD".into()
            }
        );
        assert_eq!(
            DiffSpec::from_args(Some("abc123"), false),
            DiffSpec::RevToWorkTree("abc123".into())
        );
    }

    #[test]
    fn loads_worktree_changes_including_untracked() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        fs::write(dir.path().join("a.txt"), "one\ntwo\nthree\n").unwrap();
        commit_all(&repo, "init");

        fs::write(dir.path().join("a.txt"), "one\n2\nthree\n").unwrap();
        fs::write(dir.path().join("new.txt"), "hello\n").unwrap();

        let diff = GitSource::discover(dir.path(), DiffSpec::WorkTree)
            .unwrap()
            .load()
            .unwrap();
        assert_eq!(diff.files.len(), 2);

        let a = diff
            .files
            .iter()
            .find(|f| f.new_path.as_deref() == Some("a.txt"))
            .unwrap();
        assert_eq!(a.status, FileStatus::Modified);
        assert_eq!(a.hunks.len(), 1);
        let kinds: Vec<_> = a.hunks[0].lines.iter().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            [
                LineKind::Context,
                LineKind::Removed,
                LineKind::Added,
                LineKind::Context
            ]
        );
        assert_eq!(a.hunks[0].lines[2].content, "2");
        assert_eq!(a.hunks[0].lines[2].new_no, Some(2));

        let new = diff
            .files
            .iter()
            .find(|f| f.new_path.as_deref() == Some("new.txt"))
            .unwrap();
        assert_eq!(new.status, FileStatus::Added);
    }

    #[test]
    fn reads_both_sides_whole_for_context_and_scopes() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let body: String = (1..=30).map(|i| format!("    let x{i} = {i};\n")).collect();
        fs::write(dir.path().join("a.rs"), format!("fn work() {{\n{body}}}\n")).unwrap();
        commit_all(&repo, "init");
        fs::write(
            dir.path().join("a.rs"),
            format!("fn work() {{\n{}}}\n", body.replace("x15 = 15", "x15 = 16")),
        )
        .unwrap();

        let diff = GitSource::discover(dir.path(), DiffSpec::WorkTree)
            .unwrap()
            .load()
            .unwrap();
        let sources = &diff.sources[0];
        assert_eq!(sources.old.as_ref().unwrap()[15], "    let x15 = 15;");
        assert_eq!(sources.new.as_ref().unwrap()[15], "    let x15 = 16;");
        assert_eq!(diff.hunk_scope(0, 0).as_deref(), Some("fn work()"));
        let removed = diff.files[0].hunks[0]
            .lines
            .iter()
            .position(|l| l.kind == LineKind::Removed)
            .unwrap();
        assert_eq!(diff.word_changes(0, 0, removed), vec![14..16]);
    }

    #[test]
    fn looking_only_where_git_status_points_finds_every_change() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        for name in [
            "kept.txt",
            "edited.txt",
            "staged.txt",
            "deleted.txt",
            "moved.txt",
        ] {
            fs::write(
                dir.path().join(name),
                format!("{name}\nsome lines\nto match\n"),
            )
            .unwrap();
        }
        commit_all(&repo, "init");
        let base = repo.head().unwrap().peel_to_tree().unwrap();
        fs::write(dir.path().join("committed.txt"), "after the base\n").unwrap();
        commit_all(&repo, "second");
        fs::write(dir.path().join("edited.txt"), "edited\n").unwrap();
        fs::write(dir.path().join("staged.txt"), "staged\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("staged.txt")).unwrap();
        index.write().unwrap();
        fs::remove_file(dir.path().join("deleted.txt")).unwrap();
        fs::rename(dir.path().join("moved.txt"), dir.path().join("renamed.txt")).unwrap();
        fs::create_dir_all(dir.path().join("new/deeper")).unwrap();
        fs::write(dir.path().join("new/deeper/file.txt"), "untracked\n").unwrap();

        let source = GitSource::discover(dir.path(), DiffSpec::WorkTree).unwrap();
        let paths = source.changed_paths(Some(&base)).expect("git runs");
        let load = |paths| {
            let mut diff = source.workdir_diff_among(Some(&base), paths).unwrap();
            diff.find_similar(None).unwrap();
            let (files, _) = read_files(&source.repo, &diff).unwrap();
            Diff::new(files)
        };
        // An untracked folder is named as the folder, which takes in what's in it.
        assert!(paths.contains(&"new/".to_string()), "{paths:?}");
        let (narrow, full) = (load(Some(paths)), load(None));
        // A move to an untracked path shows as its two halves either way.
        let paths: Vec<_> = narrow.files.iter().map(|f| f.path()).collect();
        assert_eq!(
            paths,
            [
                "committed.txt",
                "deleted.txt",
                "edited.txt",
                "moved.txt",
                "new/deeper/file.txt",
                "renamed.txt",
                "staged.txt"
            ]
        );
        assert_eq!(narrow.fingerprint(), full.fingerprint());

        // Nothing changed at all: an empty diff, not every file.
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        fs::write(dir.path().join("a.txt"), "a\n").unwrap();
        commit_all(&repo, "init");
        let source = GitSource::discover(dir.path(), DiffSpec::WorkTree).unwrap();
        let head = repo.head().unwrap().peel_to_tree().unwrap();
        assert_eq!(source.changed_paths(Some(&head)), Some(Vec::new()));
        let diff = source.workdir_diff(Some(&head)).unwrap();
        assert_eq!(diff.deltas().len(), 0);
    }

    #[test]
    fn loads_a_stack_layer_by_layer() {
        use crate::diff::stack::Layer;
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        commit_all(&repo, "init");
        let branch = |name: &str| {
            let head = repo.head().unwrap().peel_to_commit().unwrap();
            repo.branch(name, &head, true).unwrap();
        };
        branch("trunk");
        fs::write(dir.path().join("a.txt"), "one\ntwo\n").unwrap();
        commit_all(&repo, "first");
        branch("first");
        fs::write(dir.path().join("a.txt"), "one\ntwo\nthree\n").unwrap();
        fs::write(dir.path().join("b.txt"), "b\n").unwrap();
        commit_all(&repo, "second");
        branch("second");

        let layer = |branch: &str, base: &str, pr| Layer {
            branch: branch.into(),
            base: base.into(),
            pr,
            needs_rebase: false,
        };
        let stack = Stack {
            trunk: "trunk".into(),
            layers: vec![
                layer("first", "trunk", Some(7)),
                layer("second", "first", None),
            ],
        };
        let source = GitSource::discover(dir.path(), DiffSpec::Stack(stack)).unwrap();
        assert_eq!(source.describe(), "stack trunk ← first ← second");
        assert!(
            source
                .state_file()
                .ends_with("rrrev/stack-trunk-second.json")
        );

        let diff = source.load().unwrap();
        let paths: Vec<_> = diff.files.iter().map(|f| f.path()).collect();
        assert_eq!(paths, ["a.txt", "a.txt", "b.txt"]);
        assert_eq!(diff.sections[0].title, "#7 first");
        assert_eq!(diff.sections[0].files, 0..1);
        assert_eq!(diff.sections[1].rationale, "Layer 2 of 2: first → second.");
        assert_eq!(diff.sections[1].files, 1..3);
        // Each layer shows only its own change.
        let added = |f: usize| -> Vec<&str> {
            diff.files[f].hunks[0]
                .lines
                .iter()
                .filter(|l| l.kind == LineKind::Added)
                .map(|l| l.content.as_str())
                .collect()
        };
        assert_eq!(added(0), ["two"]);
        assert_eq!(added(1), ["three"]);
        // The architecture view can read one layer on its own.
        let all = |_: &str| true;
        let (base, head) = source
            .arch_snapshots(diff.sections[0].span.as_ref(), &all)
            .unwrap();
        assert_eq!(base.files["a.txt"], "one\n");
        assert_eq!(head.files["a.txt"], "one\ntwo\n");
        assert!(!head.all.contains("b.txt"));
        let (base, head) = source
            .arch_snapshots(diff.sections[1].span.as_ref(), &all)
            .unwrap();
        assert_eq!(base.files["a.txt"], "one\ntwo\n");
        assert!(head.all.contains("b.txt"));

        // Uncommitted work is a group of its own on top of the checked-out
        // layer, starting where that layer's commit ends.
        repo.set_head("refs/heads/second").unwrap();
        fs::write(dir.path().join("c.txt"), "c\n").unwrap();
        let diff = source.load().unwrap();
        let paths: Vec<_> = diff.files.iter().map(|f| f.path()).collect();
        assert_eq!(paths, ["a.txt", "a.txt", "b.txt", "c.txt"]);
        assert_eq!(diff.sections.len(), 3);
        assert_eq!(diff.sections[1].files, 1..3);
        assert_eq!(diff.sections[2].title, UNCOMMITTED);
        assert_eq!(diff.sections[2].files, 3..4);
        let (layer, uncommitted) = (
            diff.sections[1].span.as_ref().unwrap(),
            diff.sections[2].span.as_ref().unwrap(),
        );
        assert_eq!(uncommitted.old, layer.new);
        assert_eq!(uncommitted.new, Point::Disk);
    }

    /// Lines added across the whole diff, in order.
    fn added(diff: &Diff) -> Vec<&str> {
        let lines = diff
            .files
            .iter()
            .flat_map(|f| &f.hunks)
            .flat_map(|h| &h.lines);
        lines
            .filter(|l| l.kind == LineKind::Added)
            .map(|l| l.content.as_str())
            .collect()
    }

    #[test]
    fn loads_the_last_commits_and_single_commits() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        commit_all(&repo, "first");
        fs::write(dir.path().join("a.txt"), "one\ntwo\n").unwrap();
        commit_all(&repo, "second");
        fs::write(dir.path().join("a.txt"), "one\ntwo\nthree\n").unwrap();
        commit_all(&repo, "third");
        fs::write(dir.path().join("a.txt"), "uncommitted\n").unwrap();

        let source = |spec| GitSource::discover(dir.path(), spec).unwrap();
        let last = source(DiffSpec::Last(1));
        assert!(
            last.describe().starts_with("last commit: "),
            "{}",
            last.describe()
        );
        assert!(last.describe().ends_with(" third"));
        assert_eq!(added(&last.load().unwrap()), ["three"]);
        assert_eq!(
            added(&source(DiffSpec::Last(2)).load().unwrap()),
            ["two", "three"]
        );
        // Asking for more commits than there are shows the whole history.
        assert_eq!(
            added(&source(DiffSpec::Last(10)).load().unwrap()),
            ["one", "two", "three"]
        );

        let second = source(DiffSpec::Commit("HEAD~1".into()));
        assert!(second.describe().ends_with(" second"));
        assert_eq!(added(&second.load().unwrap()), ["two"]);
        // The very first commit shows everything it added.
        assert_eq!(
            added(&source(DiffSpec::Commit("HEAD~2".into())).load().unwrap()),
            ["one"]
        );
        assert!(source(DiffSpec::Commit("nope".into())).load().is_err());
    }

    #[test]
    fn loads_what_a_branch_adds_since_it_split_off() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init_opts(
            dir.path(),
            git2::RepositoryInitOptions::new().initial_head("main"),
        )
        .unwrap();
        fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        commit_all(&repo, "init");
        let head = repo.head().unwrap().peel_to_commit().unwrap();
        repo.branch("feature", &head, false).unwrap();
        assert!(
            GitSource::branch(dir.path(), None)
                .err()
                .unwrap()
                .to_string()
                .contains("on `main` itself")
        );

        repo.set_head("refs/heads/feature").unwrap();
        fs::write(dir.path().join("a.txt"), "one\ntwo\n").unwrap();
        commit_all(&repo, "two");
        fs::write(dir.path().join("b.txt"), "b\n").unwrap();

        let source = GitSource::branch(dir.path(), None).unwrap();
        assert_eq!(
            source.describe(),
            "feature since it left main, uncommitted changes included"
        );
        assert_eq!(added(&source.load().unwrap()), ["two", "b"]);
        assert!(
            source
                .state_file()
                .ends_with("rrrev/branch-feature-main.json")
        );
        assert!(
            GitSource::branch(dir.path(), Some("nope".into()))
                .unwrap()
                .load()
                .is_err()
        );
    }

    /// Runs jj in `dir`, or `None` when it isn't installed.
    fn run_jj(dir: &Path, args: &[&str]) -> Option<String> {
        let out = std::process::Command::new("jj")
            .args(args)
            .current_dir(dir)
            .env("JJ_USER", "test")
            .env("JJ_EMAIL", "test@example.com")
            .env("JJ_EDITOR", "false")
            .output()
            .ok()?;
        assert!(
            out.status.success(),
            "jj {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    #[test]
    fn loads_a_jj_stack_change_by_change() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init_opts(
            dir.path(),
            git2::RepositoryInitOptions::new().initial_head("main"),
        )
        .unwrap();
        fs::write(dir.path().join("a.txt"), "one\ntwo\nthree\n").unwrap();
        commit_all(&repo, "init");
        let jj = |args: &[&str]| run_jj(dir.path(), args);
        if jj(&["git", "init", "--colocate"]).is_none() {
            eprintln!("jj isn't installed, skipping");
            return;
        }
        // No remote, so say where trunk is.
        jj(&[
            "config",
            "set",
            "--repo",
            "revset-aliases.\"trunk()\"",
            "main",
        ]);
        jj(&["new", "main", "-m", "First layer"]);
        fs::write(dir.path().join("a.txt"), "one\ntwo\nthree\nfour\n").unwrap();
        jj(&["new", "-m", "Second layer"]);
        fs::write(dir.path().join("a.txt"), "one\nTWO\nthree\nfour\n").unwrap();
        fs::write(dir.path().join("b.txt"), "b\n").unwrap();
        jj(&["new"]);

        let source = GitSource::jj(dir.path(), None).unwrap();
        let first = jj(&[
            "log",
            "--no-graph",
            "-r",
            "description(substring:\"First\")",
            "-T",
            "change_id",
        ])
        .unwrap();
        let short = jj(&[
            "log",
            "--no-graph",
            "-r",
            &first,
            "-T",
            "change_id.shortest(8)",
        ])
        .unwrap();
        assert!(
            source
                .state_file()
                .ends_with(format!("rrrev/jj-{}.json", &first[..12])),
            "{:?}",
            source.state_file()
        );
        assert!(
            source
                .describe()
                .starts_with(&format!("jj stack main ← {short} ← ")),
            "{}",
            source.describe()
        );

        let diff = source.load().unwrap();
        // The empty working copy on top has nothing to review.
        assert_eq!(diff.sections.len(), 2);
        assert_eq!(diff.sections[0].title, format!("{short} First layer"));
        assert_eq!(
            diff.sections[0].rationale,
            format!("Layer 1 of 2: main → {short}.")
        );
        assert!(diff.sections[1].title.ends_with(" Second layer"));
        let paths: Vec<_> = diff.files.iter().map(|f| f.path()).collect();
        assert_eq!(paths, ["a.txt", "a.txt", "b.txt"]);
        assert_eq!(added(&diff), ["four", "TWO", "b"]);
        // Each layer's span reads it on its own, from its parent.
        let (_, bottom) = source
            .arch_snapshots(diff.sections[0].span.as_ref(), &|_| true)
            .unwrap();
        assert!(!bottom.all.contains("b.txt"));
        let (before, _) = source
            .arch_snapshots(diff.sections[1].span.as_ref(), &|_| true)
            .unwrap();
        assert_eq!(before.files["a.txt"], bottom.files["a.txt"]);

        // Its commits are the changes, without the empty working copy.
        let list = source.commits().unwrap();
        let titles: Vec<_> = list.commits().map(|c| c.title()).collect();
        assert_eq!(titles, [&*diff.sections[0].title, &*diff.sections[1].title]);
        let second = list.get(1).unwrap();
        assert_eq!((second.files, second.added, second.removed), (2, 2, 1));
        let commit = source.load_commit(&second.id).unwrap();
        assert_eq!(added(&commit), ["TWO", "b"]);
        assert_eq!(commit.sections[0].title, diff.sections[1].title);

        // An edit jj hasn't snapshotted yet shows in the working copy's layer.
        fs::write(dir.path().join("c.txt"), "c\n").unwrap();
        let on_disk = source.commits().unwrap().get(2).unwrap().id.clone();
        assert_eq!(added(&source.load_commit(&on_disk).unwrap()), ["c"]);
        let diff = source.load().unwrap();
        assert_eq!(diff.sections.len(), 3);
        assert_eq!(
            diff.sections[2].title.split_once(' ').unwrap().1,
            "(no description)"
        );
        assert!(diff.sections[2].rationale.contains("The working copy"));
        assert_eq!(added(&diff), ["four", "TWO", "b", "c"]);
        fs::remove_file(dir.path().join("c.txt")).unwrap();

        // A fix to the first layer that the second one conflicts with: the
        // second shows the markers rather than jj's own bookkeeping.
        jj(&["new", "-A", &first]);
        fs::write(dir.path().join("a.txt"), "one\ntwo-ish\nthree\nfour\n").unwrap();
        jj(&["squash"]);
        let diff = source.load().unwrap();
        assert!(
            diff.sections[1].rationale.contains("Has conflicts"),
            "{:?}",
            diff.sections
        );
        let paths: Vec<_> = diff.files[diff.sections[1].files.clone()]
            .iter()
            .map(|f| f.path())
            .collect();
        assert_eq!(paths, ["a.txt", "b.txt"]);
        assert!(
            added(&diff).iter().any(|l| l.starts_with("<<<<<<<")),
            "{:?}",
            added(&diff)
        );
    }

    /// Every added line is the one the file's source has at its number: the
    /// sources are paired with the files by position.
    fn assert_sources_match_files(diff: &Diff) {
        for (i, file) in diff.files.iter().enumerate() {
            let source = diff.sources[i].new.as_ref().expect("a source");
            for line in file.hunks.iter().flat_map(|h| &h.lines) {
                if line.kind == LineKind::Added {
                    let no = line.new_no.unwrap() as usize;
                    assert_eq!(source[no - 1], line.content.trim_end_matches('\n'));
                }
            }
        }
    }

    #[test]
    fn lists_the_change_sets_made_to_each_jj_layer_since_its_original() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init_opts(
            dir.path(),
            git2::RepositoryInitOptions::new().initial_head("main"),
        )
        .unwrap();
        let lines = |n: usize| -> String { (1..=n).map(|i| format!("line {i}\n")).collect() };
        fs::write(dir.path().join("a.txt"), lines(30)).unwrap();
        commit_all(&repo, "init");
        let jj = |args: &[&str]| run_jj(dir.path(), args);
        if jj(&["git", "init", "--colocate"]).is_none() {
            eprintln!("jj isn't installed, skipping");
            return;
        }
        jj(&[
            "config",
            "set",
            "--repo",
            "revset-aliases.\"trunk()\"",
            "main",
        ]);
        jj(&["new", "main", "-m", "First layer"]);
        let mut text = lines(30).replace("line 5\n", "five\n");
        fs::write(dir.path().join("a.txt"), &text).unwrap();
        jj(&["new", "-m", "Second layer"]);
        fs::write(dir.path().join("b.txt"), "b\n").unwrap();
        jj(&["new"]);
        let id = |desc: &str, field: &str| {
            jj(&[
                "log",
                "--no-graph",
                "-r",
                &format!("description(substring:\"{desc}\")"),
                "-T",
                field,
            ])
            .unwrap()
        };
        let (first, second) = (id("First", "change_id"), id("Second", "change_id"));

        let source = GitSource::jj(dir.path(), None).unwrap();
        let stack = source.load().unwrap();
        // Both layers are tracked, the empty working copy isn't.
        let tracked: Vec<_> = stack.layers.iter().map(|l| l.change.as_str()).collect();
        assert_eq!(tracked, [first.as_str(), second.as_str()]);
        let originals: BTreeMap<String, String> = stack
            .layers
            .iter()
            .map(|l| (l.change.clone(), l.version.clone()))
            .collect();

        // A fix squashed in, as the jj-stack skill does it, then an edit
        // made in the layer itself.
        jj(&["new", "-A", &first, "-m", "review: line 15 too"]);
        text = text.replace("line 15\n", "fifteen\n");
        fs::write(dir.path().join("a.txt"), &text).unwrap();
        jj(&["squash", "-u"]);
        jj(&["edit", &first]);
        text = text.replace("line 25\n", "twenty-five\n");
        fs::write(dir.path().join("a.txt"), &text).unwrap();
        jj(&["new", &second]);

        // The default view is the whole stack, as it always was.
        let stack = source.load().unwrap();
        assert_eq!(stack.sections.len(), 2);
        assert!(stack.sections[0].title.ends_with(" First layer"));
        assert_eq!(added(&stack), ["five", "fifteen", "twenty-five", "b"]);

        let review = JjReview {
            originals,
            interdiff: true,
            generation: 7,
            ..Default::default()
        };
        source.set_jj_review(review.clone());
        let sets = source.load().unwrap();
        assert_eq!(sets.generation, 7);
        let short = id("First", "change_id.shortest(8)");
        // The latest first, each with when it was made.
        let titles: Vec<_> = sets.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles.len(), 2);
        assert!(titles[0].ends_with(&format!(" · {short} ▸ edited in place")));
        assert!(titles[1].ends_with(&format!(" · {short} ▸ review: line 15 too")));
        assert!(
            titles[0].starts_with(|c: char| c.is_ascii_digit()),
            "{titles:?}"
        );
        assert!(
            sets.sections[0]
                .rationale
                .starts_with("Change set 2 of 2 to ")
        );
        // Each change set shows only what it did; the second layer only
        // moved onto the new first one, so it has none.
        assert_eq!(added(&sets), ["twenty-five", "fifteen"]);
        assert_sources_match_files(&sets);
        assert!(
            source
                .describe()
                .ends_with(" · change sets since the original, latest first")
        );

        // Layer by layer, oldest first within a layer, when asked.
        source.set_jj_review(JjReview {
            stack_order: true,
            ..review
        });
        let by_layer = source.load().unwrap();
        assert_eq!(added(&by_layer), ["fifteen", "twenty-five"]);
        assert_sources_match_files(&by_layer);
        assert!(
            source
                .describe()
                .ends_with(" · change sets since the original, by layer")
        );
    }

    #[test]
    fn only_the_files_conflict_terms_disagree_on_are_conflicted() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let term = |files: &[(&str, &str)]| {
            let files: Vec<_> = files
                .iter()
                .map(|&(path, text)| (path, Some((repo.blob(text.as_bytes()).unwrap(), 0o100644))))
                .collect();
            let id = with_files(&repo, None, &files).unwrap().unwrap();
            repo.find_tree(id).unwrap()
        };
        let common = [("a/same.rs", "1"), ("b/deep/same.rs", "2"), ("top.rs", "3")];
        let with = |extra: &[(&'static str, &'static str)]| {
            let mut files = common.to_vec();
            files.extend_from_slice(extra);
            term(&files)
        };
        let terms = [
            with(&[("a/both.rs", "base"), ("x", "file")]),
            with(&[("a/both.rs", "ours"), ("x/inner.rs", "now a folder")]),
            with(&[("a/both.rs", "base"), ("x", "file"), ("new.rs", "added")]),
        ];
        let mut paths = BTreeSet::new();
        differing_paths(&repo, &terms, "", &mut paths).unwrap();
        assert_eq!(
            paths.into_iter().collect::<Vec<_>>(),
            ["a/both.rs", "new.rs", "x", "x/inner.rs"]
        );
    }

    #[test]
    fn setting_files_rewrites_only_the_folders_on_their_way() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::init(dir.path()).unwrap();
        let file = |text: &str, mode| Some((repo.blob(text.as_bytes()).unwrap(), mode));
        let tree = |id: Option<git2::Oid>| repo.find_tree(id.unwrap()).unwrap();
        let before = tree(
            with_files(
                &repo,
                None,
                &[
                    ("keep/a.rs", file("a", 0o100644)),
                    ("src/x.rs", file("x", 0o100644)),
                    ("src/gone/y.rs", file("y", 0o100644)),
                ],
            )
            .unwrap(),
        );
        let after = tree(
            with_files(
                &repo,
                Some(&before),
                &[("src/x.rs", file("x2", 0o100755)), ("src/gone/y.rs", None)],
            )
            .unwrap(),
        );
        assert_eq!(
            after.get_name("keep").unwrap().id(),
            before.get_name("keep").unwrap().id()
        );
        let src = repo.find_tree(after.get_name("src").unwrap().id()).unwrap();
        let x = src.get_name("x.rs").unwrap();
        assert_eq!(
            (Some(x.id()), x.filemode()),
            (file("x2", 0).map(|f| f.0), 0o100755)
        );
        // A folder left empty goes too.
        assert!(src.get_name("gone").is_none());
        assert_eq!(
            with_files(
                &repo,
                Some(&before),
                &[
                    ("keep/a.rs", None),
                    ("src/x.rs", None),
                    ("src/gone/y.rs", None)
                ]
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn no_stack_metadata_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        Repository::init(dir.path()).unwrap();
        let error = GitSource::stack(dir.path()).err().unwrap();
        assert!(
            error
                .to_string()
                .starts_with("the current branch is not part of a stack")
        );
    }

    #[test]
    fn state_file_lives_in_the_git_dir_with_a_safe_name() {
        let dir = tempfile::tempdir().unwrap();
        Repository::init(dir.path()).unwrap();
        let spec = DiffSpec::from_args(Some("main..feature/auth"), false);
        let path = GitSource::discover(dir.path(), spec).unwrap().state_file();
        assert!(
            path.ends_with(".git/rrrev/range-main..feature_auth.json"),
            "{path:?}"
        );
    }
}
