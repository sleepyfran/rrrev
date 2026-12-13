//! A walkthrough of a change: the AI sorts its hunks into what matters and
//! what's plumbing, then presents what matters as steps, in the order that
//! makes the change easiest to follow. Each step is an explanation plus the
//! pieces the AI asks to show next to it: hunks, parts of files, or code it
//! wrote to illustrate a point, with lines highlighted where it says.
//!
//! A tour (`rrrev tour`) is a walkthrough with no change behind it: the
//! project as it is, shown through file pieces and snippets only.

use std::collections::{BTreeSet, HashSet};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::agent::{Cancel, DiffRequest};
use crate::diff::{Hunk, HunkId, LineKind};

/// Something that can walk a reviewer through a diff. The `claude` CLI is
/// the only one today. Runs on a background thread, so it may block, but
/// should give up soon after `cancel` fires.
pub trait Narrator: Send + Sync {
    fn walk_through(&self, request: &WalkthroughRequest, cancel: &Cancel) -> Result<Walkthrough>;
}

/// What a walkthrough is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkthroughRequest {
    pub diff: DiffRequest,
    /// The part of the change the reviewer wants walked through, in their
    /// words; `None` for all of it.
    pub focus: Option<String>,
    /// The project's architecture layers, outermost first, when it has a
    /// `.rrrev/arch.toml`; each hunk in `diff` names its own.
    pub layers: Vec<String>,
    /// A tour of the project rather than of a change: `diff` is empty and
    /// `focus`, if any, is what to follow through the code.
    pub tour: bool,
    /// For a tour, what the main loop found out about the project to start
    /// from: its folders, the files changed most lately, its docs.
    pub hints: String,
}

/// What a walkthrough covers: everything, or one stack layer, and maybe
/// only the part of it the reviewer described.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    /// The stack layer, by title; `None` for the whole change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<String>,
}

impl Scope {
    /// A few words for menus and messages.
    pub fn label(&self) -> String {
        match (&self.layer, &self.focus) {
            (_, Some(focus)) => format!("“{}”", focus.trim()),
            (Some(layer), None) => format!("layer {layer}"),
            (None, None) => "the whole change".to_string(),
        }
    }
}

/// A walkthrough kept with the review, with what it covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedWalkthrough {
    pub scope: Scope,
    /// The hunks in scope when it was written. Once they differ from the
    /// diff's, it's out of date and gets dropped.
    pub hunks: BTreeSet<HunkId>,
    pub walkthrough: Walkthrough,
    /// The slide it was closed on, to reopen there.
    #[serde(default)]
    pub slide: usize,
    /// The furthest slide reached, for how much of it has been read.
    #[serde(default)]
    pub seen: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Walkthrough {
    /// What the change does as a whole, in Markdown: the opening slide.
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub steps: Vec<Step>,
    /// Hunks judged plumbing: left out of the steps, listed at the end.
    #[serde(default)]
    pub plumbing: Vec<HunkId>,
    /// For a tour: what's worth following through the code next.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub journeys: Vec<Journey>,
}

/// Something a tour suggests following through the code next, like what
/// happens when a key is pressed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journey {
    /// A few words, for the menu.
    pub title: String,
    /// What to follow and where it starts, as the next tour is asked for.
    #[serde(default)]
    pub about: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub title: String,
    /// Where the step sits, like an architecture layer, when the AI says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The explanation, in Markdown.
    #[serde(default)]
    pub body: String,
    /// What to show next to it, top to bottom.
    #[serde(default)]
    pub show: Vec<Piece>,
}

/// Something a step shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Piece {
    /// A hunk of the diff, whole or only some of its new-side lines.
    Hunk {
        hunk: HunkId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<u32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        highlight: Vec<Lines>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
    },
    /// Lines `from..=to` of a file at one end of the change, changed or
    /// not. `text` is filled in from the repository once the AI is done.
    File {
        path: String,
        #[serde(default)]
        side: FileSide,
        from: u32,
        to: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        highlight: Vec<Lines>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        text: Vec<String>,
    },
    /// Code the AI wrote to make a point, like the data passed along;
    /// always shown as written by it.
    Snippet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        code: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
    },
    /// A kind this version doesn't know; dropped.
    #[serde(other)]
    Unknown,
}

/// Which end of the change a file is read at.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileSide {
    Old,
    #[default]
    New,
}

/// An inclusive range of line numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lines {
    pub from: u32,
    pub to: u32,
}

impl Lines {
    fn ordered(self) -> Lines {
        Lines {
            from: self.from.min(self.to),
            to: self.from.max(self.to),
        }
    }

    pub fn contains(&self, no: u32) -> bool {
        (self.from..=self.to).contains(&no)
    }
}

/// The most journeys a tour suggests, so the menu stays short.
pub const MAX_JOURNEYS: usize = 6;

/// The most lines a file piece shows, so a careless range can't fill the
/// review state with a whole file.
pub const MAX_FILE_LINES: u32 = 300;

impl Piece {
    /// Fills in a file piece's text from `read`, which gives a file's text
    /// at one end, clamping its range to the file. Others are left alone.
    pub fn load(&mut self, read: &mut dyn FnMut(&str, FileSide) -> Option<String>) {
        let Piece::File {
            path,
            side,
            from,
            to,
            text,
            ..
        } = self
        else {
            return;
        };
        let Some(source) = read(path, *side) else {
            text.clear();
            return;
        };
        let lines: Vec<&str> = source.lines().collect();
        let last = lines.len() as u32;
        let start = (*from).min(*to).max(1);
        let end = (*from).max(*to).min(last).min(start + MAX_FILE_LINES - 1);
        if start > end {
            text.clear();
            return;
        }
        (*from, *to) = (start, end);
        *text = lines[start as usize - 1..end as usize]
            .iter()
            .map(|l| l.to_string())
            .collect();
    }
}

impl Walkthrough {
    /// Fills in the text of every file piece; see [`Piece::load`].
    pub fn load_files(&mut self, read: &mut dyn FnMut(&str, FileSide) -> Option<String>) {
        for piece in self.steps.iter_mut().flat_map(|s| &mut s.show) {
            piece.load(read);
        }
    }

    /// Reads every file piece again with `read`, as for a saved tour whose
    /// code may have moved on. Returns how many pieces now show something
    /// other than when it was written.
    pub fn reload_files(
        &mut self,
        read: &mut dyn FnMut(&str, FileSide) -> Option<String>,
    ) -> usize {
        let mut changed = 0;
        for piece in self.steps.iter_mut().flat_map(|s| &mut s.show) {
            let Piece::File { text, .. } = piece else {
                continue;
            };
            let before = text.clone();
            piece.load(read);
            if let Piece::File { text, .. } = piece
                && *text != before
            {
                changed += 1;
            }
        }
        changed
    }

    /// Makes a walkthrough from a model safe to use: pieces on hunks not in
    /// the diff are dropped, as are files that couldn't be read, empty
    /// snippets, kinds this version doesn't know, and steps left with
    /// nothing to say; a hunk on a step isn't plumbing. Hunks it leaves out
    /// are the caller's to list.
    pub fn sanitize(self, known: &HashSet<&HunkId>) -> Walkthrough {
        let tidy =
            |text: Option<String>| text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        let steps: Vec<Step> = self
            .steps
            .into_iter()
            .map(|mut step| {
                step.group = tidy(step.group);
                step.show = step
                    .show
                    .into_iter()
                    .filter_map(|piece| match piece {
                        Piece::Hunk {
                            hunk,
                            from,
                            to,
                            highlight,
                            caption,
                        } => {
                            let (from, to) = match (from, to) {
                                (Some(a), Some(b)) if a > b => (Some(b), Some(a)),
                                range => range,
                            };
                            known.contains(&hunk).then(|| Piece::Hunk {
                                hunk,
                                from,
                                to,
                                highlight: highlight.into_iter().map(Lines::ordered).collect(),
                                caption: tidy(caption),
                            })
                        }
                        Piece::File {
                            path,
                            side,
                            from,
                            to,
                            highlight,
                            caption,
                            text,
                        } => (!text.is_empty()).then(|| Piece::File {
                            path,
                            side,
                            from,
                            to,
                            highlight: highlight.into_iter().map(Lines::ordered).collect(),
                            caption: tidy(caption),
                            text,
                        }),
                        Piece::Snippet {
                            language,
                            code,
                            caption,
                        } => (!code.trim().is_empty()).then(|| Piece::Snippet {
                            language: tidy(language),
                            code: code.trim_end().to_string(),
                            caption: tidy(caption),
                        }),
                        Piece::Unknown => None,
                    })
                    .collect();
                step
            })
            .filter(|s| !s.show.is_empty() || !s.body.trim().is_empty())
            .collect();
        let shown: HashSet<&HunkId> = steps.iter().flat_map(Step::hunks).collect();
        let mut seen = HashSet::new();
        let plumbing = self
            .plumbing
            .into_iter()
            .filter(|id| known.contains(id) && !shown.contains(id) && seen.insert(id.clone()))
            .collect();
        let mut titles = HashSet::new();
        let journeys = self
            .journeys
            .into_iter()
            .filter_map(|j| {
                let title = j.title.trim().to_string();
                let about = j.about.trim().to_string();
                let about = if about.is_empty() {
                    title.clone()
                } else {
                    about
                };
                (!title.is_empty() && titles.insert(title.clone()))
                    .then_some(Journey { title, about })
            })
            .take(MAX_JOURNEYS)
            .collect();
        Walkthrough {
            summary: self.summary.trim().to_string(),
            steps,
            plumbing,
            journeys,
        }
    }
}

impl Step {
    /// The hunks it shows.
    pub fn hunks(&self) -> impl Iterator<Item = &HunkId> {
        self.show.iter().filter_map(|piece| match piece {
            Piece::Hunk { hunk, .. } => Some(hunk),
            _ => None,
        })
    }
}

/// For each of `hunk`'s lines, the new-side line number it goes by: its
/// own, or for a removed line the number of the line it sat before.
fn positions(hunk: &Hunk) -> Vec<u32> {
    let mut positions = vec![0; hunk.lines.len()];
    // Backwards, so a removed line takes the number of what follows it.
    let mut next = hunk.new_start + hunk.new_lines;
    for (i, line) in hunk.lines.iter().enumerate().rev() {
        if let Some(no) = line.new_no.filter(|_| line.kind != LineKind::Removed) {
            next = no;
        }
        positions[i] = next;
    }
    // `\ No newline` goes with the line before it.
    for i in 1..hunk.lines.len() {
        if hunk.lines[i].kind == LineKind::NoNewline {
            positions[i] = positions[i - 1];
        }
    }
    positions
}

/// The indices of `hunk`'s lines whose new-side line is within `from..=to`
/// (see [`positions`]). With no range, or one that misses the hunk, all of
/// them.
pub fn hunk_lines(hunk: &Hunk, from: Option<u32>, to: Option<u32>) -> Vec<usize> {
    let all = || (0..hunk.lines.len()).collect();
    if from.is_none() && to.is_none() {
        return all();
    }
    let range = from.unwrap_or(0)..=to.unwrap_or(u32::MAX);
    let picked: Vec<usize> = positions(hunk)
        .iter()
        .enumerate()
        .filter(|(_, no)| range.contains(no))
        .map(|(i, _)| i)
        .collect();
    if picked.is_empty() { all() } else { picked }
}

/// The indices of `hunk`'s lines within any of `ranges`, by the same
/// numbering as [`hunk_lines`]; none when no range is given.
pub fn highlighted_lines(hunk: &Hunk, ranges: &[Lines]) -> Vec<usize> {
    if ranges.is_empty() {
        return Vec::new();
    }
    positions(hunk)
        .iter()
        .enumerate()
        .filter(|(_, no)| ranges.iter().any(|r| r.contains(**no)))
        .map(|(i, _)| i)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{Diff, DiffLine, FileDiff, FileStatus};

    fn line(kind: LineKind, old_no: Option<u32>, new_no: Option<u32>) -> DiffLine {
        DiffLine {
            kind,
            old_no,
            new_no,
            content: format!("{kind:?} {old_no:?} {new_no:?}"),
        }
    }

    /// New side 10-14: context 10, removed (old 11), added 11 and 12,
    /// context 13, removed (old 14) at the end.
    fn hunk() -> Hunk {
        Hunk {
            id: HunkId::default(),
            header: "@@ -10,5 +10,4 @@".into(),
            old_start: 10,
            old_lines: 5,
            new_start: 10,
            new_lines: 4,
            lines: vec![
                line(LineKind::Context, Some(10), Some(10)),
                line(LineKind::Removed, Some(11), None),
                line(LineKind::Added, None, Some(11)),
                line(LineKind::Added, None, Some(12)),
                line(LineKind::Context, Some(12), Some(13)),
                line(LineKind::Removed, Some(13), None),
            ],
        }
    }

    #[test]
    fn picks_lines_by_their_new_side_number() {
        let hunk = hunk();
        assert_eq!(hunk_lines(&hunk, None, None), [0, 1, 2, 3, 4, 5]);
        // The removed line sits before 11, so it comes with it.
        assert_eq!(hunk_lines(&hunk, Some(11), Some(12)), [1, 2, 3]);
        assert_eq!(hunk_lines(&hunk, Some(13), Some(13)), [4]);
        // A removal at the end sits after the last line.
        assert_eq!(hunk_lines(&hunk, Some(14), None), [5]);
        assert_eq!(hunk_lines(&hunk, Some(13), None), [4, 5]);
        // A range that misses the hunk shows it whole.
        assert_eq!(hunk_lines(&hunk, Some(90), Some(99)).len(), 6);
    }

    #[test]
    fn highlights_by_the_same_numbers_as_ranges() {
        let hunk = hunk();
        let at = |from, to| Lines { from, to };
        assert!(highlighted_lines(&hunk, &[]).is_empty());
        assert_eq!(highlighted_lines(&hunk, &[at(12, 12)]), [3]);
        // The removed line sits before 11.
        assert_eq!(highlighted_lines(&hunk, &[at(11, 11)]), [1, 2]);
        assert_eq!(highlighted_lines(&hunk, &[at(10, 10), at(14, 14)]), [0, 5]);
    }

    #[test]
    fn file_pieces_load_their_lines_clamped_to_the_file() {
        let mut piece = Piece::File {
            path: "a.rs".into(),
            side: FileSide::New,
            from: 3,
            to: 99,
            highlight: Vec::new(),
            caption: None,
            text: Vec::new(),
        };
        let mut asked = Vec::new();
        piece.load(&mut |path, side| {
            asked.push((path.to_string(), side));
            Some("one\ntwo\nthree\nfour\n".into())
        });
        assert_eq!(asked, [("a.rs".to_string(), FileSide::New)]);
        let Piece::File { from, to, text, .. } = &piece else {
            panic!()
        };
        assert_eq!((*from, *to), (3, 4));
        assert_eq!(text, &["three", "four"]);
        // A file that can't be read leaves nothing to show.
        piece.load(&mut |_, _| None);
        assert!(matches!(&piece, Piece::File { text, .. } if text.is_empty()));
    }

    #[test]
    fn reads_pieces_and_skips_kinds_it_does_not_know() {
        let step: Step = serde_json::from_str(
            r#"{"title":"T","body":"B","show":[
                {"kind":"hunk","hunk":"h1","highlight":[{"from":3,"to":1}]},
                {"kind":"file","path":"x.rs","from":1,"to":4},
                {"kind":"snippet","code":"{ id: 1 }","language":"json"},
                {"kind":"diagram","nodes":[]}
            ]}"#,
        )
        .unwrap();
        assert_eq!(step.show.len(), 4);
        assert!(matches!(
            &step.show[1],
            Piece::File {
                side: FileSide::New,
                ..
            }
        ));
        assert_eq!(step.show[3], Piece::Unknown);
    }

    #[test]
    fn sanitize_drops_what_it_cannot_show() {
        let files = vec![FileDiff {
            old_path: Some("a.rs".into()),
            new_path: Some("a.rs".into()),
            status: FileStatus::Modified,
            is_binary: false,
            hunks: vec![
                Hunk {
                    lines: vec![line(LineKind::Added, None, Some(1))],
                    ..hunk()
                },
                hunk(),
            ],
        }];
        let diff = Diff::new(files);
        let [one, two] = [0, 1].map(|h| diff.files[0].hunks[h].id.clone());
        let bogus: HunkId = serde_json::from_str("\"nope\"").unwrap();
        let at = |hunk: &HunkId, from, to| Piece::Hunk {
            hunk: hunk.clone(),
            from,
            to,
            highlight: Vec::new(),
            caption: None,
        };
        let walkthrough = Walkthrough {
            summary: "  Adds things.\n".into(),
            steps: vec![
                Step {
                    title: "Types".into(),
                    group: Some("  ".into()),
                    body: "First.".into(),
                    show: vec![
                        at(&one, Some(20), Some(12)),
                        at(&bogus, None, None),
                        Piece::Unknown,
                        Piece::Snippet {
                            language: None,
                            code: " \n".into(),
                            caption: None,
                        },
                        Piece::File {
                            path: "gone.rs".into(),
                            side: FileSide::New,
                            from: 1,
                            to: 2,
                            highlight: Vec::new(),
                            caption: None,
                            text: Vec::new(),
                        },
                    ],
                },
                Step {
                    title: "Gone".into(),
                    group: None,
                    body: " ".into(),
                    show: vec![at(&bogus, None, None)],
                },
            ],
            plumbing: vec![one.clone(), two.clone(), two.clone(), bogus],
            journeys: Vec::new(),
        };
        let known: HashSet<&HunkId> = [&one, &two].into();
        let clean = walkthrough.sanitize(&known);
        assert_eq!(clean.summary, "Adds things.");
        assert_eq!(clean.steps.len(), 1);
        assert_eq!(clean.steps[0].group, None);
        assert_eq!(clean.steps[0].show, [at(&one, Some(12), Some(20))]);
        // On a step, so not plumbing; and listed once.
        assert_eq!(clean.plumbing, std::slice::from_ref(&two));
    }
}
