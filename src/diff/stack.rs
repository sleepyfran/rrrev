//! Stacked pull requests as `gh stack` tracks them: a chain of branches on a
//! trunk, each one a layer reviewed on its own.

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stack {
    pub trunk: String,
    /// Bottom to top. Layers already merged are left out.
    pub layers: Vec<Layer>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    pub branch: String,
    /// What the layer's diff starts from: the layer below, or the trunk.
    pub base: String,
    pub pr: Option<u64>,
    pub needs_rebase: bool,
}

impl Layer {
    /// `#12 auth-layer`, or the branch alone before the PR exists.
    pub fn title(&self) -> String {
        match self.pr {
            Some(pr) => format!("#{pr} {}", self.branch),
            None => self.branch.clone(),
        }
    }
}

impl Stack {
    /// The stack `branch` belongs to, from the metadata `gh stack` keeps in
    /// the shared git folder: no process to start nor network to wait on.
    /// `contains(a, b)` says whether branch `a`'s tip is in `b`'s history, to
    /// tell which layers need a rebase. `None` when there's no metadata, it's
    /// in a shape this doesn't know, or the branch isn't in it, for `gh`
    /// itself to have the last word.
    pub fn from_metadata(
        git_dir: &Path,
        branch: &str,
        contains: impl Fn(&str, &str) -> Option<bool>,
    ) -> Option<Stack> {
        let json = std::fs::read_to_string(git_dir.join("gh-stack")).ok()?;
        Self::parse_metadata(&json, branch, contains).ok()
    }

    /// Reads `gh stack`'s metadata file, as `from_metadata` does.
    pub fn parse_metadata(
        json: &str,
        branch: &str,
        contains: impl Fn(&str, &str) -> Option<bool>,
    ) -> Result<Stack> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Metadata {
            schema_version: u32,
            stacks: Vec<MetaStack>,
        }
        #[derive(Deserialize)]
        struct MetaStack {
            trunk: Trunk,
            branches: Vec<MetaBranch>,
        }
        #[derive(Deserialize)]
        struct Trunk {
            branch: String,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct MetaBranch {
            branch: String,
            #[serde(default)]
            pull_request: Option<MetaPr>,
        }
        #[derive(Deserialize)]
        struct MetaPr {
            number: Option<u64>,
            #[serde(default)]
            merged: bool,
        }
        let metadata: Metadata =
            serde_json::from_str(json).context("unexpected `gh stack` metadata")?;
        if metadata.schema_version != 1 {
            bail!(
                "`gh stack` metadata version {} is new to rrrev",
                metadata.schema_version
            );
        }
        let stack = metadata
            .stacks
            .into_iter()
            .find(|s| s.branches.iter().any(|b| b.branch == branch))
            .with_context(|| format!("`{branch}` is in no stack"))?;
        let branches = stack.branches.into_iter().map(|b| {
            let merged = b.pull_request.as_ref().is_some_and(|pr| pr.merged);
            let pr = b.pull_request.and_then(|pr| pr.number);
            (b.branch, merged, pr)
        });
        // As `gh stack view` has it: a layer needs a rebase when the tip
        // of the one below isn't in its history.
        Self::layered(stack.trunk.branch, branches, |base, branch| {
            contains(base, branch) == Some(false)
        })
    }

    /// The stack the checked-out branch belongs to, if any. `gh` only runs
    /// when the repository has stack metadata, so plain repositories don't
    /// pay for it, and any failure (no `gh`, not on a stack) means no stack.
    pub fn detect(git_dir: &Path, workdir: &Path) -> Option<Stack> {
        if !git_dir.join("gh-stack").exists() {
            return None;
        }
        Self::from_gh(workdir).ok()
    }

    fn from_gh(workdir: &Path) -> Result<Stack> {
        let program = std::env::var("RRREV_GH").unwrap_or_else(|_| "gh".to_string());
        let output = Command::new(&program)
            .args(["stack", "view", "--json"])
            .current_dir(workdir)
            .output()
            .with_context(|| format!("cannot run `{program}`"))?;
        if !output.status.success() {
            bail!(
                "`gh stack view` failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Self::parse(&String::from_utf8_lossy(&output.stdout))
    }

    /// Reads `gh stack view --json`.
    pub fn parse(json: &str) -> Result<Stack> {
        #[derive(Deserialize)]
        struct View {
            trunk: String,
            branches: Vec<Branch>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Branch {
            name: String,
            #[serde(default)]
            is_merged: bool,
            #[serde(default)]
            needs_rebase: bool,
            #[serde(default)]
            pr: Option<Pr>,
        }
        #[derive(Deserialize)]
        struct Pr {
            number: Option<u64>,
        }
        let view: View =
            serde_json::from_str(json.trim()).context("unexpected output from `gh stack view`")?;
        let rebase: Vec<String> = view
            .branches
            .iter()
            .filter(|b| b.needs_rebase)
            .map(|b| b.name.clone())
            .collect();
        let branches = view.branches.into_iter().map(|b| {
            let pr = b.pr.and_then(|pr| pr.number);
            (b.name, b.is_merged, pr)
        });
        Self::layered(view.trunk, branches, |_, branch| {
            rebase.iter().any(|b| b == branch)
        })
    }

    /// The layers of a stack on `trunk` from its branches, bottom to top:
    /// each one's name, whether it's merged and its PR. `needs_rebase` takes
    /// a layer's base and branch.
    fn layered(
        trunk: String,
        branches: impl Iterator<Item = (String, bool, Option<u64>)>,
        needs_rebase: impl Fn(&str, &str) -> bool,
    ) -> Result<Stack> {
        // Merged layers are in the trunk now, so the next one builds on what's below them.
        let mut base = trunk.clone();
        let mut layers = Vec::new();
        for (branch, _, pr) in branches.filter(|(_, merged, _)| !merged) {
            layers.push(Layer {
                needs_rebase: needs_rebase(&base, &branch),
                base: std::mem::replace(&mut base, branch.clone()),
                branch,
                pr,
            });
        }
        if layers.is_empty() {
            bail!("every layer of the stack is merged");
        }
        Ok(Stack { trunk, layers })
    }

    pub fn top(&self) -> &str {
        &self.layers.last().expect("a stack has a layer").branch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: &str = r#"{
      "trunk": "main",
      "currentBranch": "api",
      "branches": [
        { "name": "types", "base": "aaa", "isCurrent": false, "isMerged": true, "isQueued": false, "needsRebase": false },
        { "name": "auth", "base": "bbb", "isCurrent": false, "isMerged": false, "isQueued": false, "needsRebase": false,
          "pr": { "number": 12, "url": "https://github.com/o/r/pull/12" } },
        { "name": "api", "base": "ccc", "isCurrent": true, "isMerged": false, "isQueued": false, "needsRebase": true }
      ]
    }"#;

    #[test]
    fn parses_the_view_skipping_merged_layers() {
        let stack = Stack::parse(VIEW).unwrap();
        assert_eq!(stack.trunk, "main");
        assert_eq!(
            stack.layers,
            [
                Layer {
                    branch: "auth".into(),
                    base: "main".into(),
                    pr: Some(12),
                    needs_rebase: false
                },
                Layer {
                    branch: "api".into(),
                    base: "auth".into(),
                    pr: None,
                    needs_rebase: true
                },
            ]
        );
        assert_eq!(stack.layers[0].title(), "#12 auth");
        assert_eq!(stack.top(), "api");
    }

    #[test]
    fn rejects_junk_and_fully_merged_stacks() {
        assert!(Stack::parse("not json").is_err());
        let merged = r#"{"trunk":"main","branches":[{"name":"a","isMerged":true}]}"#;
        assert!(Stack::parse(merged).is_err());
    }

    const METADATA: &str = r#"{
      "schemaVersion": 1,
      "repository": "github.com:o/r",
      "stacks": [
        { "trunk": { "branch": "main", "head": "000" },
          "branches": [{ "branch": "other", "head": "111", "base": "000" }] },
        { "trunk": { "branch": "main", "head": "000" },
          "branches": [
            { "branch": "types", "head": "aaa", "base": "000",
              "pullRequest": { "number": 11, "url": "u", "merged": true, "mergedHead": "aaa" } },
            { "branch": "auth", "head": "bbb", "base": "aaa",
              "pullRequest": { "number": 12, "url": "u" } },
            { "branch": "api", "head": "ccc", "base": "bbb" }
          ] }
      ]
    }"#;

    #[test]
    fn reads_gh_stacks_own_metadata() {
        // `auth` moved on since `api` was cut from it.
        let contains = |base: &str, branch: &str| Some(!(base == "auth" && branch == "api"));
        let stack = Stack::parse_metadata(METADATA, "auth", contains).unwrap();
        assert_eq!(stack, Stack::parse(VIEW).unwrap());
        assert!(Stack::parse_metadata(METADATA, "nowhere", contains).is_err());
        let newer = METADATA.replace("\"schemaVersion\": 1", "\"schemaVersion\": 2");
        assert!(Stack::parse_metadata(&newer, "auth", contains).is_err());
    }

    #[test]
    fn no_metadata_means_no_stack() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Stack::detect(dir.path(), dir.path()), None);
    }
}
