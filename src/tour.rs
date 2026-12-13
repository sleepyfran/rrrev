//! The disk side of `rrrev tour`: what to tell the AI about the project
//! before it starts reading (its folders, the files changed most lately,
//! its docs, the files in each layer), the tours the team checked into
//! `.rrrev/tours`, and how far saved tours' code has moved since.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::app::{SHARED_DIR, SharedTour, layer_title_of, layer_titles};
use crate::arch::Project;
use crate::review::ReviewState;
use crate::walkthrough::{FileSide, SavedWalkthrough, Scope};

/// How many commits back "changed most lately" looks.
const RECENT_COMMITS: &str = "500";
/// The most folders and files a list in the hints holds.
const MAX_LISTED: usize = 40;
const MAX_HOT: usize = 15;
const MAX_PER_LAYER: usize = 8;

/// Whether `program` (the `claude` CLI) runs at all.
pub fn ai_available(program: &str) -> bool {
    Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// What the AI is told about the project up front, from git: an empty
/// string when git can't list the files.
pub fn hints(workdir: &Path, project: Option<&Project>) -> String {
    let Some(listed) = git(workdir, &["ls-files"]) else {
        return String::new();
    };
    let files: Vec<&str> = listed.lines().filter(|l| !l.is_empty()).collect();
    if files.is_empty() {
        return String::new();
    }
    let log = git(
        workdir,
        &["log", "-n", RECENT_COMMITS, "--name-only", "--format="],
    )
    .unwrap_or_default();
    let churn = churn(&log, &files);
    hints_from(&files, &churn, project)
}

/// How many recent commits touched each of `files`.
fn churn<'a>(log: &str, files: &[&'a str]) -> HashMap<&'a str, usize> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for line in log.lines().filter(|l| !l.is_empty()) {
        *counts.entry(line).or_default() += 1;
    }
    files
        .iter()
        .filter_map(|&f| counts.get(f).map(|&n| (f, n)))
        .collect()
}

fn hints_from(files: &[&str], churn: &HashMap<&str, usize>, project: Option<&Project>) -> String {
    let mut out = format!(
        "Project hints, from git ({} files tracked).\n\nFolders, two levels deep, with the files in each:\n",
        files.len()
    );
    let mut folders: BTreeMap<String, usize> = BTreeMap::new();
    for file in files {
        let dir: Vec<&str> = file.split('/').collect();
        let dir = &dir[..dir.len() - 1];
        let key = match dir.len() {
            0 => "(root)".to_string(),
            n => dir[..n.min(2)].join("/"),
        };
        *folders.entry(key).or_default() += 1;
    }
    for (folder, count) in folders.iter().take(MAX_LISTED) {
        let _ = writeln!(out, "- {folder} ({count})");
    }
    if folders.len() > MAX_LISTED {
        let _ = writeln!(out, "- … {} more", folders.len() - MAX_LISTED);
    }

    let by_churn = |list: &mut Vec<&str>| {
        list.sort_by(|a, b| {
            let (x, y) = (churn.get(a).unwrap_or(&0), churn.get(b).unwrap_or(&0));
            y.cmp(x).then(a.cmp(b))
        })
    };
    let mut hot: Vec<&str> = churn.keys().copied().collect();
    by_churn(&mut hot);
    if !hot.is_empty() {
        let _ = writeln!(
            out,
            "\nChanged most in the last {RECENT_COMMITS} commits (commits touching each):"
        );
        for file in hot.iter().take(MAX_HOT) {
            let _ = writeln!(out, "- {file} ({})", churn[file]);
        }
    }

    let docs: Vec<&str> = files
        .iter()
        .copied()
        .filter(|f| is_doc(f))
        .take(12)
        .collect();
    if !docs.is_empty() {
        let _ = writeln!(out, "\nDocs:");
        for doc in docs {
            let _ = writeln!(out, "- {doc}");
        }
    }

    if let Some(project) = project {
        let mut layers: Vec<(String, Vec<&str>)> = layer_titles(project)
            .into_iter()
            .map(|t| (t, Vec::new()))
            .collect();
        for &file in files {
            if let Some(title) = layer_title_of(project, file)
                && let Some((_, list)) = layers.iter_mut().find(|(t, _)| *t == title)
            {
                list.push(file);
            }
        }
        let _ = writeln!(
            out,
            "\nArchitecture layers, outermost first, with their most changed files:"
        );
        for (i, (title, list)) in layers.iter_mut().enumerate() {
            by_churn(list);
            let shown: Vec<&str> = list.iter().copied().take(MAX_PER_LAYER).collect();
            let _ = writeln!(
                out,
                "{}. {title} ({} files): {}",
                i + 1,
                list.len(),
                shown.join(", ")
            );
        }
    }
    out
}

/// A guide a newcomer should read: a README near the top, contributor or
/// agent notes, architecture docs, or anything under `docs/`.
fn is_doc(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    let depth = path.matches('/').count();
    let top = depth <= 1
        && [
            "readme",
            "contributing",
            "architecture",
            "agents.md",
            "claude.md",
            "hacking",
        ]
        .iter()
        .any(|n| name.starts_with(n));
    top || ((path.starts_with("docs/") || path.starts_with("doc/")) && name.ends_with(".md"))
}

fn git(workdir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(workdir)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The tours checked into `.rrrev/tours`, their code read again as it is
/// now; the big picture first. Files that aren't tours are skipped.
pub fn load_shared(
    workdir: &Path,
    read: &mut dyn FnMut(&str, FileSide) -> Option<String>,
) -> Vec<SharedTour> {
    let Ok(entries) = std::fs::read_dir(workdir.join(SHARED_DIR)) else {
        return Vec::new();
    };
    let mut tours: Vec<SharedTour> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()? != "json" {
                return None;
            }
            let name = path.file_stem()?.to_string_lossy().into_owned();
            let text = std::fs::read_to_string(&path).ok()?;
            let mut saved: SavedWalkthrough = serde_json::from_str(&text).ok()?;
            let drift = saved.walkthrough.reload_files(read);
            Some(SharedTour { name, saved, drift })
        })
        .collect();
    tours.sort_by(|a, b| {
        (a.saved.scope.focus.is_some(), &a.name).cmp(&(b.saved.scope.focus.is_some(), &b.name))
    });
    tours
}

/// Reads the code of each of your saved tours again, as it is now, and
/// says for each how many pieces show something else than when it was
/// written.
pub fn refresh(
    review: &mut ReviewState,
    read: &mut dyn FnMut(&str, FileSide) -> Option<String>,
) -> Vec<(Scope, usize)> {
    let saved: Vec<SavedWalkthrough> = review.walkthroughs().to_vec();
    let mut drift = Vec::new();
    for mut tour in saved {
        let changed = tour.walkthrough.reload_files(read);
        if changed > 0 {
            drift.push((tour.scope.clone(), changed));
            review.replace_walkthrough(tour);
        }
    }
    drift
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_list_folders_hot_files_and_docs() {
        let files = [
            "README.md",
            "Cargo.toml",
            "src/main.rs",
            "src/app/mod.rs",
            "src/app/deep/x.rs",
            "docs/guide.md",
            "src/README.md",
        ];
        let churn: HashMap<&str, usize> = [("src/main.rs", 9), ("src/app/mod.rs", 3)].into();
        let hints = hints_from(&files, &churn, None);
        assert!(hints.contains("(7 files tracked)"));
        assert!(hints.contains("- (root) (2)\n"));
        // Two levels at most: deep files count towards `src/app`.
        assert!(hints.contains("- src/app (2)\n"));
        assert!(hints.contains("- src/main.rs (9)\n- src/app/mod.rs (3)\n"));
        assert!(hints.contains("Docs:\n- README.md\n- docs/guide.md\n- src/README.md\n"));
        assert!(!hints.contains("layers"));
    }

    #[test]
    fn churn_counts_only_files_still_there() {
        let log = "a.rs\nb.rs\n\na.rs\ngone.rs\n";
        let churn = churn(log, &["a.rs", "b.rs", "c.rs"]);
        assert_eq!(churn.get("a.rs"), Some(&2));
        assert_eq!(churn.get("b.rs"), Some(&1));
        assert!(!churn.contains_key("gone.rs"));
        assert!(!churn.contains_key("c.rs"));
    }

    #[test]
    fn hints_are_empty_outside_git() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(hints(dir.path(), None), "");
    }
}
