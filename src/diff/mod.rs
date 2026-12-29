//! Source-agnostic diff model, plus the trait every diff source implements.

pub mod commits;
pub mod git;
pub mod jj;
pub mod later;
pub mod plumbing;
pub mod scope;
pub mod stack;
pub mod words;

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use anyhow::Result;
use serde::{Deserialize, Serialize};

/// The title of a stack's group for what isn't committed yet.
pub const UNCOMMITTED: &str = "Not committed yet";

/// Anything that can produce a diff to review. Only git exists today (jj is
/// read through git); a piped-in patch would be a further implementation.
pub trait DiffSource {
    /// Short label for the title bar, e.g. `main..feature`.
    fn describe(&self) -> String;
    fn load(&self) -> Result<Diff>;
    /// Where review progress for this diff is saved.
    fn state_file(&self) -> PathBuf;
}

#[derive(Debug, Clone, Default)]
pub struct Diff {
    pub files: Vec<FileDiff>,
    /// Runs of files reviewed as one group each, like the layers of a stack;
    /// empty for a plain diff.
    pub sections: Vec<Section>,
    /// Per file, its whole text before and after, when the source could read
    /// it; shorter than `files` (or empty) when it couldn't.
    pub sources: Vec<Sources>,
    /// Per file, hunk and line: the byte ranges that changed word by word.
    words: Vec<Vec<Vec<Vec<Range<usize>>>>>,
    /// Per file, the old and new sides' outlines, parsed the first time a
    /// line's scopes are asked for: `None` for a language with no grammar.
    outlines: Vec<[OnceLock<Option<Vec<scope::Scope>>>; 2]>,
    /// Per file, which lines of the old and new sides are plumbing, found
    /// the first time a hunk asks: `None` for a language with no grammar.
    plumbing: Vec<[OnceLock<Option<Vec<bool>>>; 2]>,
    /// The layers as they are now, for a source that tracks them across
    /// rewrites (jj), whether or not this diff shows them.
    pub layers: Vec<Revision>,
    /// Which of its source's ways of looking this was loaded with, so one
    /// loaded before the user switched isn't shown after; 0 for most.
    pub generation: u64,
    /// Where layers above change the lines each layer adds, found the
    /// first time it's asked for.
    later: OnceLock<later::Later>,
}

/// A file's full text, line by line.
pub type Source = Arc<Vec<String>>;

/// A file's text on each side of the diff, where it exists.
#[derive(Debug, Clone, Default)]
pub struct Sources {
    pub old: Option<Source>,
    pub new: Option<Source>,
}

impl Sources {
    /// Splits file contents into lines, as the diff numbers them.
    pub fn lines(bytes: &[u8]) -> Source {
        Arc::new(
            String::from_utf8_lossy(bytes)
                .lines()
                .map(str::to_string)
                .collect(),
        )
    }
}

/// Which side of the diff a line number counts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Old,
    New,
}

/// Consecutive files of a diff that belong together, e.g. one layer's diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    pub rationale: String,
    pub files: Range<usize>,
    /// Where its changes start and end, when the source knows: a layer's
    /// do, so it can be read whole on its own. Change sets don't.
    pub span: Option<Span>,
}

/// The two ends of some changes, each one a source can read back whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub old: Point,
    pub new: Point,
}

/// One end of some changes: a saved tree by its id (`None` for nothing at
/// all, before the first commit), or the files on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Point {
    Tree(Option<String>),
    Disk,
}

/// A layer as jj knows it: its change, and the version of it (commit) now.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Revision {
    pub change: String,
    pub version: String,
}

impl Diff {
    /// Builds a diff, giving every hunk its content-based id.
    pub fn new(mut files: Vec<FileDiff>) -> Self {
        // Shared across files, since a path shows up once per section.
        let mut seen: HashMap<u64, usize> = HashMap::new();
        for file in &mut files {
            let path = file.path().to_string();
            for hunk in &mut file.hunks {
                let hash = content_hash(&path, hunk);
                let occurrence = seen.entry(hash).or_default();
                *occurrence += 1;
                hunk.id = HunkId(match *occurrence {
                    1 => format!("{hash:016x}"),
                    n => format!("{hash:016x}-{n}"),
                });
            }
        }
        let words = files
            .iter()
            .map(|f| f.hunks.iter().map(|h| words::changes(&h.lines)).collect())
            .collect();
        Diff {
            files,
            sections: Vec::new(),
            sources: Vec::new(),
            words,
            outlines: Vec::new(),
            plumbing: Vec::new(),
            layers: Vec::new(),
            generation: 0,
            later: OnceLock::new(),
        }
    }

    /// Where layers above change the lines each layer of a stack adds.
    pub fn later(&self) -> &later::Later {
        self.later.get_or_init(|| later::Later::find(self))
    }

    /// A hash of everything the diff shows: its sections, files, hunks and
    /// lines, numbers included. Two diffs with the same one look the same,
    /// so a reload that gets it back has nothing to do. The files' full
    /// text is left out, as hashing it would be slow on a big diff, and an
    /// edit to it nearly always moves or changes a hunk anyway.
    pub fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for s in &self.sections {
            (&s.title, &s.rationale, s.files.start, s.files.end).hash(&mut h);
        }
        self.layers.hash(&mut h);
        self.generation.hash(&mut h);
        for f in &self.files {
            (&f.old_path, &f.new_path, f.status, f.is_binary).hash(&mut h);
            for hunk in &f.hunks {
                hunk.header.hash(&mut h);
                for l in &hunk.lines {
                    (l.kind, l.old_no, l.new_no, &l.content).hash(&mut h);
                }
            }
            // So a hunk can't pass for the start of the next file's.
            u8::MAX.hash(&mut h);
        }
        h.finish()
    }

    /// The same diff, with the files' full text.
    /// For a diff loaded again, which of its files are unchanged from
    /// `old`'s: same paths, hunks and text on both sides. Takes over their
    /// outlines and plumbing, parsed already, and returns, per file of this
    /// diff, the index of the same file in `old`, for whatever else hangs
    /// off files by index (the highlighter's caches) to keep too.
    pub fn carry_over(&mut self, old: &Diff) -> Vec<Option<usize>> {
        let mut by_print: HashMap<u64, usize> = HashMap::new();
        for file in (0..old.files.len()).rev() {
            by_print.insert(old.file_print(file), file);
        }
        let kept: Vec<Option<usize>> = (0..self.files.len())
            .map(|file| by_print.get(&self.file_print(file)).copied())
            .collect();
        for (file, was) in kept.iter().enumerate() {
            let Some(was) = *was else { continue };
            if let (Some(to), Some(from)) = (self.outlines.get_mut(file), old.outlines.get(was)) {
                to.clone_from(from);
            }
            if let (Some(to), Some(from)) = (self.plumbing.get_mut(file), old.plumbing.get(was)) {
                to.clone_from(from);
            }
        }
        kept
    }

    /// A hash of everything about one file: its paths, hunks and text.
    fn file_print(&self, file: usize) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let f = &self.files[file];
        (&f.old_path, &f.new_path, f.status, f.is_binary).hash(&mut h);
        for hunk in &f.hunks {
            (&hunk.header, hunk.old_start, hunk.new_start).hash(&mut h);
            for l in &hunk.lines {
                (l.kind, l.old_no, l.new_no, &l.content).hash(&mut h);
            }
        }
        match self.sources.get(file) {
            Some(sources) => (Some(&sources.old), Some(&sources.new)).hash(&mut h),
            None => (None::<()>, None::<()>).hash(&mut h),
        }
        h.finish()
    }

    /// Gives each section, in order, its span.
    pub fn with_spans(mut self, spans: Vec<Span>) -> Self {
        for (section, span) in self.sections.iter_mut().zip(spans) {
            section.span = Some(span);
        }
        self
    }

    pub fn with_sources(self, sources: Vec<Sources>) -> Self {
        let outlines = sources.iter().map(|_| Default::default()).collect();
        let plumbing = sources.iter().map(|_| Default::default()).collect();
        Diff {
            sources,
            outlines,
            plumbing,
            ..self
        }
    }

    /// The byte ranges of a line's content that changed, word by word.
    pub fn word_changes(&self, file: usize, hunk: usize, line: usize) -> &[Range<usize>] {
        self.words
            .get(file)
            .and_then(|f| f.get(hunk))
            .and_then(|h| h.get(line))
            .map_or(&[], Vec::as_slice)
    }

    /// The text to show around a file's hunks: the new side, or the old one
    /// for a deleted file, with the side its line numbers count on.
    pub fn context_source(&self, file: usize) -> Option<(&Source, Side)> {
        let sources = self.sources.get(file)?;
        match (&sources.new, &sources.old) {
            (Some(new), _) => Some((new, Side::New)),
            (None, Some(old)) => Some((old, Side::Old)),
            (None, None) => None,
        }
    }

    /// The definitions around a diff line, outermost first: from the file's
    /// text when there is one, on the line's own side.
    pub fn scopes(&self, file: usize, hunk: usize, line: usize) -> Vec<scope::Scope> {
        let l = &self.files[file].hunks[hunk].lines[line];
        let sources = self.sources.get(file);
        let new = sources
            .and_then(|s| s.new.as_ref())
            .and(l.new_no)
            .map(|no| (Side::New, no));
        let old = sources
            .and_then(|s| s.old.as_ref())
            .and(l.old_no)
            .map(|no| (Side::Old, no));
        let on_side = if l.kind == LineKind::Removed {
            old.or(new)
        } else {
            new.or(old)
        };
        on_side.map_or_else(Vec::new, |(side, no)| self.scopes_at(file, side, no))
    }

    /// The definitions around line `no` of a file's text on `side`,
    /// outermost first: from a parse when its language has a grammar, from
    /// indentation otherwise.
    pub fn scopes_at(&self, file: usize, side: Side, no: u32) -> Vec<scope::Scope> {
        let sources = self.sources.get(file);
        let source = match side {
            Side::Old => sources.and_then(|s| s.old.as_ref()),
            Side::New => sources.and_then(|s| s.new.as_ref()),
        };
        let Some(source) = source else {
            return Vec::new();
        };
        let f = &self.files[file];
        let path = match side {
            Side::Old => f.old_path.as_deref(),
            Side::New => f.new_path.as_deref(),
        };
        let parse = || scope::outline(path.unwrap_or(f.path()), source);
        let uncached;
        let outline = match self.outlines.get(file) {
            Some(sides) => sides[side as usize].get_or_init(parse).as_deref(),
            // Sources set without `with_sources`, as some tests do.
            None => {
                uncached = parse();
                uncached.as_deref()
            }
        };
        match outline {
            Some(outline) => scope::within(outline, no),
            None => scope::by_indentation(source, no),
        }
    }

    /// Drops the outlines and plumbing of the files in `language`, to parse
    /// them again with a grammar built since they were asked for.
    pub fn forget_outlines(&mut self, language: &str) {
        let registry = crate::languages::Registry::global();
        for (file, f) in self.files.iter().enumerate() {
            // In `Side` order, as `scopes_at` and `is_plumbing` read them.
            let paths = [f.old_path.as_deref(), f.new_path.as_deref()];
            for (side, path) in paths.into_iter().enumerate() {
                if registry
                    .for_path(path.unwrap_or(f.path()))
                    .is_some_and(|l| l.name == language)
                {
                    if let Some(sides) = self.outlines.get_mut(file) {
                        sides[side] = OnceLock::new();
                    }
                    if let Some(sides) = self.plumbing.get_mut(file) {
                        sides[side] = OnceLock::new();
                    }
                }
            }
        }
    }

    /// Whether a hunk only changes plumbing: every line it adds or removes,
    /// blank ones aside, is an import, an export or the like on its own
    /// side; or the file is a lockfile. `false` when unsure, e.g. for a
    /// language with no grammar here.
    pub fn is_plumbing(&self, file: usize, hunk: usize) -> bool {
        if self.files[file].looks_generated() {
            return true;
        }
        let mut changed = false;
        for line in &self.files[file].hunks[hunk].lines {
            if !matches!(line.kind, LineKind::Added | LineKind::Removed)
                || line.content.trim().is_empty()
            {
                continue;
            }
            if self.line_is_plumbing(file, line) != Some(true) {
                return false;
            }
            changed = true;
        }
        changed
    }

    /// Whether a diff line is plumbing, on the side it's on (the new side
    /// for context). `None` when that side's text or grammar isn't here.
    fn line_is_plumbing(&self, file: usize, line: &DiffLine) -> Option<bool> {
        let f = &self.files[file];
        let sides = self.plumbing.get(file)?;
        let sources = &self.sources[file];
        let (side, no) = match line.kind {
            LineKind::Removed => (Side::Old, line.old_no?),
            LineKind::Added | LineKind::Context => (Side::New, line.new_no?),
            LineKind::NoNewline => return None,
        };
        let (source, path) = match side {
            Side::Old => (sources.old.as_ref(), f.old_path.as_deref()),
            Side::New => (sources.new.as_ref(), f.new_path.as_deref()),
        };
        let source = source?;
        let lines = sides[side as usize]
            .get_or_init(|| plumbing::lines(path.unwrap_or(f.path()), source))
            .as_deref()?;
        lines.get((no as usize).checked_sub(1)?).copied()
    }

    /// In a hunk that also changes code, the runs of lines that only change
    /// plumbing, as ranges of the hunk's lines: each starts and ends on a
    /// changed line, and holds nothing but plumbing, changed or not, and
    /// blank lines. Empty for a hunk that's all plumbing, which folds whole.
    pub fn plumbing_runs(&self, file: usize, hunk: usize) -> Vec<Range<usize>> {
        if self.is_plumbing(file, hunk) {
            return Vec::new();
        }
        let lines = &self.files[file].hunks[hunk].lines;
        let changed = |l: &DiffLine| matches!(l.kind, LineKind::Added | LineKind::Removed);
        let mut runs = Vec::new();
        // The run being built: where it starts, and its last changed line.
        let mut run: Option<(usize, usize)> = None;
        for (i, line) in lines.iter().enumerate() {
            let blank = line.content.trim().is_empty() && line.kind != LineKind::NoNewline;
            let fits = blank || self.line_is_plumbing(file, line) == Some(true);
            if !fits {
                runs.extend(run.take().map(|(start, last)| start..last + 1));
                continue;
            }
            if changed(line) && !blank {
                run = Some(run.map_or((i, i), |(start, _)| (start, i)));
            }
        }
        runs.extend(run.map(|(start, last)| start..last + 1));
        runs
    }

    /// Whether a file has hunks and they're all plumbing.
    pub fn is_plumbing_file(&self, file: usize) -> bool {
        let hunks = self.files[file].hunks.len();
        hunks > 0 && (0..hunks).all(|h| self.is_plumbing(file, h))
    }

    /// What a hunk is in: the innermost definition around its first changed
    /// line, or failing that the context git put in its `@@` header.
    pub fn hunk_scope(&self, file: usize, hunk: usize) -> Option<String> {
        let h = &self.files[file].hunks[hunk];
        let first = h
            .lines
            .iter()
            .position(|l| matches!(l.kind, LineKind::Added | LineKind::Removed))
            .unwrap_or(0);
        if self
            .sources
            .get(file)
            .is_some_and(|s| s.new.is_some() || s.old.is_some())
        {
            return (!h.lines.is_empty())
                .then(|| self.scopes(file, hunk, first).pop().map(|s| s.label))
                .flatten();
        }
        let context = h
            .header
            .rsplit_once("@@")
            .map(|(_, rest)| rest.trim())
            .unwrap_or("");
        (!context.is_empty()).then(|| context.to_string())
    }

    /// Builds a diff out of sections, each with its own files, in order.
    pub fn sectioned(parts: Vec<(String, String, Vec<FileDiff>)>) -> Self {
        let mut files = Vec::new();
        let mut sections = Vec::new();
        for (title, rationale, part) in parts {
            let start = files.len();
            files.extend(part);
            sections.push(Section {
                title,
                rationale,
                files: start..files.len(),
                span: None,
            });
        }
        Diff {
            sections,
            ..Diff::new(files)
        }
    }
}

/// Identifies a hunk by what it changes rather than where it sits, so it stays
/// the same across rebases and unrelated edits, and changes when the hunk does.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HunkId(String);

impl HunkId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// FNV-1a over the path and the changed lines. Context lines are left out so
/// edits next to a hunk don't reset its review.
fn content_hash(path: &str, hunk: &Hunk) -> u64 {
    let changed = hunk.lines.iter().filter(|l| l.kind != LineKind::Context);
    let mut bytes: Vec<u8> = path.bytes().chain([0]).collect();
    for line in changed {
        let marker = match line.kind {
            LineKind::Added => b'+',
            LineKind::Removed => b'-',
            _ => b'\\',
        };
        bytes.push(marker);
        bytes.extend(line.content.bytes());
        bytes.push(b'\n');
    }
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &b| {
        (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileStatus {
    Added,
    Deleted,
    Modified,
    Renamed,
    Copied,
    Other,
}

impl FileStatus {
    pub fn label(self) -> &'static str {
        match self {
            FileStatus::Added => "A",
            FileStatus::Deleted => "D",
            FileStatus::Modified => "M",
            FileStatus::Renamed => "R",
            FileStatus::Copied => "C",
            FileStatus::Other => "?",
        }
    }
}

#[derive(Debug, Clone)]
pub struct FileDiff {
    pub old_path: Option<String>,
    pub new_path: Option<String>,
    pub status: FileStatus,
    pub is_binary: bool,
    pub hunks: Vec<Hunk>,
}

/// File names that are machine-written and rarely worth reading line by line.
const GENERATED_FILES: &[&str] = &[
    "Cargo.lock",
    "package-lock.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "bun.lock",
    "poetry.lock",
    "uv.lock",
    "Gemfile.lock",
    "composer.lock",
    "go.sum",
    "flake.lock",
];

impl FileDiff {
    /// The path the file has after the change, or before it for deletions.
    pub fn path(&self) -> &str {
        self.new_path
            .as_deref()
            .or(self.old_path.as_deref())
            .unwrap_or("")
    }

    pub fn looks_generated(&self) -> bool {
        let name = self.path().rsplit('/').next().unwrap_or("");
        GENERATED_FILES.contains(&name) || name.ends_with(".min.js") || name.ends_with(".min.css")
    }

    /// Number of added and removed lines.
    pub fn stats(&self) -> (usize, usize) {
        let lines = self.hunks.iter().flat_map(|h| &h.lines);
        lines.fold((0, 0), |(added, removed), line| match line.kind {
            LineKind::Added => (added + 1, removed),
            LineKind::Removed => (added, removed + 1),
            _ => (added, removed),
        })
    }

    pub fn line_count(&self) -> usize {
        self.hunks.iter().map(|h| h.lines.len()).sum()
    }

    pub fn display_path(&self) -> String {
        match (&self.old_path, &self.new_path) {
            (Some(old), Some(new)) if old != new => format!("{old} → {new}"),
            (_, Some(path)) | (Some(path), None) => path.clone(),
            (None, None) => "<unknown>".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Hunk {
    /// Assigned by [`Diff::new`].
    pub id: HunkId,
    /// The full `@@ -a,b +c,d @@ context` line.
    pub header: String,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineKind {
    Context,
    Added,
    Removed,
    /// `\ No newline at end of file` markers.
    NoNewline,
}

#[derive(Debug, Clone)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old_no: Option<u32>,
    pub new_no: Option<u32>,
    pub content: String,
}

/// A small file whose one hunk drops two imports, adds one and changes a
/// function: lines 3 to 7 of the hunk are plumbing, the rest is code.
#[cfg(test)]
pub fn mixed_diff() -> Diff {
    let old = "//! Doc.\n\nuse a::B;\nuse c::D;\nuse e::F;\n\nuse g::H;\nuse i::J;\n\nfn f() {\n    1\n}\n";
    let new =
        "//! Doc.\n\nuse a::B;\nuse e::F;\n\nuse k::L;\nuse i::J;\n\nfn f(l: L) {\n    2\n}\n";
    let line = |kind, old_no: Option<u32>, new_no: Option<u32>, content: &str| DiffLine {
        kind,
        old_no,
        new_no,
        content: content.to_string(),
    };
    use LineKind::{Added as A, Context as C, Removed as R};
    let lines = vec![
        line(C, Some(1), Some(1), "//! Doc."),
        line(C, Some(2), Some(2), ""),
        line(C, Some(3), Some(3), "use a::B;"),
        line(R, Some(4), None, "use c::D;"),
        line(C, Some(5), Some(4), "use e::F;"),
        line(C, Some(6), Some(5), ""),
        line(R, Some(7), None, "use g::H;"),
        line(A, None, Some(6), "use k::L;"),
        line(C, Some(8), Some(7), "use i::J;"),
        line(C, Some(9), Some(8), ""),
        line(R, Some(10), None, "fn f() {"),
        line(R, Some(11), None, "    1"),
        line(A, None, Some(9), "fn f(l: L) {"),
        line(A, None, Some(10), "    2"),
        line(C, Some(12), Some(11), "}"),
    ];
    let hunk = Hunk {
        id: HunkId::default(),
        header: "@@ -1,12 +1,11 @@".into(),
        old_start: 1,
        old_lines: 12,
        new_start: 1,
        new_lines: 11,
        lines,
    };
    let file = FileDiff {
        old_path: Some("a.rs".into()),
        new_path: Some("a.rs".into()),
        status: FileStatus::Modified,
        is_binary: false,
        hunks: vec![hunk],
    };
    let source = |text: &str| {
        Some(Arc::new(
            text.lines().map(str::to_string).collect::<Vec<_>>(),
        ))
    };
    Diff::new(vec![file]).with_sources(vec![Sources {
        old: source(old),
        new: source(new),
    }])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(kind: LineKind, no: u32, content: &str) -> DiffLine {
        DiffLine {
            kind,
            old_no: Some(no),
            new_no: Some(no),
            content: content.to_string(),
        }
    }

    fn hunk(start: u32, lines: Vec<DiffLine>) -> Hunk {
        Hunk {
            id: HunkId::default(),
            header: String::new(),
            old_start: start,
            old_lines: 0,
            new_start: start,
            new_lines: 0,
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

    fn ids(diff: &Diff) -> Vec<&HunkId> {
        diff.files
            .iter()
            .flat_map(|f| &f.hunks)
            .map(|h| &h.id)
            .collect()
    }

    #[test]
    fn hunk_ids_ignore_position_and_context() {
        let a = Diff::new(vec![file(
            "a.rs",
            vec![hunk(
                1,
                vec![
                    line(LineKind::Context, 1, "ctx"),
                    line(LineKind::Added, 2, "x"),
                ],
            )],
        )]);
        let moved = Diff::new(vec![file(
            "a.rs",
            vec![hunk(
                90,
                vec![
                    line(LineKind::Context, 90, "other"),
                    line(LineKind::Added, 91, "x"),
                ],
            )],
        )]);
        assert_eq!(ids(&a), ids(&moved));
        assert_eq!(ids(&a)[0].0.len(), 16);
    }

    #[test]
    fn hunk_ids_depend_on_path_and_changes() {
        let make = |path: &str, kind, content: &str| {
            Diff::new(vec![file(
                path,
                vec![hunk(1, vec![line(kind, 1, content)])],
            )])
        };
        let base = make("a.rs", LineKind::Added, "x");
        assert_ne!(ids(&base), ids(&make("b.rs", LineKind::Added, "x")));
        assert_ne!(ids(&base), ids(&make("a.rs", LineKind::Removed, "x")));
        assert_ne!(ids(&base), ids(&make("a.rs", LineKind::Added, "y")));
    }

    #[test]
    fn a_path_repeated_across_sections_keeps_ids_distinct() {
        let same = || file("a.rs", vec![hunk(1, vec![line(LineKind::Added, 1, "x")])]);
        let diff = Diff::sectioned(vec![
            ("one".into(), String::new(), vec![same()]),
            (
                "two".into(),
                String::new(),
                vec![same(), file("b.rs", Vec::new())],
            ),
        ]);
        let ids = ids(&diff);
        assert_ne!(ids[0], ids[1]);
        assert_eq!(diff.sections[1].files, 1..3);
    }

    #[test]
    fn forgets_the_outlines_of_one_language() {
        let source = || {
            Some(Arc::new(vec![
                "fn a() {".to_string(),
                "    1".into(),
                "}".into(),
            ]))
        };
        let rust = file(
            "a.rs",
            vec![hunk(2, vec![line(LineKind::Added, 2, "    1")])],
        );
        let mut diff = Diff::new(vec![rust, file("b.py", Vec::new())]).with_sources(vec![
            Sources {
                old: source(),
                new: source(),
            },
            Sources {
                old: None,
                new: source(),
            },
        ]);
        diff.scopes_at(0, Side::New, 2);
        diff.scopes_at(1, Side::New, 2);
        let parsed = |diff: &Diff| {
            diff.outlines
                .iter()
                .map(|s| s[Side::New as usize].get().is_some())
                .collect::<Vec<_>>()
        };
        assert_eq!(parsed(&diff), [true, true]);
        diff.forget_outlines("rust");
        assert_eq!(parsed(&diff), [false, true]);
        assert_eq!(diff.scopes_at(0, Side::New, 2)[0].label, "fn a()");
    }

    #[test]
    fn a_diff_loaded_again_keeps_what_was_parsed_for_unchanged_files() {
        let source = |body: &str| {
            Some(Arc::new(vec![
                "fn a() {".to_string(),
                body.to_string(),
                "}".into(),
            ]))
        };
        let load = |edited: &str| {
            let files = vec![
                file(
                    "new.rs",
                    vec![hunk(1, vec![line(LineKind::Added, 1, "fn n() {}")])],
                ),
                file(
                    "a.rs",
                    vec![hunk(2, vec![line(LineKind::Added, 2, "    1")])],
                ),
                file(
                    "b.rs",
                    vec![hunk(2, vec![line(LineKind::Added, 2, edited)])],
                ),
            ];
            let sources = vec![
                Sources {
                    old: None,
                    new: source(""),
                },
                Sources {
                    old: None,
                    new: source("    1"),
                },
                Sources {
                    old: None,
                    new: source(edited),
                },
            ];
            Diff::new(files).with_sources(sources)
        };
        let mut old = load("    2");
        old.files.remove(0);
        old.sources.remove(0);
        old.outlines.remove(0);
        old.plumbing.remove(0);
        old.scopes_at(0, Side::New, 2);
        old.scopes_at(1, Side::New, 2);

        // A file came in ahead of them, and b.rs changed.
        let mut new = load("    3");
        assert_eq!(new.carry_over(&old), [None, Some(0), None]);
        let parsed: Vec<_> = new
            .outlines
            .iter()
            .map(|s| s[Side::New as usize].get().is_some())
            .collect();
        assert_eq!(parsed, [false, true, false]);
    }

    #[test]
    fn identical_hunks_in_a_file_get_distinct_ids() {
        let same = || hunk(1, vec![line(LineKind::Added, 1, "x")]);
        let diff = Diff::new(vec![file("a.rs", vec![same(), same()])]);
        let ids = ids(&diff);
        assert_ne!(ids[0], ids[1]);
        assert!(ids[1].0.ends_with("-2"));
    }

    #[test]
    fn plumbing_runs_in_a_hunk_that_also_changes_code() {
        let diff = mixed_diff();
        assert!(!diff.is_plumbing(0, 0));
        // From the first changed import to the last, through the unchanged
        // ones and blank lines between; not the context around them.
        let runs = diff.plumbing_runs(0, 0);
        assert_eq!((runs.len(), runs[0].clone()), (1, 3..8));
    }

    #[test]
    fn plumbing_hunks_change_only_imports() {
        let lines = |text: &str| {
            Some(Arc::new(
                text.lines().map(str::to_string).collect::<Vec<_>>(),
            ))
        };
        let old = "use a::B;\nuse c::D;\n\nfn f() {}\n";
        let new = "use a::B;\nuse e::F;\n\nfn f() { 1 }\n";
        let imports = hunk(
            2,
            vec![
                DiffLine {
                    kind: LineKind::Removed,
                    old_no: Some(2),
                    new_no: None,
                    content: "use c::D;".into(),
                },
                DiffLine {
                    kind: LineKind::Added,
                    old_no: None,
                    new_no: Some(2),
                    content: "use e::F;".into(),
                },
                DiffLine {
                    kind: LineKind::Context,
                    old_no: Some(3),
                    new_no: Some(3),
                    content: String::new(),
                },
            ],
        );
        let code = hunk(
            4,
            vec![
                DiffLine {
                    kind: LineKind::Removed,
                    old_no: Some(4),
                    new_no: None,
                    content: "fn f() {}".into(),
                },
                DiffLine {
                    kind: LineKind::Added,
                    old_no: None,
                    new_no: Some(4),
                    content: "fn f() { 1 }".into(),
                },
            ],
        );
        let blank = hunk(
            3,
            vec![DiffLine {
                kind: LineKind::Added,
                old_no: None,
                new_no: Some(3),
                content: String::new(),
            }],
        );
        let diff = Diff::new(vec![
            file("a.rs", vec![imports.clone(), code]),
            file("b.rs", vec![imports.clone()]),
            file("Cargo.lock", vec![blank.clone()]),
            file("c.md", vec![imports]),
            file("d.rs", vec![blank]),
        ])
        .with_sources(vec![
            Sources {
                old: lines(old),
                new: lines(new),
            },
            Sources {
                old: lines(old),
                new: lines(new),
            },
            Sources::default(),
            Sources {
                old: lines(old),
                new: lines(new),
            },
            Sources {
                old: lines(old),
                new: lines(new),
            },
        ]);
        assert!(diff.is_plumbing(0, 0) && !diff.is_plumbing(0, 1));
        assert!(!diff.is_plumbing_file(0) && diff.is_plumbing_file(1));
        // Lockfiles are plumbing whatever they say.
        assert!(diff.is_plumbing_file(2));
        // No grammar, no guess; and only blank lines are no change at all.
        assert!(!diff.is_plumbing(3, 0) && !diff.is_plumbing(4, 0));
    }
}
