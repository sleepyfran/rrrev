//! Where a stack's layers above change the lines a layer adds: its own
//! lines rewritten or taken out further up, or new lines put in between
//! them, as a fix made on top after a review comment does.
//!
//! A layer follows another when it starts from the tree the other ends
//! at, so a line's number can be carried from one layer to the next
//! through the hunks in between.

use std::collections::{BTreeSet, HashMap};

use super::{Diff, FileDiff, Hunk, HunkId, LineKind, Point};

/// A line of a hunk, by its file, hunk and line indices in the diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Spot {
    pub file: usize,
    pub hunk: usize,
    pub line: usize,
}

/// A line a layer adds, and where a layer above changes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Touch {
    /// The section of the layer above.
    pub section: usize,
    /// The lower layer's line: the one changed, or the one new lines go in
    /// right after.
    pub lower: Spot,
    /// Where the layer above does it: the line it takes out, or the first
    /// one it puts in.
    pub upper: Spot,
    /// New lines go in after `lower`, which stays as it is.
    pub inserted: bool,
}

/// Every [`Touch`] in a diff, by the lower layer's hunk.
#[derive(Debug, Clone, Default)]
pub struct Later {
    by_hunk: HashMap<(usize, usize), Vec<Touch>>,
}

impl Later {
    /// Follows the lines each section adds through the sections that
    /// start where it ends. Sections without a span, like jj's change
    /// sets, have nothing to follow.
    pub fn find(diff: &Diff) -> Later {
        let mut found = BTreeSet::new();
        for (section, s) in diff.sections.iter().enumerate() {
            for file in s.files.clone() {
                let f = &diff.files[file];
                let Some(path) = f.new_path.as_deref() else {
                    continue;
                };
                for (hunk, h) in f.hunks.iter().enumerate() {
                    let added: Vec<(u32, usize)> = h
                        .lines
                        .iter()
                        .enumerate()
                        .filter(|(_, l)| l.kind == LineKind::Added)
                        .filter_map(|(i, l)| Some((l.new_no?, i)))
                        .collect();
                    if added.is_empty() {
                        continue;
                    }
                    let from = Spot {
                        file,
                        hunk,
                        line: 0,
                    };
                    follow(diff, section, path, &added, from, &mut found);
                }
            }
        }
        let mut by_hunk: HashMap<(usize, usize), Vec<Touch>> = HashMap::new();
        for touch in found {
            by_hunk
                .entry((touch.lower.file, touch.lower.hunk))
                .or_default()
                .push(touch);
        }
        Later { by_hunk }
    }

    /// What layers above do to a hunk's lines, the nearest layer first.
    pub fn of_hunk(&self, file: usize, hunk: usize) -> &[Touch] {
        self.by_hunk.get(&(file, hunk)).map_or(&[], Vec::as_slice)
    }

    /// Where the nearest layer above changes this line, if one does.
    pub fn of_line(&self, file: usize, hunk: usize, line: usize) -> Option<&Touch> {
        self.of_hunk(file, hunk)
            .iter()
            .find(|t| !t.inserted && t.lower.line == line)
    }

    /// The first change above to lines `start..=end` of a hunk: one of
    /// them changed, or new lines put in between two of them.
    pub fn within(&self, file: usize, hunk: usize, start: usize, end: usize) -> Option<&Touch> {
        self.of_hunk(file, hunk).iter().find(|t| {
            let line = t.lower.line;
            if t.inserted {
                (start..end).contains(&line)
            } else {
                (start..=end).contains(&line)
            }
        })
    }

    /// The sections above that change a hunk's lines, nearest first.
    pub fn sections(&self, file: usize, hunk: usize) -> Vec<usize> {
        let mut sections: Vec<usize> = self.of_hunk(file, hunk).iter().map(|t| t.section).collect();
        sections.dedup();
        sections
    }
}

impl Diff {
    /// The nearest change above to lines `start..=end` of the hunk `id`,
    /// as a comment on them is anchored.
    pub fn changed_later(&self, id: &HunkId, start: usize, end: usize) -> Option<Touch> {
        let (file, hunk) = self.files.iter().enumerate().find_map(|(f, file)| {
            let h = file.hunks.iter().position(|h| h.id == *id)?;
            Some((f, h))
        })?;
        self.later().within(file, hunk, start, end).copied()
    }
}

/// Carries `lines` (each a line number at the end of section `from` and
/// its index in the hunk `origin`) into every section that starts there.
fn follow(
    diff: &Diff,
    from: usize,
    path: &str,
    lines: &[(u32, usize)],
    origin: Spot,
    found: &mut BTreeSet<Touch>,
) {
    let Some(end) = diff.sections[from].span.as_ref().map(|s| &s.new) else {
        return;
    };
    // The files on disk change as they're read, so nothing follows them.
    if !matches!(end, Point::Tree(Some(_))) {
        return;
    }
    for (section, s) in diff.sections.iter().enumerate().skip(from + 1) {
        if s.span.as_ref().map(|s| &s.old) != Some(end) {
            continue;
        }
        let changed = s
            .files
            .clone()
            .find(|&f| diff.files[f].old_path.as_deref() == Some(path));
        let Some(file) = changed else {
            // Untouched here: the same lines, at the same numbers.
            follow(diff, section, path, lines, origin, found);
            continue;
        };
        let f = &diff.files[file];
        let kept = carry(f, file, section, lines, origin, found);
        if let Some(next) = f.new_path.as_deref()
            && !kept.is_empty()
        {
            follow(diff, section, next, &kept, origin, found);
        }
    }
}

/// Carries `lines` through the hunks of `f` (in section `section`),
/// noting each one a hunk takes out and each gap between two of them a
/// hunk puts lines into. Returns the lines left, at their new numbers.
fn carry(
    f: &FileDiff,
    file: usize,
    section: usize,
    lines: &[(u32, usize)],
    origin: Spot,
    found: &mut BTreeSet<Touch>,
) -> Vec<(u32, usize)> {
    let tracked: HashMap<u32, usize> = lines.iter().copied().collect();
    let lower = |line| Spot { line, ..origin };
    let upper = |hunk, line| Spot { file, hunk, line };
    for (hunk, h) in f.hunks.iter().enumerate() {
        for (at, after) in insertions(h) {
            if let (Some(&line), true) = (tracked.get(&after), tracked.contains_key(&(after + 1))) {
                found.insert(Touch {
                    section,
                    lower: lower(line),
                    upper: upper(hunk, at),
                    inserted: true,
                });
            }
        }
    }
    let mut kept = Vec::with_capacity(lines.len());
    for &(no, line) in lines {
        let mut shift: i64 = 0;
        let mut landed = None;
        for (hunk, h) in f.hunks.iter().enumerate() {
            if h.old_lines > 0 && (h.old_start..h.old_start + h.old_lines).contains(&no) {
                landed = Some(hunk);
                break;
            }
            // A hunk that only adds lines puts them after `old_start`.
            let end = h.old_start + h.old_lines.max(1);
            if end > no {
                break;
            }
            shift += i64::from(h.new_lines) - i64::from(h.old_lines);
        }
        let Some(hunk) = landed else {
            if let Ok(no) = u32::try_from(i64::from(no) + shift) {
                kept.push((no, line));
            }
            continue;
        };
        let Some((at, l)) = f.hunks[hunk]
            .lines
            .iter()
            .enumerate()
            .find(|(_, l)| l.old_no == Some(no))
        else {
            continue;
        };
        match (l.kind, l.new_no) {
            (LineKind::Context, Some(new)) => kept.push((new, line)),
            _ => {
                found.insert(Touch {
                    section,
                    lower: lower(line),
                    upper: upper(hunk, at),
                    inserted: false,
                });
            }
        }
    }
    kept
}

/// Where a hunk puts in new lines without taking any out: per run, its
/// first line's index and the old line it goes after. A run that replaces
/// removed lines is left out, as the removal already says it.
fn insertions(h: &Hunk) -> Vec<(usize, u32)> {
    let mut found = Vec::new();
    // A hunk that only adds lines says where in `old_start`.
    let mut before = if h.old_lines == 0 {
        h.old_start
    } else {
        h.old_start.saturating_sub(1)
    };
    let mut previous = None;
    let mut replacing = false;
    for (i, l) in h.lines.iter().enumerate() {
        match l.kind {
            LineKind::Removed => replacing = true,
            LineKind::Context => replacing = false,
            LineKind::Added if !replacing && previous != Some(LineKind::Added) => {
                found.push((i, before));
            }
            LineKind::Added | LineKind::NoNewline => {}
        }
        if let Some(no) = l.old_no {
            before = no;
        }
        previous = Some(l.kind);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::{DiffLine, FileStatus, HunkId, Span};
    use super::*;

    /// A hunk from lines written as `+text`, `-text` or ` text`, numbered
    /// from `old` and `new`.
    fn hunk(old: u32, new: u32, text: &[&str]) -> Hunk {
        let (mut o, mut n) = (old, new);
        let lines: Vec<DiffLine> = text
            .iter()
            .map(|t| {
                let (sign, content) = t.split_at(1);
                let (kind, old_no, new_no) = match sign {
                    "+" => (LineKind::Added, None, Some(n)),
                    "-" => (LineKind::Removed, Some(o), None),
                    _ => (LineKind::Context, Some(o), Some(n)),
                };
                o += u32::from(old_no.is_some());
                n += u32::from(new_no.is_some());
                DiffLine {
                    kind,
                    old_no,
                    new_no,
                    content: content.to_string(),
                }
            })
            .collect();
        let old_lines = lines.iter().filter(|l| l.old_no.is_some()).count() as u32;
        let new_lines = lines.iter().filter(|l| l.new_no.is_some()).count() as u32;
        Hunk {
            id: HunkId::default(),
            header: String::new(),
            // As git writes it: a hunk with no old lines goes after `old`.
            old_start: if old_lines == 0 { old - 1 } else { old },
            old_lines,
            new_start: new,
            new_lines,
            lines,
        }
    }

    fn file(path: &str, hunks: Vec<Hunk>) -> FileDiff {
        FileDiff {
            old_path: Some(path.into()),
            new_path: Some(path.into()),
            status: FileStatus::Modified,
            is_binary: false,
            hunks,
        }
    }

    fn tree(id: &str) -> Point {
        Point::Tree(Some(id.to_string()))
    }

    /// Sections of files, each from the tree named before it to the one
    /// after: `t0 → t1`, `t1 → t2` and so on, the last one ending on disk
    /// when `disk` says so.
    fn stack(layers: Vec<Vec<FileDiff>>, disk: bool) -> Diff {
        let count = layers.len();
        let parts = layers
            .into_iter()
            .enumerate()
            .map(|(i, files)| (format!("layer {i}"), String::new(), files))
            .collect();
        let spans = (0..count)
            .map(|i| Span {
                old: tree(&format!("t{i}")),
                new: if disk && i + 1 == count {
                    Point::Disk
                } else {
                    tree(&format!("t{}", i + 1))
                },
            })
            .collect();
        Diff::sectioned(parts).with_spans(spans)
    }

    #[test]
    fn a_line_rewritten_above_is_found_and_the_rest_are_not() {
        let diff = stack(
            vec![
                vec![file(
                    "a.rs",
                    vec![hunk(1, 1, &[" fn f() {", "+    1", "+    2", " }"])],
                )],
                vec![file(
                    "a.rs",
                    vec![hunk(2, 2, &["     1", "-    2", "+    3", " }"])],
                )],
            ],
            true,
        );
        let later = diff.later();
        assert_eq!(later.sections(0, 0), [1]);
        assert!(later.of_line(0, 0, 1).is_none());
        let touch = later.of_line(0, 0, 2).unwrap();
        assert_eq!(
            touch.upper,
            Spot {
                file: 1,
                hunk: 0,
                line: 1
            }
        );
        // The upper layer's own lines have nothing above them.
        assert!(later.of_hunk(1, 0).is_empty());
        assert!(later.within(0, 0, 0, 1).is_none());
        assert!(later.within(0, 0, 2, 3).is_some());
    }

    #[test]
    fn lines_follow_through_layers_that_leave_them_or_move_them() {
        // Layer 1 adds lines above, moving layer 0's down by two; layer 2
        // leaves the file alone; layer 3 takes out the line layer 0 added.
        let diff = stack(
            vec![
                vec![file("a.rs", vec![hunk(1, 1, &[" a", "+b", " c"])])],
                vec![file("a.rs", vec![hunk(1, 1, &["+x", "+y", " a"])])],
                vec![file("other.rs", vec![hunk(1, 1, &["+z"])])],
                vec![file("a.rs", vec![hunk(3, 3, &[" a", "-b", " c"])])],
            ],
            false,
        );
        let touch = diff.later().of_line(0, 0, 1).unwrap();
        assert_eq!(touch.section, 3);
        assert_eq!((touch.upper.file, touch.upper.line), (3, 1));
    }

    #[test]
    fn lines_put_in_between_mark_the_hunk_but_not_a_line() {
        let diff = stack(
            vec![
                vec![file("a.rs", vec![hunk(1, 1, &["+one", "+two", "+three"])])],
                vec![file("a.rs", vec![hunk(2, 2, &[" two", "+new", " three"])])],
                // Lines after the last one aren't between two of them.
                vec![file("a.rs", vec![hunk(4, 4, &[" three", "+end"])])],
            ],
            false,
        );
        let later = diff.later();
        let touches = later.of_hunk(0, 0);
        assert_eq!(touches.len(), 1);
        assert!(touches[0].inserted);
        assert_eq!(touches[0].lower.line, 1);
        assert_eq!(touches[0].upper.line, 1);
        assert!((0..3).all(|l| later.of_line(0, 0, l).is_none()));
        // A comment on `two` and `three` covers the gap between them.
        assert!(later.within(0, 0, 1, 2).is_some());
        assert!(later.within(0, 0, 2, 2).is_none());
    }

    #[test]
    fn layers_that_dont_follow_on_see_nothing() {
        // The second section starts from a tree the first doesn't end at,
        // as change sets and layers needing a rebase do.
        let mut diff = stack(
            vec![
                vec![file("a.rs", vec![hunk(1, 1, &["+one"])])],
                vec![file("a.rs", vec![hunk(1, 1, &["-one", "+two"])])],
            ],
            false,
        );
        diff.sections[1].span.as_mut().unwrap().old = tree("elsewhere");
        assert!(diff.later().of_hunk(0, 0).is_empty());

        let diff = Diff::sectioned(vec![(
            "plain".into(),
            String::new(),
            vec![file("a.rs", vec![hunk(1, 1, &["+one"])])],
        )]);
        assert!(diff.later().of_hunk(0, 0).is_empty());
        assert!(Diff::default().later().of_hunk(0, 0).is_empty());
    }

    #[test]
    fn a_renamed_file_is_followed_under_its_new_name() {
        let mut renamed = file("b.rs", vec![hunk(1, 1, &[" one", "+two"])]);
        renamed.old_path = Some("a.rs".into());
        renamed.status = FileStatus::Renamed;
        let diff = stack(
            vec![
                vec![file("a.rs", vec![hunk(1, 1, &["+one"])])],
                vec![renamed],
                vec![file("b.rs", vec![hunk(1, 1, &["-one", " two"])])],
            ],
            false,
        );
        assert_eq!(diff.later().of_line(0, 0, 0).unwrap().section, 2);
    }
}
