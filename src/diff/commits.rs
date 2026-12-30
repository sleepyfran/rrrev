//! The commits a review is made of, as the sidebar lists them (`gl`), newest
//! first: one group for a branch, or one per layer of a stack, with what
//! isn't committed yet in a group of its own on top.

/// The most commits listed per group: each one is diffed for its counts.
pub const MOST: usize = 200;
/// How many of the latest commits to list when the review has none of its
/// own, like uncommitted changes on `main`.
pub const LATEST: usize = 50;
/// The `id` of the entry for what isn't committed yet.
pub const UNCOMMITTED_ID: &str = "uncommitted";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommitList {
    pub groups: Vec<CommitGroup>,
    /// Whether these are the branch's latest commits, as the review has none
    /// of its own.
    pub latest: bool,
    /// Whether a group had more than `MOST`, and only its latest are here.
    pub cut: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommitGroup {
    /// The stack layer's title; `None` outside a stack.
    pub title: Option<String>,
    pub commits: Vec<Commit>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Commit {
    /// What the source loads it by: a commit id, or a change id for jj.
    pub id: String,
    pub short: String,
    /// The first line of its message.
    pub summary: String,
    /// How long ago it was written, like `3d`.
    pub age: String,
    pub files: usize,
    pub added: usize,
    pub removed: usize,
}

impl Commit {
    pub fn is_uncommitted(&self) -> bool {
        self.id == UNCOMMITTED_ID
    }

    /// `abc1234 Subject line`.
    pub fn title(&self) -> String {
        if self.is_uncommitted() {
            self.summary.clone()
        } else {
            format!("{} {}", self.short, self.summary)
        }
    }
}

impl CommitList {
    /// Every commit, across the groups.
    pub fn commits(&self) -> impl Iterator<Item = &Commit> {
        self.groups.iter().flat_map(|g| &g.commits)
    }

    pub fn get(&self, index: usize) -> Option<&Commit> {
        self.commits().nth(index)
    }

    pub fn len(&self) -> usize {
        self.groups.iter().map(|g| g.commits.len()).sum()
    }

    /// The index of each group's first commit, leaving out empty groups.
    pub fn starts(&self) -> Vec<usize> {
        let mut next = 0;
        let mut starts = Vec::new();
        for group in &self.groups {
            if !group.commits.is_empty() {
                starts.push(next);
            }
            next += group.commits.len();
        }
        starts
    }
}
