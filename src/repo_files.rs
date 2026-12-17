//! The files in the repository, for the file finder (`<space><space>`):
//! what git tracks plus new files it doesn't ignore, kept to the folders a
//! `.grep-scope` file lists when the repository has one.
//!
//! `.grep-scope` holds one folder per line, relative to the root of the
//! checkout, and `#` starts a comment. A linked worktree uses its own file
//! if it has one, else the main checkout's, so PR worktrees pick it up too.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use git2::Repository;

pub const SCOPE_FILE: &str = ".grep-scope";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoFiles {
    /// Relative to the root of the checkout, sorted.
    pub paths: Vec<String>,
    /// Whether a `.grep-scope` narrowed them down.
    pub scoped: bool,
}

/// Every file in the checkout at `workdir`, within its `.grep-scope`.
pub fn list(workdir: &Path) -> Result<RepoFiles> {
    let scope = scope_file(workdir)
        .and_then(|file| std::fs::read_to_string(file).ok())
        .map(|text| parse_scope(&text))
        .filter(|dirs| !dirs.is_empty());
    let mut paths = match ls_files(workdir, scope.as_deref()) {
        Ok(paths) => paths,
        // Without the git command, the index still has the tracked files.
        Err(_) => index_files(workdir, scope.as_deref())?,
    };
    paths.sort();
    paths.dedup();
    Ok(RepoFiles {
        paths,
        scoped: scope.is_some(),
    })
}

/// The folders a `.grep-scope` lists, without comments, blanks or slashes
/// at either end.
pub fn parse_scope(text: &str) -> Vec<String> {
    text.lines()
        .map(|line| line.split('#').next().unwrap_or("").trim())
        .map(|line| line.trim_start_matches("./").trim_matches('/'))
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

/// Whether `path` is inside one of the folders `dirs` (or is one of them).
pub fn in_scope(path: &str, dirs: &[String]) -> bool {
    dirs.iter().any(|dir| {
        path.strip_prefix(dir.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

/// The checkout's own `.grep-scope`, else the main checkout's when this is
/// a linked worktree.
fn scope_file(workdir: &Path) -> Option<PathBuf> {
    let own = workdir.join(SCOPE_FILE);
    if own.is_file() {
        return Some(own);
    }
    let repo = Repository::discover(workdir).ok()?;
    let common = repo.commondir();
    let main = common
        .file_name()
        .is_some_and(|name| name == ".git")
        .then(|| common.parent())
        .flatten()?;
    let shared = main.join(SCOPE_FILE);
    shared.is_file().then_some(shared)
}

/// `git ls-files`: tracked files and untracked ones that aren't ignored,
/// within `scope`.
fn ls_files(workdir: &Path, scope: Option<&[String]>) -> Result<Vec<String>> {
    let mut command = Command::new("git");
    command.current_dir(workdir).args([
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ]);
    if let Some(dirs) = scope {
        command.arg("--").args(dirs);
    }
    let output = command.output().context("could not run git")?;
    anyhow::ensure!(output.status.success(), "git ls-files failed");
    Ok(output
        .stdout
        .split(|&b| b == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect())
}

/// The files in git's index, within `scope`.
fn index_files(workdir: &Path, scope: Option<&[String]>) -> Result<Vec<String>> {
    let repo = Repository::discover(workdir).context("not inside a git repository")?;
    let index = repo.index().context("could not read git's index")?;
    Ok(index
        .iter()
        .map(|entry| String::from_utf8_lossy(&entry.path).into_owned())
        .filter(|path| scope.is_none_or(|dirs| in_scope(path, dirs)))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_folders_and_skips_comments() {
        let text =
            "# Locale files\nlibs/shared/i18n-assets/en\n\n  ./libs/automation/ # HA\n#libs/old\n";
        assert_eq!(
            parse_scope(text),
            vec!["libs/shared/i18n-assets/en", "libs/automation"]
        );
        assert!(parse_scope("# nothing\n\n").is_empty());
    }

    #[test]
    fn scope_matches_whole_folders() {
        let dirs = vec!["libs/automation".to_string()];
        assert!(in_scope("libs/automation/a.ts", &dirs));
        assert!(in_scope("libs/automation", &dirs));
        assert!(!in_scope("libs/automation-old/a.ts", &dirs));
        assert!(!in_scope("libs/a.ts", &dirs));
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap()
            .status;
        assert!(status.success(), "git {args:?}");
    }

    #[test]
    fn lists_tracked_and_new_files_within_the_scope() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q"]);
        for path in [
            "a/one.rs",
            "a/two.rs",
            "b/three.rs",
            "top.rs",
            "ignored.log",
        ] {
            let full = root.join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, "x").unwrap();
        }
        std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
        git(root, &["add", "a/one.rs", "top.rs"]);

        let all = list(root).unwrap();
        assert!(!all.scoped);
        assert_eq!(
            all.paths,
            vec![".gitignore", "a/one.rs", "a/two.rs", "b/three.rs", "top.rs"]
        );

        std::fs::write(root.join(SCOPE_FILE), "# mine\na\n").unwrap();
        let scoped = list(root).unwrap();
        assert!(scoped.scoped);
        assert_eq!(scoped.paths, vec!["a/one.rs", "a/two.rs"]);

        // A scope file with no folders in it narrows nothing.
        std::fs::write(root.join(SCOPE_FILE), "# nothing yet\n").unwrap();
        assert!(!list(root).unwrap().scoped);
    }

    #[test]
    fn a_worktree_uses_the_main_checkouts_scope() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("main");
        std::fs::create_dir_all(root.join("a")).unwrap();
        git(&root, &["init", "-q"]);
        std::fs::write(root.join("a/one.rs"), "x").unwrap();
        std::fs::write(root.join("b.rs"), "x").unwrap();
        git(&root, &["add", "."]);
        git(
            &root,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "first",
            ],
        );
        std::fs::write(root.join(SCOPE_FILE), "a\n").unwrap();
        let worktree = dir.path().join("wt");
        git(
            &root,
            &["worktree", "add", "-q", worktree.to_str().unwrap()],
        );
        let files = list(&worktree).unwrap();
        assert!(files.scoped);
        assert_eq!(files.paths, vec!["a/one.rs"]);
    }
}
