//! The walkthrough's code side: the pieces a slide shows, one after another
//! in a single column like the review's files, each under its own header.
//! Highlighted lines get a bar at the left and the rest of their piece is
//! dimmed.

use ratatui::{
    style::{Modifier, Style, Stylize},
    text::{Line, Span},
};

use super::super::{diff_line_in, hanging_in, status_style};
use crate::app::{App, Row, Shown};
use crate::diff::LineKind;
use crate::highlight::{Highlighter, Segment};
use crate::theme::Palette;
use crate::walkthrough::FileSide;

/// A drawn line of the code pane: the diff row it shows, for marking what
/// was seen; the hunk it belongs to, for `Enter`; and whether it's
/// highlighted, to scroll to.
pub(super) struct CodeLine {
    pub row: Option<Row>,
    pub hunk: Option<(usize, usize)>,
    pub highlight: bool,
    pub line: Line<'static>,
}

impl CodeLine {
    pub(super) fn plain(line: Line<'static>, hunk: Option<(usize, usize)>) -> Self {
        CodeLine {
            row: None,
            hunk,
            highlight: false,
            line,
        }
    }
}

/// The bar that marks highlighted lines, or the blank column in its place.
fn mark(highlighted: bool, p: &Palette) -> Span<'static> {
    if highlighted {
        Span::styled("▍", Style::new().fg(p.magenta))
    } else {
        Span::raw(" ")
    }
}

/// `line` with the highlight column in front, dimmed when its piece
/// points elsewhere.
fn marked(mut line: Line<'static>, highlighted: bool, dimmed: bool, p: &Palette) -> Line<'static> {
    if dimmed {
        line = line.patch_style(Style::new().fg(p.muted));
    }
    line.spans.insert(0, mark(highlighted, p));
    line
}

/// The slide's code: each piece under a header, a blank line between them.
pub(super) fn code_lines(
    app: &App,
    code: &[Shown],
    width: usize,
    highlighter: &mut Highlighter,
) -> Vec<CodeLine> {
    let p = app.palette;
    let mut out = Vec::new();
    let mut last_file = None;
    for shown in code {
        let at = shown.hunk();
        if !out.is_empty() {
            out.push(CodeLine::plain(Line::default(), at));
        }
        match shown {
            Shown::Hunk {
                file,
                hunk,
                lines,
                highlight,
                caption,
            } => {
                if last_file != Some(*file) {
                    out.push(CodeLine::plain(file_header(app, *file), at));
                    last_file = Some(*file);
                }
                if let Some(caption) = caption {
                    out.push(CodeLine::plain(caption_line(caption, &p), at));
                }
                hunk_lines(
                    app,
                    (*file, *hunk),
                    lines,
                    highlight,
                    width,
                    highlighter,
                    &mut out,
                );
            }
            Shown::File {
                path,
                file,
                side,
                from,
                text,
                highlight,
                caption,
            } => {
                last_file = None;
                out.push(CodeLine::plain(
                    excerpt_header(app, path, *file, *side, *from, text.len()),
                    None,
                ));
                if let Some(caption) = caption {
                    out.push(CodeLine::plain(caption_line(caption, &p), None));
                }
                let changed = changed_lines(app, *file, *side);
                let tag = path.rsplit_once('.').map_or("", |(_, ext)| ext);
                let segments = highlighter.snippet(tag, text);
                let w = (*from as usize + text.len()).to_string().len();
                for (i, content) in text.iter().enumerate() {
                    let no = *from + i as u32;
                    let lit = highlight.iter().any(|r| r.contains(no));
                    let dimmed = !highlight.is_empty() && !lit;
                    let bar = match changed.iter().find(|(n, _)| *n == no) {
                        Some((_, kind)) => Span::styled(
                            "▌",
                            Style::new().fg(if *kind == LineKind::Added {
                                p.green
                            } else {
                                p.red
                            }),
                        ),
                        None => Span::raw(" "),
                    };
                    let gutter = vec![
                        Span::raw(format!(" {no:>w$} ")).dim(),
                        bar.clone(),
                        Span::raw(" "),
                    ];
                    let hang = vec![Span::raw(" ".repeat(w + 2)), bar, Span::raw(" ")];
                    let spans = spans_of(segments.get(i), content);
                    for line in hanging_in(width.saturating_sub(1), gutter, hang, spans) {
                        out.push(CodeLine {
                            row: None,
                            hunk: None,
                            highlight: lit,
                            line: marked(line, lit, dimmed, &p),
                        });
                    }
                }
            }
            Shown::Snippet {
                language,
                code,
                caption,
            } => {
                last_file = None;
                let mut header = vec![
                    Span::raw(" "),
                    Span::styled(" illustrative ", Style::new().fg(p.muted).reversed()),
                ];
                if let Some(caption) = caption {
                    header.push(Span::raw(" "));
                    header.push(Span::styled(caption.clone(), Style::new().italic()));
                }
                out.push(CodeLine::plain(Line::from(header), None));
                let segments = highlighter.snippet(language.as_deref().unwrap_or(""), code);
                for (i, content) in code.iter().enumerate() {
                    let gutter = vec![Span::styled("  │ ", Style::new().fg(p.muted))];
                    let spans = spans_of(segments.get(i), content);
                    for line in hanging_in(width, gutter.clone(), gutter, spans) {
                        out.push(CodeLine::plain(line, None));
                    }
                }
            }
        }
    }
    if out.is_empty() {
        out.push(CodeLine::plain(
            Line::from(" No code on this slide.").dim(),
            None,
        ));
    }
    out
}

/// A changed file's status and path, as the review shows them.
fn file_header(app: &App, file: usize) -> Line<'static> {
    let p = app.palette;
    let f = &app.diff.files[file];
    Line::from(vec![
        Span::raw(" "),
        Span::styled(
            format!(" {} ", f.status.label()),
            status_style(f.status, &p).reversed(),
        ),
        Span::raw(" "),
        Span::styled(
            f.display_path(),
            Style::new().bold().add_modifier(Modifier::UNDERLINED),
        ),
    ])
}

/// A file excerpt's path, which lines, and from which end of the change.
fn excerpt_header(
    app: &App,
    path: &str,
    file: Option<usize>,
    side: FileSide,
    from: u32,
    len: usize,
) -> Line<'static> {
    let p = app.palette;
    let to = from + len.saturating_sub(1) as u32;
    let mut spans = vec![Span::raw(" ")];
    if let Some(file) = file {
        let f = &app.diff.files[file];
        spans.push(Span::styled(
            format!(" {} ", f.status.label()),
            status_style(f.status, &p).reversed(),
        ));
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled(
        path.to_string(),
        Style::new().bold().add_modifier(Modifier::UNDERLINED),
    ));
    let mut details = format!("  lines {from}–{to}");
    if side == FileSide::Old {
        details += " · before the change";
    } else if file.is_none() && !app.is_tour() {
        details += " · unchanged";
    }
    spans.push(Span::raw(details).dim());
    Line::from(spans)
}

fn caption_line(caption: &str, p: &Palette) -> Line<'static> {
    Line::from(vec![
        Span::raw("  "),
        Span::styled(caption.to_string(), Style::new().fg(p.magenta).italic()),
    ])
}

/// The lines of a changed file the diff adds (on its new side) or removes
/// (on its old one), by number.
fn changed_lines(app: &App, file: Option<usize>, side: FileSide) -> Vec<(u32, LineKind)> {
    let Some(file) = file else {
        return Vec::new();
    };
    app.diff.files[file]
        .hunks
        .iter()
        .flat_map(|h| &h.lines)
        .filter_map(|l| match (side, l.kind) {
            (FileSide::New, LineKind::Added) => l.new_no.map(|n| (n, l.kind)),
            (FileSide::Old, LineKind::Removed) => l.old_no.map(|n| (n, l.kind)),
            _ => None,
        })
        .collect()
}

/// A line's highlighted segments as spans, or the plain text without them.
fn spans_of(segments: Option<&Vec<Segment>>, content: &str) -> Vec<Span<'static>> {
    match segments {
        Some(segments) if !segments.is_empty() => segments
            .iter()
            .map(|(style, text)| Span::styled(text.replace('\t', "    "), *style))
            .collect(),
        _ => vec![Span::raw(content.replace('\t', "    "))],
    }
}

/// A hunk's header and the lines it shows, with `⋯` where it skips some.
fn hunk_lines(
    app: &App,
    (file, hunk): (usize, usize),
    lines: &[usize],
    highlight: &[usize],
    width: usize,
    highlighter: &mut Highlighter,
    out: &mut Vec<CodeLine>,
) {
    let p = app.palette;
    let at = Some((file, hunk));
    let h = app.hunk(file, hunk);
    let ranges = match h.header.match_indices("@@").nth(1) {
        Some((i, _)) => h.header[..i + 2].to_string(),
        None => h.header.clone(),
    };
    let mut header = vec![
        Span::raw(if app.is_reviewed(file, hunk) {
            " ✓ "
        } else {
            "   "
        }),
        Span::styled(ranges, Style::new().fg(p.cyan)),
    ];
    if let Some(scope) = app.diff.hunk_scope(file, hunk) {
        header.push(Span::raw(" "));
        header.push(Span::styled(scope, Style::new().bold()));
    }
    if lines.len() < h.lines.len() {
        header.push(Span::raw(format!("  {} of {} lines", lines.len(), h.lines.len())).dim());
    }
    out.push(CodeLine::plain(Line::from(header), at));
    let mut previous: Option<usize> = None;
    for &line in lines {
        if previous.is_some_and(|prev| prev + 1 != line) {
            out.push(CodeLine::plain(
                Line::from(Span::styled(
                    format!("{:>w$}⋯", "", w = app.code_column() - 1),
                    Style::new().fg(p.muted),
                )),
                at,
            ));
        }
        previous = Some(line);
        let lit = highlight.contains(&line);
        let dimmed = !highlight.is_empty() && !lit;
        let row = Row::Line { file, hunk, line };
        for drawn in diff_line_in(
            app,
            highlighter,
            file,
            hunk,
            line,
            None,
            width.saturating_sub(1),
        ) {
            out.push(CodeLine {
                row: Some(row),
                hunk: at,
                highlight: lit,
                line: marked(drawn, lit, dimmed, &p),
            });
        }
    }
}

/// How much code the slide shows: `12 lines · src/a.rs`, or across how
/// many files.
pub(super) fn lines_label(app: &App, code: &[Shown]) -> String {
    let mut lines = 0;
    let mut paths: Vec<String> = Vec::new();
    for shown in code {
        let path = match shown {
            Shown::Hunk { file, lines: l, .. } => {
                lines += l.len();
                app.diff.files[*file].display_path()
            }
            Shown::File { path, text, .. } => {
                lines += text.len();
                path.clone()
            }
            Shown::Snippet { code, .. } => {
                lines += code.len();
                continue;
            }
        };
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    let place = match paths.as_slice() {
        [] => String::new(),
        [path] => format!(" · {path}"),
        paths => format!(" · {} files", paths.len()),
    };
    format!("{lines} line{}{place}", if lines == 1 { "" } else { "s" })
}
