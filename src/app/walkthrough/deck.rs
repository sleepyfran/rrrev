//! Laying a walkthrough out as slides on the diff: an overview, its steps
//! with the pieces each shows, and what it left out.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

use super::super::App;
use super::super::layers::layer_title_of;
use crate::diff::{HunkId, LineKind};
use crate::walkthrough::{
    FileSide, Lines, Piece, SavedWalkthrough, Scope, highlighted_lines, hunk_lines,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlideKind {
    /// What the change does, and the steps ahead.
    Overview,
    Step,
    /// The plumbing left out, and anything the AI didn't place.
    LeftOut,
}

/// Something a slide shows on its code side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// Some lines of a hunk.
    Hunk {
        file: usize,
        hunk: usize,
        /// Indices into the hunk's lines, in order.
        lines: Vec<usize>,
        /// The ones to point at, if any.
        highlight: Vec<usize>,
        caption: Option<String>,
    },
    /// Lines of a file, from line `from` on.
    File {
        path: String,
        /// The file in the diff, when it's changed, to mark what changed.
        file: Option<usize>,
        side: FileSide,
        from: u32,
        text: Vec<String>,
        highlight: Vec<Lines>,
        caption: Option<String>,
    },
    /// Code the AI wrote to make a point.
    Snippet {
        language: Option<String>,
        code: Vec<String>,
        caption: Option<String>,
    },
}

impl Shown {
    /// The hunk it shows, if it's one.
    pub fn hunk(&self) -> Option<(usize, usize)> {
        match self {
            Shown::Hunk { file, hunk, .. } => Some((*file, *hunk)),
            _ => None,
        }
    }
}

/// A file on the overview: which steps show it, and how many of its hunks
/// are plumbing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeckFile {
    pub file: usize,
    /// 1-based slide numbers, as the deck counts them.
    pub slides: Vec<usize>,
    pub plumbing: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeckSlide {
    pub kind: SlideKind,
    pub title: String,
    /// Where the step sits: the group the AI gave it, or else the
    /// architecture layers of the code it shows.
    pub groups: Vec<String>,
    /// Markdown.
    pub body: String,
    pub code: Vec<Shown>,
    /// What the overview lists on its code side.
    pub files: Vec<DeckFile>,
    /// What `r` marks: the hunks shown, and on the last slide the plumbing too.
    pub hunks: Vec<(usize, usize)>,
}

/// The walkthrough on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deck {
    /// What it covers, to remember the slide by.
    pub scope: Scope,
    pub slides: Vec<DeckSlide>,
    pub slide: usize,
    /// Every step's groups, in the order the steps reach them.
    pub rail: Vec<String>,
    /// First line shown of the code, and of the explanation.
    pub code_scroll: usize,
    pub text_scroll: usize,
    /// Set by the UI: how tall the code pane is, and the hunk at its top.
    pub code_height: usize,
    pub code_top: Option<(usize, usize)>,
    /// Set on a new slide, for the UI to scroll the code to its first
    /// highlighted line.
    pub to_highlight: bool,
}

impl Deck {
    pub fn current(&self) -> &DeckSlide {
        &self.slides[self.slide]
    }

    pub(super) fn go(&mut self, slide: usize) {
        let slide = slide.min(self.slides.len() - 1);
        if slide != self.slide {
            self.slide = slide;
            self.code_scroll = 0;
            self.text_scroll = 0;
            self.code_top = None;
            self.to_highlight = true;
        }
    }
}

/// Lays `saved` out on the diff as slides: an overview, its steps, and
/// what it left out of `files`. Steps whose code has all left the diff and
/// say nothing are dropped. A walkthrough of one part of the change leaves
/// the hunks it didn't mention alone.
pub(in crate::app) fn deck(saved: &SavedWalkthrough, app: &App, files: Range<usize>) -> Deck {
    let walkthrough = &saved.walkthrough;
    let focused = saved.scope.focus.is_some();
    let diff = &app.diff;
    let positions: HashMap<&HunkId, (usize, usize)> = files
        .clone()
        .flat_map(|f| {
            diff.files[f]
                .hunks
                .iter()
                .enumerate()
                .map(move |(h, hunk)| (&hunk.id, (f, h)))
        })
        .collect();
    let by_path: HashMap<&str, usize> = files.clone().map(|f| (diff.files[f].path(), f)).collect();

    let mut steps = Vec::new();
    for step in &walkthrough.steps {
        let mut code = Vec::new();
        for piece in &step.show {
            match piece {
                Piece::Hunk {
                    hunk: id,
                    from,
                    to,
                    highlight,
                    caption,
                } => {
                    let Some(&(file, hunk)) = positions.get(id) else {
                        continue;
                    };
                    let h = &diff.files[file].hunks[hunk];
                    code.push(Shown::Hunk {
                        file,
                        hunk,
                        lines: hunk_lines(h, *from, *to),
                        highlight: highlighted_lines(h, highlight),
                        caption: caption.clone(),
                    });
                }
                Piece::File {
                    path,
                    side,
                    from,
                    highlight,
                    caption,
                    text,
                    ..
                } => code.push(Shown::File {
                    path: path.clone(),
                    file: by_path.get(path.as_str()).copied(),
                    side: *side,
                    from: *from,
                    text: text.clone(),
                    highlight: highlight.clone(),
                    caption: caption.clone(),
                }),
                Piece::Snippet {
                    language,
                    code: text,
                    caption,
                } => code.push(Shown::Snippet {
                    language: language.clone(),
                    code: text.lines().map(str::to_string).collect(),
                    caption: caption.clone(),
                }),
                Piece::Unknown => {}
            }
        }
        if code.is_empty() && step.body.trim().is_empty() {
            continue;
        }
        let mut hunks: Vec<(usize, usize)> = code.iter().filter_map(Shown::hunk).collect();
        dedup_keeping_order(&mut hunks);
        let groups = match &step.group {
            Some(group) => vec![group.clone()],
            None => layers_of(app, &code),
        };
        steps.push(DeckSlide {
            kind: SlideKind::Step,
            title: step.title.clone(),
            groups,
            body: step.body.clone(),
            code,
            files: Vec::new(),
            hunks,
        });
    }

    let plumbing: Vec<(usize, usize)> = walkthrough
        .plumbing
        .iter()
        .filter_map(|id| positions.get(id).copied())
        .collect();
    let mentioned: HashSet<(usize, usize)> = steps
        .iter()
        .flat_map(|s| s.hunks.iter().copied())
        .chain(plumbing.iter().copied())
        .collect();
    let mut left: Vec<(usize, usize)> = positions
        .values()
        .copied()
        .filter(|p| !mentioned.contains(p))
        .collect();
    left.sort();
    // One part of the change leaves the rest alone, rather than calling it
    // unplaced.
    let outside = if focused {
        std::mem::take(&mut left).len()
    } else {
        0
    };

    // Which steps show each file, numbered as the deck counts slides: the
    // overview is 1.
    let mut by_file: BTreeMap<usize, DeckFile> = BTreeMap::new();
    let entry = |by_file: &mut BTreeMap<usize, DeckFile>, file| {
        by_file.entry(file).or_insert_with(|| DeckFile {
            file,
            slides: Vec::new(),
            plumbing: 0,
        });
    };
    for (i, step) in steps.iter().enumerate() {
        for &(file, _) in &step.hunks {
            entry(&mut by_file, file);
            let slides = &mut by_file.get_mut(&file).expect("just added").slides;
            if slides.last() != Some(&(i + 2)) {
                slides.push(i + 2);
            }
        }
    }
    for &(file, _) in plumbing.iter().chain(&left) {
        entry(&mut by_file, file);
    }
    for &(file, _) in &plumbing {
        if let Some(entry) = by_file.get_mut(&file) {
            entry.plumbing += 1;
        }
    }

    let mut overview = String::new();
    if !walkthrough.summary.is_empty() {
        overview += &walkthrough.summary;
        overview += "\n\n";
    }
    let grouped = steps.iter().any(|s| !s.groups.is_empty());
    let mut last_group: Option<String> = None;
    for (i, step) in steps.iter().enumerate() {
        if grouped {
            let group = step.groups.join(" · ");
            if last_group.as_ref() != Some(&group) {
                if !group.is_empty() {
                    overview += &format!("\n**{group}**\n\n");
                } else if last_group.is_some() {
                    overview += "\n";
                }
                last_group = Some(group);
            }
        }
        overview += &format!("{}. {}\n", i + 2, step.title.trim());
    }
    if !walkthrough.journeys.is_empty() {
        overview += "\n**Follow next**, from the tour menu:\n\n";
        for journey in &walkthrough.journeys {
            overview += &format!("- {}\n", journey.title.trim());
        }
    }
    // A tour has no change, so nothing about the rest of it.
    if outside > 0 && !app.is_tour() {
        overview += &format!(
            "\nOnly what's about it: {} of the change aren't part of it.\n",
            hunks(outside)
        );
    }
    match (plumbing.len(), left.len()) {
        (0, 0) => {}
        (p, l) => {
            let mut parts = Vec::new();
            if p > 0 {
                parts.push(format!("{} of plumbing", hunks(p)));
            }
            if l > 0 {
                parts.push(format!("{} it didn't place", hunks(l)));
            }
            overview += &format!(
                "\n{} left out: see the last slide.\n",
                capitalized(&parts.join(" and "))
            );
        }
    }

    let mut rail: Vec<String> = Vec::new();
    for group in steps.iter().flat_map(|s| &s.groups) {
        if !rail.contains(group) {
            rail.push(group.clone());
        }
    }

    let mut slides = vec![DeckSlide {
        kind: SlideKind::Overview,
        title: "Overview".to_string(),
        groups: Vec::new(),
        body: overview,
        code: Vec::new(),
        files: by_file.into_values().collect(),
        hunks: Vec::new(),
    }];
    slides.extend(steps);
    if !plumbing.is_empty() || !left.is_empty() {
        slides.push(left_out(app, &plumbing, &left));
    }
    Deck {
        scope: saved.scope.clone(),
        slides,
        slide: 0,
        rail,
        code_scroll: 0,
        text_scroll: 0,
        code_height: 0,
        code_top: None,
        to_highlight: true,
    }
}

/// The last slide: the plumbing, listed, and what the AI didn't place,
/// shown whole.
fn left_out(app: &App, plumbing: &[(usize, usize)], left: &[(usize, usize)]) -> DeckSlide {
    let diff = &app.diff;
    let describe = |&(file, hunk): &(usize, usize)| {
        let f = &diff.files[file];
        let h = &f.hunks[hunk];
        let count = |kind| h.lines.iter().filter(|l| l.kind == kind).count();
        let scope = diff
            .hunk_scope(file, hunk)
            .map_or(String::new(), |s| format!(" {s}"));
        format!(
            "- `{}:{}`{scope} (+{} −{})\n",
            f.path(),
            h.new_start,
            count(LineKind::Added),
            count(LineKind::Removed)
        )
    };
    let mut body = String::new();
    if !plumbing.is_empty() {
        body += "**Plumbing**, to take on trust:\n\n";
        body += &plumbing.iter().map(describe).collect::<String>();
    }
    if !left.is_empty() {
        if !body.is_empty() {
            body += "\n";
        }
        body += "**Not in the walkthrough**, shown here:\n\n";
        body += &left.iter().map(describe).collect::<String>();
    }
    body += "\nr marks all of it reviewed.";
    let mut hunks: Vec<(usize, usize)> = left.iter().chain(plumbing).copied().collect();
    dedup_keeping_order(&mut hunks);
    DeckSlide {
        kind: SlideKind::LeftOut,
        title: "Left out".to_string(),
        groups: Vec::new(),
        body,
        code: left
            .iter()
            .map(|&(file, hunk)| Shown::Hunk {
                file,
                hunk,
                lines: (0..diff.files[file].hunks[hunk].lines.len()).collect(),
                highlight: Vec::new(),
                caption: None,
            })
            .collect(),
        files: Vec::new(),
        hunks,
    }
}

/// The architecture layers of the code `shown`, in the order it shows them;
/// none without a `.rrrev/arch.toml`.
fn layers_of(app: &App, shown: &[Shown]) -> Vec<String> {
    let Some(project) = &app.arch_config else {
        return Vec::new();
    };
    let mut layers = Vec::new();
    for piece in shown {
        let path = match piece {
            Shown::Hunk { file, .. } => app.diff.files[*file].path(),
            Shown::File { path, .. } => path.as_str(),
            Shown::Snippet { .. } => continue,
        };
        if let Some(layer) = layer_title_of(project, path)
            && !layers.contains(&layer)
        {
            layers.push(layer);
        }
    }
    layers
}

pub(super) fn hunks(n: usize) -> String {
    format!("{n} hunk{}", if n == 1 { "" } else { "s" })
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map_or(String::new(), |c| c.to_uppercase().chain(chars).collect())
}

fn dedup_keeping_order(hunks: &mut Vec<(usize, usize)>) {
    let mut seen = HashSet::new();
    hunks.retain(|h| seen.insert(*h));
}
