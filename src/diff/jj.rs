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

#[cfg(test)]
mod tests {
    use super::*;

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
