//! The AI behind the walkthrough and the ask panel: what it's sent, and
//! how a run is cancelled.

pub mod claude;

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::diff::{Diff, HunkId, LineKind};

/// Asks a running AI to stop. Clones share the same flag.
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// The diff as the AI sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRequest {
    pub title: String,
    pub hunks: Vec<HunkSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HunkSummary {
    pub id: HunkId,
    pub path: String,
    pub header: String,
    /// Diff lines with their sign; empty for generated files.
    pub lines: Vec<String>,
    /// Each line's new-side number; `None` for removed lines.
    pub numbers: Vec<Option<u32>>,
    pub generated: bool,
    /// Only imports, exports and the like: shown, but marked as such.
    pub plumbing: bool,
    /// The architecture layer its file is in, when the project has them.
    pub layer: Option<String>,
}

/// Lines a prompt holds in all. Hunks go in whole while they fit; this
/// only keeps a huge diff from making a huge prompt.
const MAX_LINES: usize = 4000;

impl DiffRequest {
    #[cfg(test)]
    pub fn from_diff(title: &str, diff: &Diff) -> Self {
        Self::from_files(title, diff, 0..diff.files.len())
    }

    /// The hunks of `files` only, like one layer of a stack.
    pub fn from_files(title: &str, diff: &Diff, files: Range<usize>) -> Self {
        let hunks = files
            .flat_map(|f| {
                let file = &diff.files[f];
                let generated = file.looks_generated();
                file.hunks
                    .iter()
                    .enumerate()
                    .map(move |(h, hunk)| HunkSummary {
                        id: hunk.id.clone(),
                        path: file.path().to_string(),
                        header: hunk.header.clone(),
                        lines: if generated {
                            Vec::new()
                        } else {
                            hunk.lines
                                .iter()
                                .map(|line| {
                                    let sign = match line.kind {
                                        LineKind::Added => '+',
                                        LineKind::Removed => '-',
                                        LineKind::Context | LineKind::NoNewline => ' ',
                                    };
                                    format!("{sign}{}", line.content)
                                })
                                .collect()
                        },
                        numbers: if generated {
                            Vec::new()
                        } else {
                            hunk.lines
                                .iter()
                                .map(|line| line.new_no.filter(|_| line.kind != LineKind::Removed))
                                .collect()
                        },
                        generated,
                        plumbing: !generated && diff.is_plumbing(f, h),
                        layer: None,
                    })
            })
            .collect();
        Self {
            title: title.to_string(),
            hunks,
        }
    }

    /// Names each hunk's architecture layer, as `layer_of` gives it for
    /// its path.
    pub fn with_layers(mut self, layer_of: impl Fn(&str) -> Option<String>) -> Self {
        for hunk in &mut self.hunks {
            hunk.layer = layer_of(&hunk.path);
        }
        self
    }

    /// The diff as plain text, each hunk introduced by `=== <id> <path>
    /// <header>` and each line led by its new-side number, blank for removed
    /// lines, so an answer can point at lines. Hunks go in whole unless the
    /// diff is over [`MAX_LINES`]; then the longest are cut short, each
    /// saying so.
    pub fn to_prompt(&self) -> String {
        self.render(self.cap_for(MAX_LINES))
    }

    /// The most lines per hunk that keeps the whole diff within `budget`,
    /// cutting only the longest hunks; `None` when it fits as it is.
    fn cap_for(&self, budget: usize) -> Option<usize> {
        let mut lengths: Vec<usize> = self
            .hunks
            .iter()
            .filter(|h| !h.generated)
            .map(|h| h.lines.len())
            .collect();
        if lengths.iter().sum::<usize>() <= budget {
            return None;
        }
        lengths.sort_unstable();
        let mut left = budget;
        for (i, &len) in lengths.iter().enumerate() {
            let hunks = lengths.len() - i;
            if len * hunks > left {
                return Some(left / hunks);
            }
            left -= len;
        }
        None
    }

    /// The prompt, with at most `max_lines` per hunk; a hunk cut short ends
    /// with how many lines are missing.
    fn render(&self, max_lines: Option<usize>) -> String {
        let mut out = format!(
            "Diff under review: {}\n{} hunks follow.\n",
            self.title,
            self.hunks.len()
        );
        let max_lines = max_lines.unwrap_or(usize::MAX);
        if self.hunks.iter().any(|h| h.lines.len() > max_lines) {
            out += "The diff is too large to send whole: its longest hunks are cut short, \
                    each saying how many lines are missing.\n";
        }
        for hunk in &self.hunks {
            out += &format!("\n=== {} {} {}\n", hunk.id.as_str(), hunk.path, hunk.header);
            if let Some(layer) = &hunk.layer {
                out += &format!("(layer: {layer})\n");
            }
            if hunk.generated {
                out += "(generated file, content omitted)\n";
                continue;
            }
            if hunk.plumbing {
                out += "(plumbing: only imports, exports or the like)\n";
            }
            for (i, line) in hunk.lines.iter().take(max_lines).enumerate() {
                match hunk.numbers.get(i).copied().flatten() {
                    Some(no) => out += &format!("{no:>5} "),
                    None => out += "      ",
                }
                out += line;
                out.push('\n');
            }
            if hunk.lines.len() > max_lines {
                out += &format!(
                    "… {} more lines not shown: the diff is too large to send whole\n",
                    hunk.lines.len() - max_lines
                );
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{DiffLine, FileDiff, FileStatus, Hunk};

    fn diff(files: &[(&str, &[&str])]) -> Diff {
        let files = files
            .iter()
            .map(|(path, hunks)| FileDiff {
                old_path: Some(path.to_string()),
                new_path: Some(path.to_string()),
                status: FileStatus::Modified,
                is_binary: false,
                hunks: hunks
                    .iter()
                    .map(|content| Hunk {
                        id: HunkId::default(),
                        header: "@@ -1 +1 @@".into(),
                        old_start: 1,
                        old_lines: 1,
                        new_start: 1,
                        new_lines: 1,
                        lines: vec![DiffLine {
                            kind: LineKind::Added,
                            old_no: None,
                            new_no: Some(1),
                            content: content.to_string(),
                        }],
                    })
                    .collect(),
            })
            .collect();
        Diff::new(files)
    }

    #[test]
    fn prompt_marks_plumbing() {
        use crate::diff::Sources;
        let source = |line: &str| Some(std::sync::Arc::new(vec![line.to_string()]));
        let diff = diff(&[("src/a.rs", &["use a::B;"]), ("src/b.rs", &["fn b() {}"])])
            .with_sources(vec![
                Sources {
                    old: None,
                    new: source("use a::B;"),
                },
                Sources {
                    old: None,
                    new: source("fn b() {}"),
                },
            ]);
        let prompt = DiffRequest::from_diff("x", &diff).to_prompt();
        assert!(prompt.contains(
            "src/a.rs @@ -1 +1 @@\n(plumbing: only imports, exports or the like)\n    1 +use a::B;\n"
        ));
        assert_eq!(prompt.matches("(plumbing").count(), 1);
    }

    #[test]
    fn prompt_lists_every_hunk_with_its_id() {
        let diff = diff(&[("src/a.rs", &["fn a()"]), ("Cargo.lock", &["version"])]);
        let request = DiffRequest::from_diff("main..feat", &diff);
        let prompt = request.to_prompt();
        let a = diff.files[0].hunks[0].id.as_str();
        assert!(prompt.starts_with("Diff under review: main..feat\n2 hunks follow.\n"));
        assert!(prompt.contains(&format!("=== {a} src/a.rs @@ -1 +1 @@\n    1 +fn a()\n")));
        // Generated files are listed, but without their content.
        assert!(prompt.contains("Cargo.lock @@ -1 +1 @@\n(generated file, content omitted)\n"));
        assert!(!prompt.contains("+version"));
    }

    #[test]
    fn prompt_leads_lines_with_their_new_side_number() {
        let mut diff = diff(&[("a.rs", &["x"])]);
        let mut removed = diff.files[0].hunks[0].lines[0].clone();
        removed.kind = LineKind::Removed;
        removed.new_no = None;
        removed.content = "old".into();
        diff.files[0].hunks[0].lines.insert(0, removed);
        let prompt = DiffRequest::from_diff("", &diff).to_prompt();
        assert!(prompt.contains("@@ -1 +1 @@\n      -old\n    1 +x\n"));
    }

    #[test]
    fn hunks_go_in_whole_until_the_diff_is_too_large() {
        let mut diff = diff(&[("a.rs", &["x", "y"]), ("b.rs", &["z"])]);
        let lines = |diff: &mut Diff, f: usize, n: usize| {
            let line = diff.files[f].hunks[0].lines[0].clone();
            diff.files[f].hunks[0].lines = vec![line; n];
        };
        // A long hunk, but it all fits.
        lines(&mut diff, 0, 1000);
        let prompt = DiffRequest::from_diff("", &diff).to_prompt();
        assert_eq!(prompt.matches(" +x\n").count(), 1000);
        assert!(!prompt.contains("more lines"));

        // Too large: only the longest hunks are cut, to what's left.
        lines(&mut diff, 0, MAX_LINES);
        lines(&mut diff, 1, MAX_LINES);
        let prompt = DiffRequest::from_diff("", &diff).to_prompt();
        let cap = (MAX_LINES - 1) / 2;
        assert_eq!(prompt.matches(" +x\n").count(), cap);
        assert_eq!(prompt.matches(" +z\n").count(), cap);
        assert_eq!(prompt.matches(" +y\n").count(), 1);
        assert!(prompt.contains("The diff is too large to send whole"));
        assert_eq!(
            prompt
                .matches(&format!(
                    "… {} more lines not shown: the diff is too large to send whole\n",
                    MAX_LINES - cap
                ))
                .count(),
            2
        );
    }
}
