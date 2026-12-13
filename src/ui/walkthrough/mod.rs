//! The walkthrough on screen: the slide's explanation on the left, the code
//! it shows on the right, or one above the other in a narrow terminal; and
//! the picker that starts one.

mod code;
mod menu;

pub(super) use menu::render_walkthrough_menu;

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use super::{clear, plumbing_badge, status_style, truncate_right};
use crate::app::{App, Deck, Row, SlideKind};
use crate::diff::LineKind;
use crate::highlight::Highlighter;
use crate::markdown;
use crate::text::wrap_words;
use crate::theme::Palette;
use code::{CodeLine, code_lines, lines_label};

/// From this wide the explanation sits beside the code; narrower, above it.
const SIDE_BY_SIDE_FROM: u16 = 100;

/// Draws the open walkthrough in `area`. Returns the diff rows it showed.
pub(super) fn render_walkthrough(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    highlighter: &mut Highlighter,
) -> Vec<Row> {
    let Some(deck) = &app.walkthrough else {
        return Vec::new();
    };
    let p = app.palette;
    let side_by_side = area.width >= SIDE_BY_SIDE_FROM;
    // A tour has no files to list, so a slide with no code is all text.
    let text_only = app.is_tour() && deck.current().code.is_empty();
    let [text_area, code_area] = if text_only {
        [area, Rect::default()]
    } else if side_by_side {
        let width = (area.width * 2 / 5).clamp(40, 80);
        Layout::horizontal([Constraint::Length(width), Constraint::Min(0)]).areas(area)
    } else {
        Layout::vertical([Constraint::Percentage(45), Constraint::Min(0)]).areas(area)
    };
    clear(frame, area, &p);

    // The explanation.
    let text_block = Block::new()
        .title(Span::styled(
            if app.is_tour() {
                " Tour "
            } else {
                " Walkthrough "
            },
            Style::new().fg(p.magenta).bold(),
        ))
        .title(Span::raw(format!("· {} ", truncate_right(&app.title, 40))).dim())
        .title_bottom(
            Line::from(if app.is_tour() {
                " h/l slides · j/k code · J/K text · Enter open file · q menu "
            } else {
                " h/l slides · j/k code · J/K text · r reviewed · Enter go there · q close "
            })
            .dim(),
        );
    let text_inner = text_block.inner(text_area);
    frame.render_widget(text_block, text_area);
    let text_inner = Rect {
        x: text_inner.x + 1,
        width: text_inner.width.saturating_sub(2),
        ..text_inner
    };
    let text = slide_text(app, deck, text_inner.width as usize, highlighter);
    let text_height = text_inner.height as usize;
    let text_scroll = deck.text_scroll.min(text.len().saturating_sub(text_height));
    let more_text = text.len() > text_scroll + text_height;
    frame.render_widget(
        Paragraph::new(text).scroll((text_scroll as u16, 0)),
        text_inner,
    );
    if more_text && text_inner.height > 0 {
        let hint = Rect {
            y: text_inner.bottom() - 1,
            height: 1,
            ..text_inner
        };
        frame.render_widget(
            Paragraph::new(Line::from(" ⋯ J for more ").dim().right_aligned()),
            hint,
        );
    }

    if text_only {
        return Vec::new();
    }

    // The code.
    let slide = deck.current();
    let code_block = Block::new()
        .borders(if side_by_side {
            Borders::LEFT
        } else {
            Borders::TOP
        })
        .border_style(Style::new().fg(p.muted))
        .title(Span::styled(
            match slide.kind {
                SlideKind::Overview => " Files ".to_string(),
                _ => format!(" Code · {} ", lines_label(app, &slide.code)),
            },
            Style::new().bold(),
        ));
    let code_inner = code_block.inner(code_area);
    frame.render_widget(code_block, code_area);
    let code_inner = Rect {
        x: code_inner.x + 1,
        width: code_inner.width.saturating_sub(1),
        ..code_inner
    };
    let width = code_inner.width as usize;
    let code = match slide.kind {
        SlideKind::Overview => overview_files(app, deck, width),
        SlideKind::Step | SlideKind::LeftOut => code_lines(app, &slide.code, width, highlighter),
    };
    let height = code_inner.height as usize;
    // A new slide starts on its first highlighted line, when that's
    // further down than the pane reaches.
    let mut code_scroll = deck.code_scroll;
    if deck.to_highlight
        && let Some(first) = code.iter().position(|l| l.highlight)
        && first + 2 > height
    {
        code_scroll = first.saturating_sub(2);
    }
    let code_scroll = code_scroll.min(code.len().saturating_sub(height));
    let shown = &code[code_scroll.min(code.len())..code.len().min(code_scroll + height)];
    let rows: Vec<Row> = shown.iter().filter_map(|l| l.row).collect();
    let code_top = shown.iter().find_map(|l| l.hunk);
    frame.render_widget(
        Paragraph::new(shown.iter().map(|l| l.line.clone()).collect::<Vec<_>>()),
        code_inner,
    );

    if let Some(deck) = &mut app.walkthrough {
        deck.text_scroll = text_scroll;
        deck.code_scroll = code_scroll;
        deck.code_height = height;
        deck.code_top = code_top;
        deck.to_highlight = false;
    }
    rows
}

/// The slide's position, title, how far its hunks are, and its explanation.
fn slide_text(
    app: &App,
    deck: &Deck,
    width: usize,
    highlighter: &mut Highlighter,
) -> Vec<Line<'static>> {
    let p = app.palette;
    let slide = deck.current();
    let mut lines = Vec::new();

    // Where it is in the deck, as dots when they fit.
    let count = deck.slides.len();
    let position = format!(" {}/{count}", deck.slide + 1);
    let mut dots: Vec<Span> = Vec::new();
    if count * 2 + position.len() <= width {
        for (i, s) in deck.slides.iter().enumerate() {
            let done = !s.hunks.is_empty() && s.hunks.iter().all(|&(f, h)| app.is_reviewed(f, h));
            let (mark, style) = match (i == deck.slide, done) {
                (true, _) => ("●", Style::new().fg(p.magenta)),
                (false, true) => ("●", Style::new().fg(p.green)),
                (false, false) => ("○", Style::new().fg(p.muted)),
            };
            dots.push(Span::styled(mark, style));
            dots.push(Span::raw(" "));
        }
    }
    dots.push(Span::raw(position.trim_start().to_string()).dim());
    lines.push(Line::from(dots));
    if !deck.rail.is_empty() {
        lines.push(rail(&deck.rail, &slide.groups, width, &p));
    }
    lines.push(Line::default());

    for text in wrap_words(slide.title.trim(), width) {
        lines.push(Line::from(Span::styled(
            text,
            Style::new().fg(p.magenta).bold(),
        )));
    }
    if !slide.hunks.is_empty() {
        let reviewed = slide
            .hunks
            .iter()
            .filter(|&&(f, h)| app.is_reviewed(f, h))
            .count();
        let total = slide.hunks.len();
        let plural = if total == 1 { "" } else { "s" };
        lines.push(if reviewed == total {
            Line::from(Span::styled(
                format!("✓ {total} hunk{plural} reviewed"),
                Style::new().fg(p.green),
            ))
        } else {
            Line::from(format!(
                "{reviewed} of {total} hunk{plural} reviewed · r marks them"
            ))
            .dim()
        });
    }
    lines.push(Line::default());

    lines.extend(markdown::render(
        &slide.body,
        width,
        &p,
        &mut |tag, source| highlighter.snippet(tag, source),
    ));
    lines
}

/// Where the slide sits among the groups its steps go through, like
/// `Screens › Hooks › Data`, its own lit. When they don't all fit, the
/// ones furthest from it give way to `…`.
fn rail(rail: &[String], current: &[String], width: usize, p: &Palette) -> Line<'static> {
    const SEP: &str = " › ";
    let lit = |name: &String| current.contains(name);
    let centre = rail.iter().position(lit).unwrap_or(0);
    let (mut start, mut end) = (0, rail.len());
    // Columns taken by the names from `start` to `end`, the separators
    // between them, and a `… › ` at each end cut off.
    let sep = SEP.chars().count();
    let len = |start: usize, end: usize| {
        let names: usize = rail[start..end].iter().map(|n| n.chars().count()).sum();
        let cut = usize::from(start > 0) + usize::from(end < rail.len());
        names + sep * (end - start - 1) + (sep + 1) * cut
    };
    while end - start > 1 && len(start, end) > width {
        if centre - start > end - 1 - centre {
            start += 1;
        } else {
            end -= 1;
        }
    }
    let mut spans = Vec::new();
    if start > 0 {
        spans.push(Span::styled(format!("…{SEP}"), Style::new().fg(p.muted)));
    }
    for (i, name) in rail[start..end].iter().enumerate() {
        if i > 0 {
            spans.push(Span::styled(SEP, Style::new().fg(p.muted)));
        }
        spans.push(if lit(name) {
            Span::styled(name.clone(), Style::new().fg(p.magenta).bold())
        } else {
            Span::styled(name.clone(), Style::new().fg(p.muted))
        });
    }
    if end < rail.len() {
        spans.push(Span::styled(format!("{SEP}…"), Style::new().fg(p.muted)));
    }
    Line::from(spans)
}

/// The overview's files: each with its changes, the slides that show it
/// and how much of it is plumbing.
fn overview_files(app: &App, deck: &Deck, width: usize) -> Vec<CodeLine> {
    let p = app.palette;
    let mut out = Vec::new();
    for entry in &deck.current().files {
        let f = &app.diff.files[entry.file];
        let count = |kind| {
            f.hunks
                .iter()
                .flat_map(|h| &h.lines)
                .filter(|l| l.kind == kind)
                .count()
        };
        let mut spans = vec![
            Span::styled(
                format!(" {} ", f.status.label()),
                status_style(f.status, &p).reversed(),
            ),
            Span::raw(" "),
            Span::styled(
                truncate_right(&f.display_path(), width.saturating_sub(5)),
                Style::new().bold(),
            ),
        ];
        let mut details = vec![
            Span::raw("    "),
            Span::styled(
                format!("+{}", count(LineKind::Added)),
                Style::new().fg(p.green),
            ),
            Span::raw(" "),
            Span::styled(
                format!("−{}", count(LineKind::Removed)),
                Style::new().fg(p.red),
            ),
        ];
        if !entry.slides.is_empty() {
            let slides: Vec<String> = entry.slides.iter().map(|s| s.to_string()).collect();
            let noun = if slides.len() == 1 { "slide" } else { "slides" };
            details.push(Span::raw(format!("  {noun} {}", slides.join(", "))).dim());
        }
        if entry.plumbing > 0 {
            details.push(Span::raw("  "));
            if entry.slides.is_empty() {
                details.push(plumbing_badge(&p));
            } else {
                details.push(Span::styled(
                    format!("{} plumbing", entry.plumbing),
                    Style::new().fg(p.magenta).italic(),
                ));
            }
        }
        if entry.slides.is_empty() && entry.plumbing == 0 {
            details.push(Span::raw("  not in the walkthrough").dim());
        }
        let first = (!f.hunks.is_empty()).then_some((entry.file, 0));
        out.push(CodeLine::plain(
            Line::from(std::mem::take(&mut spans)),
            first,
        ));
        out.push(CodeLine::plain(Line::from(details), first));
    }
    if out.is_empty() {
        out.push(CodeLine::plain(Line::from(" No files.").dim(), None));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::Animator;
    use crate::app::{Action, WalkthroughAction};
    use crate::appearance::Appearance;
    use crate::diff::{Diff, DiffLine, FileDiff, FileStatus, Hunk};
    use crate::review::ReviewState;
    use crate::theme::Theme;
    use crate::walkthrough::{FileSide, Lines, Piece, SavedWalkthrough, Scope, Step, Walkthrough};
    use ratatui::{Terminal, backend::TestBackend};

    fn file(path: &str, lines: &[&str]) -> FileDiff {
        FileDiff {
            old_path: Some(path.into()),
            new_path: Some(path.into()),
            status: FileStatus::Modified,
            is_binary: false,
            hunks: vec![Hunk {
                id: Default::default(),
                header: "@@ -1,0 +1,3 @@".into(),
                old_start: 1,
                old_lines: 0,
                new_start: 1,
                new_lines: lines.len() as u32,
                lines: lines
                    .iter()
                    .enumerate()
                    .map(|(i, content)| DiffLine {
                        kind: LineKind::Added,
                        old_no: None,
                        new_no: Some(i as u32 + 1),
                        content: content.to_string(),
                    })
                    .collect(),
            }],
        }
    }

    fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
        let mut highlighter = Highlighter::new(Theme::terminal(), Appearance::Dark);
        let mut anim = Animator::new(false);
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| super::super::render(frame, app, &mut highlighter, &mut anim, ""))
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    /// The review with `walkthrough` saved for the whole of `diff`.
    fn saved(diff: &Diff, walkthrough: Walkthrough) -> ReviewState {
        let mut review = ReviewState::default();
        review.save_walkthrough(SavedWalkthrough {
            scope: Scope::default(),
            hunks: diff
                .files
                .iter()
                .flat_map(|f| &f.hunks)
                .map(|h| h.id.clone())
                .collect(),
            walkthrough,
            slide: 0,
            seen: 0,
        });
        review
    }

    #[test]
    fn draws_the_explanation_beside_the_code() {
        let diff = Diff::new(vec![
            file(
                "src/core.rs",
                &["fn one() {}", "fn two() {}", "fn three() {}"],
            ),
            file("src/wire.rs", &["use core::one;"]),
        ]);
        let id = |f: usize| diff.files[f].hunks[0].id.clone();
        let review = saved(
            &diff,
            Walkthrough {
                summary: "Adds `one`.".into(),
                steps: vec![Step {
                    title: "The core".into(),
                    group: None,
                    body: "Where **it** starts.".into(),
                    show: vec![Piece::Hunk {
                        hunk: id(0),
                        from: Some(2),
                        to: Some(3),
                        highlight: Vec::new(),
                        caption: None,
                    }],
                }],
                plumbing: vec![id(1)],
                journeys: Vec::new(),
            },
        );
        let mut app = App::new("main..feat".into(), diff, review);
        app.update(Action::OpenWalkthrough);

        let shown = screen(&mut app, 120, 30).join("\n");
        assert!(shown.contains(" Walkthrough "));
        assert!(shown.contains("1/3"));
        assert!(shown.contains("2. The core"));
        assert!(shown.contains("slide 2"));
        assert!(shown.contains("WALKTHROUGH"));

        app.walkthrough_action(WalkthroughAction::Next(1));
        let rows = screen(&mut app, 120, 30);
        // Explanation on the left, code on the right, on the same rows.
        let row = rows.iter().find(|r| r.contains("The core")).unwrap();
        assert!(row.find("The core").unwrap() < 50);
        assert!(rows.iter().any(|r| r.contains("2 of 3 lines")));
        let two = rows.iter().find(|r| r.contains("fn two()")).unwrap();
        assert!(two.find("fn two()").unwrap() > 50);
        assert!(!rows.iter().any(|r| r.contains("fn one()")));
        // What was on screen counts as read.
        let stats = app.line_stats();
        assert_eq!(stats.read, 2);

        app.walkthrough_action(WalkthroughAction::Next(1));
        let shown = screen(&mut app, 120, 30).join("\n");
        assert!(shown.contains("Left out"));
        assert!(shown.contains("src/wire.rs:1"));

        // Too narrow to sit side by side: one above the other.
        app.walkthrough_action(WalkthroughAction::Prev(1));
        let rows = screen(&mut app, 80, 40);
        let title = rows.iter().position(|r| r.contains("The core")).unwrap();
        let code = rows.iter().position(|r| r.contains("fn two()")).unwrap();
        assert!(title < code);
    }

    #[test]
    fn draws_pieces_one_after_another_with_highlights_and_the_rail() {
        let lines: Vec<String> = (1..=40).map(|i| format!("line_{i}();")).collect();
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let diff = Diff::new(vec![file("src/screen.rs", &lines)]);
        let hunk = diff.files[0].hunks[0].id.clone();
        let step = |title: &str, group: &str, show| Step {
            title: title.into(),
            group: Some(group.into()),
            body: "Why.".into(),
            show,
        };
        let review = saved(
            &diff,
            Walkthrough {
                summary: String::new(),
                steps: vec![
                    step(
                        "Screen",
                        "Screens",
                        vec![
                            Piece::Hunk {
                                hunk,
                                from: None,
                                to: None,
                                highlight: vec![Lines { from: 35, to: 35 }],
                                caption: Some("where it starts".into()),
                            },
                            Piece::File {
                                path: "src/api.rs".into(),
                                side: FileSide::New,
                                from: 7,
                                to: 8,
                                highlight: Vec::new(),
                                caption: None,
                                text: vec!["fn fetch() {".into(), "}".into()],
                            },
                            Piece::Snippet {
                                language: None,
                                code: "GET /items".into(),
                                caption: Some("the request".into()),
                            },
                        ],
                    ),
                    step("Store", "State", Vec::new()),
                    step("Wire", "Data", Vec::new()),
                ],
                plumbing: Vec::new(),
                journeys: Vec::new(),
            },
        );
        let mut app = App::new("main..feat".into(), diff, review);
        app.update(Action::OpenWalkthrough);
        app.walkthrough_action(WalkthroughAction::Next(1));

        // It opens on the highlighted line, far down the hunk.
        let rows = screen(&mut app, 120, 30);
        let shown = rows.join("\n");
        assert!(shown.contains("Screens › State › Data"));
        let lit = rows.iter().find(|r| r.contains("line_35();")).unwrap();
        assert!(lit.contains("▍"));
        assert!(!shown.contains("line_1();"));
        // Then the rest of the step, one under the other.
        app.walkthrough_action(WalkthroughAction::CodeDown(20));
        let rows = screen(&mut app, 120, 30);
        let at = |text: &str| rows.iter().position(|r| r.contains(text)).unwrap();
        assert!(at("line_40();") < at("src/api.rs  lines 7–8 · unchanged"));
        assert!(at("fn fetch()") < at("illustrative"));
        assert!(at("the request") < at("GET /items"));
    }

    #[test]
    fn the_rail_gives_way_around_the_current_step() {
        let p = Theme::terminal().palette(Appearance::Dark);
        let names: Vec<String> = ["Screens", "State", "Data", "Types"]
            .map(String::from)
            .to_vec();
        let text = |current: &str, width| {
            rail(&names, &[current.to_string()], width, &p)
                .spans
                .iter()
                .map(|s| s.content.to_string())
                .collect::<String>()
        };
        assert_eq!(text("Data", 80), "Screens › State › Data › Types");
        assert_eq!(text("Data", 22), "… › State › Data › …");
        assert_eq!(text("Types", 20), "… › Data › Types");
        assert_eq!(text("Screens", 4), "Screens › …");
    }

    #[test]
    fn draws_the_picker() {
        let diff = Diff::new(vec![file("a.rs", &["x"])]);
        let mut app = App::new("main..feat".into(), diff, ReviewState::default());
        app.update(Action::OpenWalkthrough);
        let shown = screen(&mut app, 80, 20).join("\n");
        assert!(shown.contains("▸ New: everything in the change"));
        assert!(shown.contains("New: a specific part…"));
        assert!(shown.contains("Enter pick"));
    }
}
