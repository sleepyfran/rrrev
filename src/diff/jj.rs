//! A stack as jj (Jujutsu) sees it: the changes on top of trunk, each one a
//! layer reviewed against its parent. jj is only asked which commits those
//! are; the commits themselves are read from the git repository jj shares
//! in a colocated workspace, so diffing works as it does for git.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

/// The stack around the working copy: everything from the first change on
/// top of trunk up, including the changes above `@` when it sits in the
/// middle of the stack (while a layer is being fixed, say).
pub const DEFAULT_REVSET: &str = "(roots(trunk()..@))::";

/// One change of the stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub change_id: String,
    /// The shortest unique prefix of the change id, eight characters at least.
    pub short: String,
    pub commit_id: String,
    /// Commit ids, the first one being what the layer is shown against.
    pub parents: Vec<String>,
    /// What to call the first parent: a bookmark on it, or its short change id.
    pub base: String,
    pub description: String,
    pub bookmarks: Vec<String>,
    pub working_copy: bool,
    pub conflict: bool,
}

impl Change {
    /// `ruopwsrk Add the token store`.
    pub fn title(&self) -> String {
        let summary = self.description.lines().next().unwrap_or("").trim();
        if summary.is_empty() {
            format!("{} (no description)", self.short)
        } else {
            format!("{} {summary}", self.short)
        }
    }
}

/// The parent id of a change on top of jj's root commit.
pub const ROOT_PARENT: &str = "0000000000000000000000000000000000000000";

/// One JSON object per change, which `parse` reads.
const TEMPLATE: &str = concat!(
    r#""{\"commit\":" ++ json(self)"#,
    r#" ++ ",\"short\":" ++ json(stringify(change_id.shortest(8)))"#,
    r#" ++ ",\"wc\":" ++ json(current_working_copy)"#,
    r#" ++ ",\"conflict\":" ++ json(conflict)"#,
    r#" ++ ",\"bookmarks\":" ++ json(local_bookmarks.map(|b| b.name()))"#,
    r#" ++ ",\"parent_bookmarks\":" ++ json(parents.map(|p| p.bookmarks().map(|b| b.name())))"#,
    r#" ++ ",\"parent_shorts\":" ++ json(parents.map(|p| stringify(p.change_id().shortest(8))))"#,
    r#" ++ "}\n""#,
);

/// Runs jj in `workdir` without touching the working copy: no snapshot, so
/// rrrev never adds operations of its own while an agent is working. Files
/// edited since jj last looked are read from disk instead.
fn jj(workdir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let program = std::env::var("RRREV_JJ").unwrap_or_else(|_| "jj".to_string());
    let output = Command::new(&program)
        .args(["--ignore-working-copy", "--no-pager", "--color", "never"])
        .args(args)
        .current_dir(workdir)
        .output()
        .with_context(|| format!("cannot run `{program}`"))?;
    if !output.status.success() {
        bail!(
            "`jj {}` failed: {}",
            args.first().copied().unwrap_or_default(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(output.stdout)
}

/// The jj workspace `path` is in, or `None` when it isn't in one.
pub fn workspace_root(path: &Path) -> Option<PathBuf> {
    let out = jj(path, &["workspace", "root"]).ok()?;
    let root = String::from_utf8_lossy(&out).trim().to_string();
    (!root.is_empty()).then(|| PathBuf::from(root))
}

/// The changes `revset` names, bottom of the stack first.
pub fn changes(workdir: &Path, revset: &str) -> Result<Vec<Change>> {
    let out = jj(
        workdir,
        &[
            "log",
            "--no-graph",
            "--reversed",
            "-r",
            revset,
            "-T",
            TEMPLATE,
        ],
    )?;
    parse(&String::from_utf8_lossy(&out))
}

/// Reads `changes`' output: one JSON object per line.
pub fn parse(output: &str) -> Result<Vec<Change>> {
    #[derive(Deserialize)]
    struct Line {
        commit: Commit,
        short: String,
        wc: bool,
        conflict: bool,
        bookmarks: Vec<String>,
        parent_bookmarks: Vec<Vec<String>>,
        parent_shorts: Vec<String>,
    }
    #[derive(Deserialize)]
    struct Commit {
        commit_id: String,
        change_id: String,
        parents: Vec<String>,
        description: String,
    }
    output
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let line: Line = serde_json::from_str(l).context("unexpected output from `jj log`")?;
            let on_root = line.commit.parents.first().is_none_or(|p| p == ROOT_PARENT);
            let base = if on_root {
                "root".to_string()
            } else {
                line.parent_bookmarks
                    .first()
                    .and_then(|b| b.first().cloned())
                    .or_else(|| line.parent_shorts.first().cloned())
                    .unwrap_or_else(|| "root".to_string())
            };
            Ok(Change {
                change_id: line.commit.change_id,
                short: line.short,
                commit_id: line.commit.commit_id,
                parents: line.commit.parents,
                base,
                description: line.commit.description,
                bookmarks: line.bookmarks,
                working_copy: line.wc,
                conflict: line.conflict,
            })
        })
        .collect()
}

/// A file's text at `commit`, conflict markers and all, as jj would write
/// it to the working copy. `None` when the file isn't there.
pub fn file_at(workdir: &Path, commit: &str, path: &str) -> Option<Vec<u8>> {
    let escaped = path.replace('\\', "\\\\").replace('"', "\\\"");
    jj(
        workdir,
        &[
            "file",
            "show",
            "-r",
            commit,
            &format!("root-file:\"{escaped}\""),
        ],
    )
    .ok()
}

/// A point in time: seconds since the epoch to sort by, and local time to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    pub epoch: i64,
    /// `12-04 14:14`.
    pub text: String,
}

/// One version in jj's evolog of a change.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    commit: String,
    change: String,
    /// When the version was made.
    stamp: Stamp,
    /// The description's first line.
    summary: String,
    /// What the operation that made it was, like `snapshot working copy`.
    operation: String,
}

/// Every version `rev` went through, as jj's evolog has them, newest first.
fn evolution(workdir: &Path, rev: &str) -> Result<Vec<Entry>> {
    let template = concat!(
        r#"commit.commit_id() ++ "\t" ++ commit.change_id() ++ "\t""#,
        r#" ++ commit.committer().timestamp().local().format("%s") ++ "\t""#,
        r#" ++ commit.committer().timestamp().local().format("%m-%d %H:%M") ++ "\t""#,
        r#" ++ commit.description().first_line() ++ "\t""#,
        r#" ++ operation.description().first_line() ++ "\n""#,
    );
    let out = jj(
        workdir,
        &["evolog", "--no-graph", "-r", rev, "-T", template],
    )?;
    Ok(String::from_utf8_lossy(&out)
        .lines()
        .filter_map(|l| {
            let mut parts = l.splitn(6, '\t');
            Some(Entry {
                commit: parts.next()?.to_string(),
                change: parts.next()?.to_string(),
                stamp: Stamp {
                    epoch: parts.next()?.parse().ok()?,
                    text: parts.next()?.to_string(),
                },
                summary: parts.next().unwrap_or("").trim().to_string(),
                operation: parts.next().unwrap_or("").trim().to_string(),
            })
        })
        .collect())
}

/// A change set made to a layer: from one version of it to a later one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeSet {
    pub from: String,
    pub to: String,
    /// What it was: the descriptions of the changes folded in (the
    /// `review: …` steps an agent squashes), or how it was made.
    pub label: String,
    /// When the version it starts from was made, and when the one it ends
    /// at was. `None` when the evolog can't say.
    pub started: Option<Stamp>,
    pub ended: Option<Stamp>,
}

impl ChangeSet {
    /// When it happened: `12-04 13:07→14:14`, or both dates when it
    /// crosses midnight.
    pub fn when(&self) -> Option<String> {
        let (started, ended) = (&self.started.as_ref()?.text, &self.ended.as_ref()?.text);
        Some(if started == ended {
            ended.clone()
        } else if started.split(' ').next() == ended.split(' ').next() {
            let time = ended.split(' ').nth(1).unwrap_or(ended);
            format!("{started}→{time}")
        } else {
            format!("{started} → {ended}")
        })
    }
}

/// What a change set made by editing the layer itself is called.
pub const EDITED_IN_PLACE: &str = "edited in place";

/// What a change set made by `jj absorb` is called, when nothing was
/// folded in by name.
pub const ABSORBED: &str = "absorbed";

/// The change sets made to `change` since its version `original`, oldest
/// first, from jj's evolog. `None` when the evolog doesn't go back to
/// `original` (or jj can't say), for the caller to compare the two directly.
pub fn change_sets(workdir: &Path, change: &Change, original: &str) -> Option<Vec<ChangeSet>> {
    let evolog = evolution(workdir, &change.commit_id).ok()?;
    sets_in(&evolog, &change.change_id, original)
}

/// `change_sets` on an evolog.
fn sets_in(evolog: &[Entry], change: &str, original: &str) -> Option<Vec<ChangeSet>> {
    // The change's own versions, newest first, each with what was folded
    // into it on the way from the version before.
    let mut versions: Vec<(&Entry, Vec<&str>)> = Vec::new();
    let mut folded: Vec<&str> = Vec::new();
    let mut found = false;
    for entry in evolog {
        if entry.change != change {
            if !entry.summary.is_empty() && !folded.contains(&entry.summary.as_str()) {
                folded.push(&entry.summary);
            }
            continue;
        }
        if let Some(last) = versions.last_mut() {
            // In the evolog, what was folded in comes after the version it
            // made, newest first.
            last.1 = std::mem::take(&mut folded);
            last.1.reverse();
        }
        folded.clear();
        versions.push((entry, Vec::new()));
        if entry.commit == original {
            found = true;
            break;
        }
    }
    if !found {
        return None;
    }
    let mut sets: Vec<ChangeSet> = Vec::new();
    for pair in versions.windows(2).rev() {
        let ((to, folded), (from, _)) = (&pair[0], &pair[1]);
        let label = if folded.is_empty() {
            // Each absorb is its own change set: it is one step, made at
            // once from edits that had no layer of their own, so it
            // shouldn't disappear into the run of edits around it.
            if to.operation.starts_with("absorb") {
                ABSORBED.to_string()
            } else {
                EDITED_IN_PLACE.to_string()
            }
        } else {
            folded.join("; ")
        };
        // A run of edits to the layer itself (each snapshot is a version)
        // is one change set.
        if label == EDITED_IN_PLACE
            && let Some(last) = sets.last_mut()
            && last.label == EDITED_IN_PLACE
        {
            last.to = to.commit.clone();
            last.ended = Some(to.stamp.clone());
            continue;
        }
        sets.push(ChangeSet {
            from: from.commit.clone(),
            to: to.commit.clone(),
            label,
            started: Some(from.stamp.clone()),
            ended: Some(to.stamp.clone()),
        });
    }
    Some(sets)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(epoch: i64, text: &str) -> Stamp {
        Stamp {
            epoch,
            text: text.into(),
        }
    }

    fn entry(commit: &str, change: &str, summary: &str, operation: &str) -> Entry {
        Entry {
            commit: commit.into(),
            change: change.into(),
            stamp: stamp(0, "01-01 00:00"),
            summary: summary.into(),
            operation: operation.into(),
        }
    }

    #[test]
    fn change_sets_follow_the_evolog_from_the_original() {
        // Newest first, as jj prints it: two fixes squashed in, then two
        // snapshots of an edit made in place, on top of the original.
        let evolog = [
            entry("v4", "layer", "Add the store", "squash commits into v3"),
            entry(
                "f2b",
                "fix2",
                "review: handle expiry",
                "snapshot working copy",
            ),
            entry("f2a", "fix2", "review: handle expiry", "new empty commit"),
            entry("v3", "layer", "Add the store", "squash commits into v2"),
            entry("f1", "fix1", "review: rename get", "snapshot working copy"),
            entry("v2", "layer", "Add the store", "snapshot working copy"),
            entry("v1", "layer", "Add the store", "snapshot working copy"),
            entry("v0", "layer", "Add the store", "snapshot working copy"),
            entry("old", "layer", "Add the store", "new empty commit"),
            entry(
                "x",
                "earlier",
                "review: from before the original",
                "snapshot",
            ),
        ];
        let sets = sets_in(&evolog, "layer", "v0").unwrap();
        let summary: Vec<_> = sets
            .iter()
            .map(|s| (s.from.as_str(), s.to.as_str(), s.label.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                ("v0", "v2", EDITED_IN_PLACE),
                ("v2", "v3", "review: rename get"),
                ("v3", "v4", "review: handle expiry"),
            ]
        );
        assert_eq!(sets_in(&evolog, "layer", "v4"), Some(Vec::new()));
        assert_eq!(sets_in(&evolog, "layer", "gone"), None);
    }

    #[test]
    fn an_absorb_is_a_change_set_of_its_own() {
        let evolog = [
            entry("v4", "layer", "L", "absorb changes into 1 commits"),
            entry("v3", "layer", "L", "snapshot working copy"),
            entry("v2", "layer", "L", "snapshot working copy"),
            entry("v1", "layer", "L", "absorb changes into 4 commits"),
            entry("v0", "layer", "L", "snapshot working copy"),
        ];
        let sets = sets_in(&evolog, "layer", "v0").unwrap();
        let summary: Vec<_> = sets
            .iter()
            .map(|s| (s.from.as_str(), s.to.as_str(), s.label.as_str()))
            .collect();
        assert_eq!(
            summary,
            [
                ("v0", "v1", ABSORBED),
                ("v1", "v3", EDITED_IN_PLACE),
                ("v3", "v4", ABSORBED),
            ]
        );
    }

    #[test]
    fn change_sets_know_when_they_happened() {
        let at = |mut e: Entry, epoch, text| {
            e.stamp = stamp(epoch, text);
            e
        };
        let evolog = [
            at(entry("v3", "layer", "L", "snapshot"), 30, "12-04 14:14"),
            at(entry("v2", "layer", "L", "snapshot"), 20, "12-04 13:07"),
            at(entry("v1", "layer", "L", "snapshot"), 10, "12-03 17:02"),
            at(entry("v0", "layer", "L", "snapshot"), 5, "12-03 16:00"),
        ];
        let sets = sets_in(&evolog, "layer", "v0").unwrap();
        // A run of edits in place is one change set, from the version
        // before the run to its last.
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].ended.as_ref().unwrap().epoch, 30);
        assert_eq!(sets[0].when().unwrap(), "12-03 16:00 → 12-04 14:14");

        let same_day = ChangeSet {
            from: "a".into(),
            to: "b".into(),
            label: String::new(),
            started: Some(stamp(1, "12-04 13:07")),
            ended: Some(stamp(2, "12-04 14:14")),
        };
        assert_eq!(same_day.when().unwrap(), "12-04 13:07→14:14");
        let none = ChangeSet {
            started: None,
            ..same_day
        };
        assert_eq!(none.when(), None);
    }

    #[test]
    fn reads_changes_from_the_template_output() {
        let out = concat!(
            r#"{"commit":{"commit_id":"aaa","parents":["ttt"],"change_id":"ruopwsrkmppl","description":"Add the store\n\nBecause.\n"},"short":"ruopwsrk","wc":false,"conflict":false,"bookmarks":["store"],"parent_bookmarks":[["main","main"]],"parent_shorts":["vtvpnkml"]}"#,
            "\n",
            r#"{"commit":{"commit_id":"bbb","parents":["aaa"],"change_id":"zswuwtwtkxkz","description":""},"short":"zswuwtwt","wc":true,"conflict":true,"bookmarks":[],"parent_bookmarks":[["store"]],"parent_shorts":["ruopwsrk"]}"#,
            "\n",
            r#"{"commit":{"commit_id":"ccc","parents":["bbb"],"change_id":"qqq","description":"x"},"short":"qqqqqqqq","wc":false,"conflict":false,"bookmarks":[],"parent_bookmarks":[[]],"parent_shorts":["zswuwtwt"]}"#,
            "\n",
        );
        let changes = parse(out).unwrap();
        assert_eq!(changes.len(), 3);
        assert_eq!(changes[0].title(), "ruopwsrk Add the store");
        assert_eq!(changes[0].base, "main");
        assert_eq!(changes[0].bookmarks, ["store"]);
        assert_eq!(changes[1].title(), "zswuwtwt (no description)");
        assert!(changes[1].working_copy && changes[1].conflict);
        assert_eq!(changes[1].parents, ["aaa"]);
        // No bookmark on the parent: its change id.
        assert_eq!(changes[2].base, "zswuwtwt");
    }
}
