use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};

use std::ops::Range;

mod arch;
mod commits;
mod file_finder;
mod pr_picker;
mod walkthrough;
use arch::render_arch;
use commits::render_commits_sidebar;
use file_finder::render_file_finder;
pub use pr_picker::render_pr_picker;
use walkthrough::{render_walkthrough, render_walkthrough_menu};

use crate::anim::{Animator, Popup};
use crate::app::{
    Answer, App, Branch, CommentTarget, FileView, Focus, LayerGroup, LineStats, Mark, Mode,
    Progress, Row, View, context_numbers, context_text, find_matches, is_above,
};
use crate::diff::{FileStatus, LineKind, Side, scope};
use crate::help;
use crate::highlight::{Highlighter, Segment};
use crate::markdown;
use crate::review::VerdictKind;
use crate::text::wrap_words;
use crate::theme::{Palette, THEMES};

/// Below this many columns the sidebar won't dock, as it would leave too
/// little room for code; it opens as a pop-up instead.
const COMPACT_BELOW: u16 = 100;

/// `pending` holds the keys of an unfinished command, e.g. `3]`.
pub fn render(
    frame: &mut Frame,
    app: &mut App,
    highlighter: &mut Highlighter,
    anim: &mut Animator,
    pending: &str,
) {
    anim.begin(app);
    highlighter.set_theme(app.theme, app.appearance);
    // A theme with its own background paints it everywhere first.
    let area = frame.area();
    frame.buffer_mut().set_style(area, app.palette.base());
    let [title, main, status] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    app.set_compact(frame.area().width < COMPACT_BELOW);
    render_title(frame, title, app, anim.updated(app.updated));
    anim.glint_title(frame.buffer_mut(), title);
    if app.arch.open {
        render_arch(frame, main, app);
    } else if app.walkthrough.is_some() {
        let shown = render_walkthrough(frame, main, app, highlighter);
        app.mark_seen(&shown);
        anim.slide(frame.buffer_mut(), main);
    } else {
        render_review(frame, main, app, highlighter, anim);
    }
    render_status(frame, status, app, pending);

    let sidebar_popup = app.compact && app.focus == Focus::Sidebar;
    if sidebar_popup
        || app.help_scroll.is_some()
        || app.show_verdict
        || app.comments_menu.is_some()
        || app.walkthrough_menu.is_some()
        || app.references.is_some()
        || app.file_finder.is_some()
    {
        dim_backdrop(frame, &app.palette);
    }
    // What the pop-ups cover, to show around them as they unroll.
    let under = frame.buffer_mut().clone();
    let sidebar = sidebar_popup.then(|| {
        let (rect, entries) = render_sidebar(frame, main, app, true);
        anim.glint_sidebar(frame.buffer_mut(), app, &entries);
        rect
    });
    anim.popup(frame.buffer_mut(), Popup::Sidebar, sidebar, Some(&under));
    let verdict = app
        .show_verdict
        .then(|| render_verdict(frame, frame.area(), app));
    anim.popup(frame.buffer_mut(), Popup::Verdict, verdict, Some(&under));
    let comments = app
        .comments_menu
        .is_some()
        .then(|| render_comments_menu(frame, frame.area(), app));
    anim.popup(frame.buffer_mut(), Popup::Comments, comments, Some(&under));
    let walkthroughs = app
        .walkthrough_menu
        .is_some()
        .then(|| render_walkthrough_menu(frame, frame.area(), app));
    anim.popup(
        frame.buffer_mut(),
        Popup::Walkthroughs,
        walkthroughs,
        Some(&under),
    );
    let references = app
        .references
        .is_some()
        .then(|| render_references(frame, frame.area(), app));
    anim.popup(
        frame.buffer_mut(),
        Popup::References,
        references,
        Some(&under),
    );
    let finder = app
        .file_finder
        .is_some()
        .then(|| render_file_finder(frame, frame.area(), app));
    anim.popup(frame.buffer_mut(), Popup::Files, finder, Some(&under));
    // The hover box goes over the code it's about, which stays bright.
    let under_hover = frame.buffer_mut().clone();
    let hover = app
        .hover
        .is_some()
        .then(|| render_hover(frame, main, app, highlighter));
    anim.popup(frame.buffer_mut(), Popup::Hover, hover, Some(&under_hover));
    let help = app
        .help_scroll
        .is_some()
        .then(|| render_help(frame, frame.area(), app));
    anim.popup(frame.buffer_mut(), Popup::Help, help, Some(&under));
    // The picker leaves the screen bright, to show each theme on the diff.
    let under = frame.buffer_mut().clone();
    let picker = app
        .theme_picker
        .is_some()
        .then(|| render_theme_picker(frame, main, app));
    anim.popup(frame.buffer_mut(), Popup::Theme, picker, Some(&under));
    // The questions go over whatever asked them.
    let under = frame.buffer_mut().clone();
    let language = app
        .language_prompt
        .is_some()
        .then(|| render_language_prompt(frame, frame.area(), app));
    anim.popup(frame.buffer_mut(), Popup::Language, language, Some(&under));
    let confirm = if app.dismiss_prompt.is_some() {
        Some(render_dismiss_prompt(frame, frame.area(), app))
    } else if app.ask.confirm_clear {
        Some(render_clear_ask_prompt(frame, frame.area(), app))
    } else if app.confirm_reset {
        Some(render_reset_originals_prompt(frame, frame.area(), app))
    } else if app.confirm_quit {
        Some(render_quit_prompt(frame, frame.area(), app))
    } else if app.confirm_post.is_some() {
        Some(render_post_prompt(frame, frame.area(), app))
    } else {
        None
    };
    anim.popup(frame.buffer_mut(), Popup::Confirm, confirm, Some(&under));
}

/// What shows while the diff loads, which in a big repository takes a
/// while: a spinner in the middle of the screen.
pub fn render_loading(frame: &mut Frame, p: &Palette, started: std::time::Instant) {
    let area = frame.area();
    frame.buffer_mut().set_style(area, p.base());
    let text = format!("{} Loading the changes…", spinner(started));
    let width = text.chars().count() as u16;
    let line = Line::from(text).fg(p.muted);
    frame.render_widget(Paragraph::new(line), centered(area, width, 1));
}

/// The sidebar, the diff (or the file open over it), the ask panel and the
/// comment box.
fn render_review(
    frame: &mut Frame,
    main: Rect,
    app: &mut App,
    highlighter: &mut Highlighter,
    anim: &mut Animator,
) {
    let body = if app.show_sidebar && !app.compact {
        let width = (main.width * 3 / 10).clamp(24, 48).min(main.width / 2);
        let [sidebar, body] =
            Layout::horizontal([Constraint::Length(width), Constraint::Min(0)]).areas(main);
        let (_, entries) = render_sidebar(frame, sidebar, app, false);
        anim.glint_sidebar(frame.buffer_mut(), app, &entries);
        body
    } else {
        main
    };

    // The ask panel docks to the right of a wide diff, or under a narrow one.
    let (body, ask_area) = match app.ask.open {
        true if body.width >= ASK_DOCK_RIGHT_FROM => {
            let width = (body.width * 2 / 5).clamp(36, 72);
            let [body, ask] =
                Layout::horizontal([Constraint::Min(0), Constraint::Length(width)]).areas(body);
            (body, Some((ask, true)))
        }
        true => {
            let [body, ask] =
                Layout::vertical([Constraint::Percentage(55), Constraint::Min(0)]).areas(body);
            (body, Some((ask, false)))
        }
        false => (body, None),
    };

    // The comment box covers the bottom of the diff, so rows scroll above it
    // and the commented line stays in sight.
    let comment_box = comment_box_area(app, body);
    let diff_area = Rect {
        height: body.height - comment_box.map_or(0, |b| b.height),
        ..body
    };
    // Where the cursor is in its file, above the rows.
    let [crumbs, rows_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(diff_area);
    app.set_viewport(rows_area.width as usize, rows_area.height as usize);
    if let Some(view) = &app.file_view {
        render_file_crumbs(frame, crumbs, app, view);
        let cell = render_file_view(frame, rows_area, app, view, highlighter);
        app.cursor_cell = cell;
    } else {
        render_breadcrumbs(frame, crumbs, app);
        let scroll = anim.scroll(app);
        let rows = render_body(frame, rows_area, app, highlighter, scroll);
        let shown: Vec<Row> = rows.iter().map(|(row, _)| *row).collect();
        app.cursor_cell = diff_cursor_cell(app, &rows);
        app.mark_seen(&shown);
        anim.glint_rows(frame.buffer_mut(), &rows);
        anim.slide(frame.buffer_mut(), rows_area);
    }
    if let Some((area, docked_right)) = ask_area {
        render_ask_panel(frame, area, app, highlighter, docked_right);
    }
    let cursor = comment_box.map(|area| render_comment_box(frame, area, app));
    if let Some(unroll) = anim.popup(frame.buffer_mut(), Popup::Comment, comment_box, None)
        && let Some((x, y)) = cursor
    {
        // Keep the cursor on its row while the box rises, or on the box's top.
        let y = unroll
            .row(y)
            .or(unroll.row(comment_box.map_or(y, |b| b.y)))
            .unwrap_or(y);
        frame.set_cursor_position((x, y));
    }
}

/// The list of every comment, centred over the screen: where each is, and
/// the first line of what it says. Returns where it was drawn.
fn render_comments_menu(frame: &mut Frame, area: Rect, app: &App) -> Rect {
    let p = app.palette;
    let Some(menu) = app.comments_menu else {
        return Rect::default();
    };
    let comments = app.listed_comments();
    let width = 96.min(area.width.saturating_sub(4));
    let inner_width = width.saturating_sub(2) as usize;
    let locations: Vec<String> = comments
        .iter()
        .map(|c| {
            let range = |(a, b): (u32, u32)| {
                if a == b {
                    a.to_string()
                } else {
                    format!("{a}-{b}")
                }
            };
            match (c.new_lines, c.old_lines) {
                (Some(new), _) => format!("{}:{}", c.path, range(new)),
                (None, Some(old)) => format!("{}:-{}", c.path, range(old)),
                (None, None) => c.path.clone(),
            }
        })
        .collect();
    // Locations get up to half the width; the text has the rest.
    let location_width = locations
        .iter()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(0)
        .min(inner_width / 2);
    let text_width = inner_width.saturating_sub(3 + location_width + 2);

    let lines: Vec<Line> = comments
        .iter()
        .zip(&locations)
        .enumerate()
        .map(|(i, (comment, location))| {
            let selected = i == menu.selected;
            let armed = menu.armed == Some(comment.id);
            let outdated = app.is_outdated(comment);
            let addressed = !outdated && app.comment_changed_later(comment).is_some();
            let mut text = comment.text.lines().next().unwrap_or("").to_string();
            if comment.text.lines().nth(1).is_some() {
                text.push_str(" …");
            }
            let tag = match (outdated, addressed) {
                (true, _) => 11,
                (false, true) => 18,
                (false, false) => 0,
            };
            let text = truncate_right(&text, text_width.saturating_sub(tag));
            let mut spans = vec![
                match (armed, selected) {
                    (true, _) => Span::styled(" ✗ ", Style::new().fg(p.red).bold()),
                    (false, true) => Span::styled(" ▸ ", Style::new().fg(p.yellow)),
                    (false, false) => Span::raw("   "),
                },
                Span::styled(
                    format!(
                        "{:<location_width$}  ",
                        truncate_right(location, location_width)
                    ),
                    Style::new().fg(p.cyan),
                ),
                Span::raw(text),
            ];
            if outdated {
                spans.push(Span::styled(" (outdated)", Style::new().fg(p.muted)));
            } else if addressed {
                spans.push(Span::styled(" (maybe addressed)", Style::new().fg(p.blue)));
            }
            let line = Line::from(spans);
            match (armed, selected) {
                (true, _) => line.style(Style::new().fg(p.red).bg(p.cursor).bold().crossed_out()),
                (false, true) => line.style(Style::new().bg(p.cursor).bold()),
                (false, false) => line,
            }
        })
        .collect();

    let height = (lines.len() as u16 + 2).min(area.height.saturating_sub(2));
    let rect = centered(area, width, height);
    let title = format!(" Comments ({}) ", comments.len());
    let footer = match menu.armed {
        Some(_) => Line::from(vec![
            Span::raw(" j/k move · Enter go to · ").dim(),
            Span::styled("dd confirm deletion", Style::new().fg(p.red).bold()),
            Span::raw(" · Y copy all · Esc close ").dim(),
        ]),
        None => Line::from(" j/k move · Enter go to · dd dismiss · Y copy all · Esc close ").dim(),
    };
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(p.yellow).bold())
        .title(Span::styled(title, Style::new().bold()))
        .title_bottom(footer);
    let inner = block.inner(rect);
    let scroll = (menu.selected + 1).saturating_sub(inner.height as usize);
    clear(frame, rect, &p);
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines).scroll((scroll as u16, 0)), inner);
    rect
}

/// `gr`'s list, centred: each reference's place and code, marked when the
/// diff shows it. Returns where it was drawn.
fn render_references(frame: &mut Frame, area: Rect, app: &App) -> Rect {
    let p = app.palette;
    let Some(menu) = &app.references else {
        return Rect::default();
    };
    let shown = menu.shown();
    let width = 110.min(area.width.saturating_sub(4));
    let inner_width = width.saturating_sub(2) as usize;
    let places: Vec<String> = shown
        .iter()
        .map(|r| format!("{}:{}", r.target.path, r.target.line + 1))
        .collect();
    let place_width = places
        .iter()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(0)
        .min(inner_width / 2);
    let code_width = inner_width.saturating_sub(5 + place_width + 2);
    let lines: Vec<Line> = shown
        .iter()
        .zip(&places)
        .enumerate()
        .map(|(i, (reference, place))| {
            let selected = i == menu.selected;
            let marker = if reference.in_diff.is_some() {
                Span::styled("● ", Style::new().fg(p.green))
            } else {
                Span::raw("  ")
            };
            let line = Line::from(vec![
                Span::styled(
                    if selected { " ▸ " } else { "   " },
                    Style::new().fg(p.yellow),
                ),
                marker,
                Span::styled(
                    format!("{:<place_width$}  ", truncate_left(place, place_width)),
                    Style::new().fg(p.cyan),
                ),
                Span::raw(truncate_right(reference.code(), code_width)),
            ]);
            if selected {
                line.style(Style::new().bg(p.cursor).bold())
            } else {
                line
            }
        })
        .collect();
    let height = (lines.len() as u16 + 2).min(area.height.saturating_sub(2));
    let rect = centered(area, width, height);
    let in_diff = menu
        .references
        .iter()
        .filter(|r| r.in_diff.is_some())
        .count();
    let title = match (menu.only_in_diff, &menu.note) {
        (true, _) => format!(
            " References in the diff ({in_diff} of {}) ",
            menu.references.len()
        ),
        (false, None) => format!(
            " References ({}, {in_diff} in the diff) ",
            menu.references.len()
        ),
        (false, Some(note)) => format!(
            " References ({}, {in_diff} in the diff) · {note} ",
            menu.references.len()
        ),
    };
    let filter = if menu.only_in_diff {
        "Tab show all"
    } else {
        "Tab only ● in the diff"
    };
    let footer = Line::from(format!(
        " j/k move · Enter go to · {filter} · C-o back after · Esc close "
    ))
    .dim();
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(p.yellow).bold())
        .title(Span::styled(title, Style::new().bold()))
        .title_bottom(footer);
    let inner = block.inner(rect);
    let scroll = (menu.selected + 1).saturating_sub(inner.height as usize);
    clear(frame, rect, &p);
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines).scroll((scroll as u16, 0)), inner);
    rect
}

/// `gh`'s box: the server's markdown, with its code highlighted, over the
/// symbol it's about (or in the middle of the code when the symbol isn't on
/// screen), titled with the file it's declared in. Returns where it was
/// drawn.
fn render_hover(frame: &mut Frame, area: Rect, app: &App, highlighter: &mut Highlighter) -> Rect {
    let p = app.palette;
    let Some(hover) = &app.hover else {
        return Rect::default();
    };
    let width = 90.min(area.width.saturating_sub(4));
    let inner_width = width.saturating_sub(4) as usize;
    let lines: Vec<Line> = markdown::render(
        &hover.lines.join("\n"),
        inner_width,
        &p,
        &mut |tag, source| highlighter.snippet(tag, source),
    )
    .into_iter()
    .map(|mut line| {
        line.spans.insert(0, Span::raw(" "));
        line
    })
    .collect();
    let height = (lines.len() as u16 + 2)
        .min(area.height.saturating_sub(2))
        .max(3);
    let rect = match app.cursor_cell {
        Some(cell) => anchored(area, cell, width, height),
        None => centered(area, width, height),
    };
    let mut block = Block::bordered()
        .border_style(Style::new().fg(p.blue))
        .title_bottom(Line::from(" j/k scroll · any other key closes ").dim());
    if let Some(file) = &hover.file {
        block = block.title(Span::styled(format!(" {file} "), Style::new().bold()));
    }
    let inner = block.inner(rect);
    clear(frame, rect, &p);
    frame.render_widget(block, rect);
    frame.render_widget(
        Paragraph::new(lines).scroll((hover.scroll as u16, 0)),
        inner,
    );
    rect
}

/// After `Y`: whether to dismiss the comments just copied. Returns where it
/// was drawn.
fn render_dismiss_prompt(frame: &mut Frame, area: Rect, app: &App) -> Rect {
    let p = app.palette;
    let n = app.dismiss_prompt.as_ref().map_or(0, |d| d.ids.len());
    let what = if n == 1 {
        "the comment".to_string()
    } else {
        format!("all {n} comments")
    };
    let lines = vec![
        Line::default(),
        Line::from(format!(
            "  Copied {what}. Dismiss {} now?  ",
            if n == 1 { "it" } else { "them" }
        ))
        .bold(),
        Line::default(),
        Line::from(vec![
            Span::raw("  "),
            Span::styled(" y ", Style::new().fg(p.on_accent).bg(p.green).bold()),
            Span::raw(" dismiss   "),
            Span::styled(" n ", Style::new().fg(p.on_accent).bg(p.muted).bold()),
            Span::raw(" keep them"),
        ]),
    ];
    let width = (lines.iter().map(Line::width).max().unwrap_or(0) as u16 + 2).min(area.width);
    let rect = centered(area, width, lines.len() as u16 + 3);
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(p.yellow).bold())
        .title(Span::styled(" Copied ", Style::new().bold()));
    let inner = block.inner(rect);
    clear(frame, rect, &p);
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines), inner);
    rect
}

/// After `X` or `:ask clear`: whether to forget the ask panel's history.
/// Returns where it was drawn.
fn render_clear_ask_prompt(frame: &mut Frame, area: Rect, app: &App) -> Rect {
    let p = app.palette;
    let n = app.ask.entries.len();
    let what = if n == 1 {
        "the question and its answer".to_string()
    } else {
        format!("all {n} questions and answers")
    };
    let mut lines = vec![
        Line::default(),
        Line::from(format!("  Forget {what}?  ")).bold(),
    ];
    if app.ask.running.is_some() {
        lines.push(Line::from("  The one being answered is called off.  ").dim());
    }
    lines.extend([
        Line::default(),
        Line::from(vec![
            Span::raw("  "),
            Span::styled(" y ", Style::new().fg(p.on_accent).bg(p.red).bold()),
            Span::raw(" clear   "),
            Span::styled(" n ", Style::new().fg(p.on_accent).bg(p.muted).bold()),
            Span::raw(" keep them"),
        ]),
    ]);
    let width = (lines.iter().map(Line::width).max().unwrap_or(0) as u16 + 2).min(area.width);
    let rect = centered(area, width, lines.len() as u16 + 3);
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(p.red).bold())
        .title(Span::styled(" Clear history ", Style::new().bold()));
    let inner = block.inner(rect);
    clear(frame, rect, &p);
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines), inner);
    rect
}

/// After `O`: whether the stack as it is now becomes the original. Says
/// what that does. Returns where it was drawn.
fn render_reset_originals_prompt(frame: &mut Frame, area: Rect, app: &App) -> Rect {
    let p = app.palette;
    let (changed, total) = app.layers_changed_since_original();
    let lines = vec![
        Line::default(),
        Line::from("  Start over from the stack as it is now?  ").bold(),
        Line::default(),
        Line::from("  `I` will list only what changes from here on.  "),
        Line::from(format!(
            "  The change sets since the originals ({changed} of {total} layers) drop out of it.  "
        )),
        Line::from("  Review marks and comments are kept.  ").dim(),
        Line::default(),
        Line::from(vec![
            Span::raw("  "),
            Span::styled(" y ", Style::new().fg(p.on_accent).bg(p.red).bold()),
            Span::raw(" reset   "),
            Span::styled(" n ", Style::new().fg(p.on_accent).bg(p.muted).bold()),
            Span::raw(" keep the originals"),
        ]),
    ];
    let width = (lines.iter().map(Line::width).max().unwrap_or(0) as u16 + 2).min(area.width);
    let rect = centered(area, width, lines.len() as u16 + 3);
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(p.red).bold())
        .title(Span::styled(" Reset originals ", Style::new().bold()));
    let inner = block.inner(rect);
    clear(frame, rect, &p);
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines), inner);
    rect
}

/// After `p` on the verdict page: whether to post the review to the pull
/// request, and what it would say. Returns where it was drawn.
fn render_post_prompt(frame: &mut Frame, area: Rect, app: &App) -> Rect {
    let p = app.palette;
    let (Some(prompt), Some(pr)) = (&app.confirm_post, &app.pull_request) else {
        return Rect::default();
    };
    let (placed, loose) = prompt.counts();
    let plural = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    let (kind, color) = match prompt.review.event {
        "APPROVE" => ("approve", p.green),
        "REQUEST_CHANGES" => ("request changes", p.yellow),
        _ => ("comment", p.blue),
    };
    let width = 76.min(area.width.saturating_sub(4)) as usize;
    let mut lines = vec![
        Line::default(),
        Line::from(format!("  Post your review to PR #{}?  ", pr.number)).bold(),
        Line::from(format!(
            "  {}  ",
            truncate_right(&pr.title, width.saturating_sub(4))
        ))
        .dim(),
        Line::default(),
        Line::from(vec![
            Span::raw("  It will "),
            Span::styled(kind, Style::new().fg(color).bold()),
            Span::raw(match (placed, loose) {
                (0, 0) => ".  ".to_string(),
                (0, n) => format!(", with {} in its body.  ", plural(n, "comment")),
                (1, 0) => ", with your comment on its lines.  ".to_string(),
                (n, 0) => format!(", with your {n} comments on their lines.  "),
                (n, m) => format!(
                    ", with {} on their lines and {m} more in its body.  ",
                    plural(n, "comment")
                ),
            }),
        ]),
    ];
    if !prompt.review.body.is_empty() {
        let first = prompt.review.body.lines().next().unwrap_or_default();
        lines.push(
            Line::from(format!(
                "  │ {}  ",
                truncate_right(first, width.saturating_sub(8))
            ))
            .dim(),
        );
    }
    lines.extend([
        Line::from("  Once it's up, they're cleared here; your review marks stay.  ").dim(),
        Line::default(),
        Line::from(vec![
            Span::raw("  "),
            Span::styled(" y ", Style::new().fg(p.on_accent).bg(color).bold()),
            Span::raw(" post   "),
            Span::styled(" n ", Style::new().fg(p.on_accent).bg(p.muted).bold()),
            Span::raw(" not yet"),
        ]),
    ]);
    let width = (lines.iter().map(Line::width).max().unwrap_or(0) as u16 + 2).min(area.width);
    let rect = centered(area, width, lines.len() as u16 + 3);
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(color).bold())
        .title(Span::styled(" Post to GitHub ", Style::new().bold()));
    let inner = block.inner(rect);
    clear(frame, rect, &p);
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines), inner);
    rect
}

/// After `q`: whether to really quit. Returns where it was drawn.
fn render_quit_prompt(frame: &mut Frame, area: Rect, app: &App) -> Rect {
    let p = app.palette;
    let lines = vec![
        Line::default(),
        Line::from("  Quit rrrev?  ").bold(),
        Line::default(),
        Line::from(vec![
            Span::raw("  "),
            Span::styled(" y ", Style::new().fg(p.on_accent).bg(p.red).bold()),
            Span::raw(" quit   "),
            Span::styled(" n ", Style::new().fg(p.on_accent).bg(p.muted).bold()),
            Span::raw(" stay"),
        ]),
    ];
    let width = (lines.iter().map(Line::width).max().unwrap_or(0) as u16 + 2).min(area.width);
    let rect = centered(area, width, lines.len() as u16 + 3);
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(p.red).bold())
        .title(Span::styled(" Quit ", Style::new().bold()));
    let inner = block.inner(rect);
    clear(frame, rect, &p);
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines), inner);
    rect
}

/// When the cursor first reaches a file in a language whose grammar isn't
/// built: whether to build it now. Returns where it was drawn.
fn render_language_prompt(frame: &mut Frame, area: Rect, app: &App) -> Rect {
    let p = app.palette;
    let Some(prompt) = &app.language_prompt else {
        return Rect::default();
    };
    let name = &prompt.name;
    let mut lines = vec![Line::default()];
    match &prompt.broken {
        None => lines.push(
            Line::from(format!(
                "  {name} has no highlighting yet. Build its grammar now?  "
            ))
            .bold(),
        ),
        Some(why) => {
            lines.push(
                Line::from(format!(
                    "  {name}'s grammar doesn't load. Build it again?  "
                ))
                .bold(),
            );
            let room = (area.width as usize).saturating_sub(8).min(72);
            lines.push(Line::from(format!("  {}  ", truncate_right(why, room))).dim());
        }
    }
    lines.extend([
        Line::from(
            "  It's fetched with git and compiled in the background, which takes a minute.  ",
        )
        .dim(),
        Line::default(),
        Line::from(vec![
            Span::raw("  "),
            Span::styled(" y ", Style::new().fg(p.on_accent).bg(p.green).bold()),
            Span::raw(" build it   "),
            Span::styled(" n ", Style::new().fg(p.on_accent).bg(p.muted).bold()),
            Span::raw(" not this time"),
        ]),
    ]);
    let width = (lines.iter().map(Line::width).max().unwrap_or(0) as u16 + 2).min(area.width);
    let rect = centered(area, width, lines.len() as u16 + 3);
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(p.yellow).bold())
        .title(Span::styled(format!(" {name} "), Style::new().bold()));
    let inner = block.inner(rect);
    clear(frame, rect, &p);
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines), inner);
    rect
}

/// Blanks `area` for a pop-up, on the theme's background.
fn clear(frame: &mut Frame, area: Rect, p: &Palette) {
    frame.render_widget(Clear, area);
    frame.buffer_mut().set_style(area, p.base());
}

/// The theme picker, at the right of `area` so the diff shows each theme as
/// the cursor moves. Each theme has a swatch of its accents on its own
/// background, in the variant for the OS's mode. Returns where it was drawn.
fn render_theme_picker(frame: &mut Frame, area: Rect, app: &App) -> Rect {
    let p = app.palette;
    let Some(picker) = app.theme_picker else {
        return Rect::default();
    };
    const SWATCH: usize = 13;
    let width = 44.min(area.width.saturating_sub(2));
    let name_width = (width as usize).saturating_sub(2 + 4 + SWATCH + 1);

    let mut lines: Vec<Line> = Vec::new();
    for (i, theme) in THEMES.iter().enumerate() {
        let selected = i == picker.selected;
        // In the variant the OS's mode calls for, as it would be used.
        let colors = theme.palette(app.appearance);
        let mut spans = vec![
            Span::styled(
                if selected { " ▸ " } else { "   " },
                Style::new().fg(p.cyan),
            ),
            Span::raw(format!(
                "{:<name_width$}",
                truncate_right(theme.name, name_width)
            )),
            Span::raw(" "),
        ];
        let swatch = Style::new().bg(colors.bg);
        spans.push(Span::styled(" ", swatch));
        for accent in [
            colors.red,
            colors.yellow,
            colors.green,
            colors.cyan,
            colors.blue,
            colors.magenta,
        ] {
            spans.push(Span::styled("● ", swatch.fg(accent)));
        }
        let line = Line::from(spans);
        lines.push(if selected {
            line.style(Style::new().bg(p.cursor).bold())
        } else {
            line
        });
    }

    let height = (lines.len() as u16 + 2).min(area.height);
    let rect = Rect {
        x: area.right().saturating_sub(width + 1),
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(p.cyan).bold())
        .title(Span::styled(" Theme ", Style::new().bold()))
        .title_bottom(Line::from(" j/k try · Enter keep · Esc back ").dim());
    let inner = block.inner(rect);
    let scroll = (picker.selected + 1).saturating_sub(inner.height as usize);
    clear(frame, rect, &p);
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines).scroll((scroll as u16, 0)), inner);
    rect
}

/// From this many columns the ask panel docks at the diff's right.
const ASK_DOCK_RIGHT_FROM: u16 = 110;

/// Greys out everything drawn so far, so a pop-up drawn on top stands out.
/// Done with plain colours rather than the dim attribute, which many
/// terminals barely show; backgrounds go too, so no highlight can leave grey
/// text on a grey row.
fn dim_backdrop(frame: &mut Frame, p: &Palette) {
    let area = frame.area();
    let style = Style::new()
        .fg(p.muted)
        .bg(p.bg)
        .remove_modifier(Modifier::BOLD | Modifier::REVERSED);
    frame.buffer_mut().set_style(area, style);
}

/// The `?` overlay: every key and command, grouped, centred over the screen.
/// Returns where it was drawn.
fn render_help(frame: &mut Frame, area: Rect, app: &mut App) -> Rect {
    let p = app.palette;
    let width = 100.min(area.width.saturating_sub(4));
    let key_width = help::SECTIONS
        .iter()
        .flat_map(|s| s.entries)
        .map(|(k, _)| k.chars().count())
        .max()
        .unwrap_or(0)
        + 2;
    // Inside the border, after the key column.
    let text_width = (width as usize).saturating_sub(2 + 1 + key_width).max(10);

    let mut lines: Vec<Line> = Vec::new();
    for section in help::SECTIONS {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(Line::from(Span::styled(
            format!(" {}", section.title),
            Style::new().fg(p.magenta).bold(),
        )));
        for (keys, what) in section.entries {
            for (i, text) in wrap_words(what, text_width).into_iter().enumerate() {
                let keys = if i == 0 { *keys } else { "" };
                lines.push(Line::from(vec![
                    Span::styled(format!(" {keys:<key_width$}"), Style::new().fg(p.cyan)),
                    Span::raw(text),
                ]));
            }
        }
    }

    let height = (lines.len() as u16 + 2).min(area.height.saturating_sub(2));
    let rect = centered(area, width, height);
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(p.magenta).bold())
        .title(Span::styled(" Keys ", Style::new().bold()))
        .title_bottom(Line::from(" j/k scroll · Esc close ").dim());
    let inner = block.inner(rect);
    // Only now is it known how far the help can scroll.
    let max_scroll = lines.len().saturating_sub(inner.height as usize);
    let scroll = app.help_scroll.map_or(0, |s| s.min(max_scroll));
    app.help_scroll = Some(scroll);

    clear(frame, rect, &app.palette);
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines).scroll((scroll as u16, 0)), inner);
    rect
}

/// `segments` as spans, with matches of the highlighted search picked out.
/// A match can span several segments.
fn highlighted(segments: Vec<Segment>, app: &App) -> Vec<Span<'static>> {
    let p = app.palette;
    let Some(query) = app.highlighted_search() else {
        return segments
            .into_iter()
            .map(|(style, text)| Span::styled(text, style))
            .collect();
    };
    let text: String = segments.iter().map(|(_, t)| t.as_str()).collect();
    let matches = find_matches(&text, query);
    let mut spans = Vec::new();
    let mut start = 0;
    for (style, segment) in segments {
        let end = start + segment.len();
        let mut last = start;
        for range in matches.iter().filter(|m| m.start < end && m.end > start) {
            let (from, to) = (range.start.max(start), range.end.min(end));
            if from > last {
                spans.push(Span::styled(text[last..from].to_string(), style));
            }
            spans.push(Span::styled(
                text[from..to].to_string(),
                style.bg(p.yellow).fg(p.on_accent),
            ));
            last = to;
        }
        if last < end {
            spans.push(Span::styled(text[last..end].to_string(), style));
        }
        start = end;
    }
    spans
}

/// `updated` is whether the "updated" badge shows lit, while it shows.
fn render_title(frame: &mut Frame, area: Rect, app: &App, updated: Option<bool>) {
    let p = app.palette;
    let files = app.diff.files.len();
    let left = if app.is_tour() {
        format!(" rrrev ─ {}", app.title)
    } else {
        format!(
            " rrrev ─ {} ─ {files} file{}",
            app.title,
            if files == 1 { "" } else { "s" }
        )
    };
    let progress = app.progress();
    let done = if progress.is_complete() { " ✓" } else { "" };
    let comments = match app.review.comments().len() {
        0 => String::new(),
        1 => "1 comment · ".to_string(),
        n => format!("{n} comments · "),
    };
    let walking = match app.walking {
        Some(job) => format!(
            "{} writing the walkthrough… {}s · ",
            spinner(job.started),
            job.started.elapsed().as_secs()
        ),
        None => String::new(),
    };
    // The panel shows its own spinner; this one is for when it's hidden.
    let asking = match app.ask.running.filter(|_| !app.ask.open) {
        Some(job) => format!("{} asking… · ", spinner(job.started)),
        None => String::new(),
    };
    let switching = match app.switching {
        Some(started) if app.interdiff => {
            format!("{} loading change sets… · ", spinner(started))
        }
        Some(started) => format!("{} loading the stack… · ", spinner(started)),
        None => String::new(),
    };
    let loading = app.commits.as_ref().and_then(|look| look.loading);
    let commits = match app.listing_commits.or(loading) {
        Some(job) if app.in_commits() => format!("{} loading · ", spinner(job.started)),
        Some(job) => format!("{} listing the commits… · ", spinner(job.started)),
        None => String::new(),
    };
    let seen = format!("{}% seen · ", app.line_stats().seen_percent());
    let badge = updated.map(|lit| {
        let style = if lit {
            Style::new()
                .fg(p.on_accent)
                .bg(p.blue)
                .remove_modifier(Modifier::REVERSED)
        } else {
            Style::new()
        };
        Span::styled(" ↻ updated ", style.bold())
    });
    let badge_width = badge.as_ref().map_or(0, |b| b.content.chars().count() + 1);
    let right = if app.is_tour() {
        let walking = match app.walking {
            Some(job) => format!(
                "{} writing a tour… {}s · ",
                spinner(job.started),
                job.started.elapsed().as_secs()
            ),
            None => String::new(),
        };
        let tours = app.review.walkthroughs().len();
        format!(
            "{walking}{tours} tour{} ",
            if tours == 1 { "" } else { "s" }
        )
    } else if let Some(position) = app.commit_position() {
        let q = if app.commits.as_ref().is_some_and(|look| look.quits) {
            "quit"
        } else {
            "back to the review"
        };
        format!("{asking}{commits}{position} · q {q} ")
    } else {
        format!(
            "{switching}{commits}{walking}{asking}{comments}{seen}{}/{} hunks reviewed{done} ",
            progress.reviewed, progress.total
        )
    };
    // In a narrow pane the status on the right matters more than the title.
    let wide = right.chars().count() + badge_width;
    let left = if left.chars().count() + wide > area.width as usize {
        " rrrev ".to_string()
    } else {
        left
    };
    let pad = (area.width as usize).saturating_sub(left.chars().count() + wide);
    let right_style = if progress.is_complete() && !app.in_commits() {
        Style::new().fg(p.green)
    } else {
        Style::new()
    };
    let mut spans = vec![Span::raw(left), Span::raw(" ".repeat(pad))];
    if let Some(badge) = badge {
        spans.extend([badge, Span::raw(" ")]);
    }
    spans.push(Span::styled(right, right_style.bold()));
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(app.palette.bar()),
        area,
    );
}

/// A braille spinner frame for something running since `started`.
pub(super) fn spinner(started: std::time::Instant) -> char {
    const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
    SPINNER[(started.elapsed().as_millis() / 100) as usize % SPINNER.len()]
}

/// `✓` when fully reviewed, `◐` when partly.
fn progress_mark(progress: Progress, p: &Palette) -> Span<'static> {
    if progress.is_complete() {
        Span::styled("✓", Style::new().fg(p.green))
    } else if progress.reviewed > 0 {
        Span::styled("◐", Style::new().fg(p.yellow))
    } else {
        Span::raw(" ")
    }
}

fn status_style(status: FileStatus, p: &Palette) -> Style {
    let color = match status {
        FileStatus::Added => p.green,
        FileStatus::Deleted => p.red,
        FileStatus::Modified => p.yellow,
        FileStatus::Renamed | FileStatus::Copied => p.blue,
        FileStatus::Other => p.magenta,
    };
    Style::new().fg(color).bold()
}

/// A box of `width` by `height` over the cell `at` in `area`: ending on the
/// row above it, or starting on the row below when there's more room there.
/// It begins at the cell's column, moved left as far as it takes to fit, and
/// is cut short to the room it has.
fn anchored(area: Rect, (x, y): (u16, u16), width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let above = y.saturating_sub(area.y);
    let below = area.bottom().saturating_sub(y + 1);
    let (top, height) = if height <= above || above >= below {
        let height = height.min(above);
        (y - height, height)
    } else {
        (y + 1, height.min(below))
    };
    if height < 3 {
        return centered(area, width, height.max(3));
    }
    Rect {
        x: x.clamp(area.x, area.right().saturating_sub(width)),
        y: top,
        width,
        height,
    }
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let (width, height) = (width.min(area.width), height.min(area.height));
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

/// The file list, the stack or the commits, docked at the left of `area` or as a pop-up
/// centred over it. Returns where it was drawn, and where each entry shown
/// (by file or page index) went; commits aren't either.
fn render_sidebar(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    popup: bool,
) -> (Rect, Vec<(usize, Rect)>) {
    if let Some(look) = app.commits.as_ref().filter(|look| look.listed) {
        let rect = render_commits_sidebar(frame, area, app, look, popup);
        return (rect, Vec::new());
    }
    match app.view {
        View::Files => render_files_sidebar(frame, area, app, popup),
        View::Stack => render_stack_sidebar(frame, area, app, popup),
    }
}

/// Draws the sidebar's frame, sized for `entries` when it's a pop-up, and
/// returns the frame's area and the area inside it.
fn sidebar_frame(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    title: &str,
    entries: usize,
    popup: bool,
    toggle: Option<Line<'static>>,
) -> (Rect, Rect) {
    let p = app.palette;
    let focused = app.focus == Focus::Sidebar;
    let border_style = if focused {
        Style::new().fg(p.cyan)
    } else {
        Style::new().dim()
    };
    let title = Span::styled(
        format!(" {title} "),
        if focused {
            Style::new().bold()
        } else {
            Style::new().dim()
        },
    );
    let (area, block) = if popup {
        let height = (entries as u16 + 2).clamp(3, area.height.saturating_sub(2).max(3));
        let rect = centered(area, 72.min(area.width.saturating_sub(4)), height);
        clear(frame, rect, &app.palette);
        let hint = Line::from(" j/k move · Enter / Esc close ").dim();
        let border = Style::new().fg(p.cyan).bold();
        (
            rect,
            Block::bordered()
                .border_type(BorderType::Thick)
                .border_style(border)
                .title(title)
                .title_bottom(hint),
        )
    } else {
        (
            area,
            Block::new()
                .borders(Borders::RIGHT)
                .border_style(border_style)
                .title(title),
        )
    };
    let block = match toggle {
        Some(toggle) => block.title(toggle.right_aligned()),
        None => block,
    };
    let inner = block.inner(area);
    frame.render_widget(block, area);
    (area, inner)
}

/// Renders one sidebar entry, highlighted when selected, and returns where.
fn sidebar_row(
    frame: &mut Frame,
    p: &Palette,
    inner: Rect,
    offset: usize,
    line: Line,
    selected: bool,
    focused: bool,
) -> Rect {
    let mut paragraph = Paragraph::new(line);
    if selected {
        let bg = if focused { p.cursor } else { p.bg };
        paragraph = paragraph.style(Style::new().bg(bg).add_modifier(Modifier::BOLD));
    }
    let row_area = Rect {
        y: inner.y + offset as u16,
        height: 1,
        ..inner
    };
    frame.render_widget(paragraph, row_area);
    row_area
}

/// The first entry to show so `selected` is visible, without storing a
/// separate sidebar scroll.
fn sidebar_start(selected: Option<usize>, height: usize) -> usize {
    selected.map_or(0, |s| (s + 1).saturating_sub(height))
}

/// The stack, a line per layer. A layer that `L` split by the files'
/// layers lists its groups under it, and those are the pages; any other
/// layer is one itself.
fn render_stack_sidebar(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    popup: bool,
) -> (Rect, Vec<(usize, Rect)>) {
    enum Item {
        /// The layer's line, and the page it is when it isn't split.
        Layer {
            layer: usize,
            page: Option<usize>,
        },
        Group {
            page: usize,
            index: usize,
        },
    }
    let mut items = Vec::new();
    for (page, p) in app.stack.iter().enumerate() {
        let place = p.place;
        if place.group.is_none_or(|(index, _)| index == 0) {
            items.push(Item::Layer {
                layer: place.layer,
                page: place.group.is_none().then_some(page),
            });
        }
        if let Some((index, _)) = place.group {
            items.push(Item::Group { page, index });
        }
    }
    let toggle = app.has_layers().then(|| layer_toggle(app));
    let (outer, inner) = sidebar_frame(frame, area, app, "Stack", items.len(), popup, toggle);
    let focused = app.focus == Focus::Sidebar;
    let height = inner.height as usize;
    let page_of = |item: &Item| match *item {
        Item::Layer { page, .. } => page,
        Item::Group { page, .. } => Some(page),
    };
    let selected = items
        .iter()
        .position(|item| page_of(item) == Some(app.page));
    let current_layer = app.current_layer();
    let width = inner.width as usize;
    let mut entries = Vec::new();
    for (offset, item) in items
        .iter()
        .skip(sidebar_start(selected, height))
        .take(height)
        .enumerate()
    {
        let (indent, number, progress, title, style) = match *item {
            Item::Layer { layer, .. } => {
                let style = if current_layer == Some(layer) {
                    Style::new().bold()
                } else {
                    Style::new()
                };
                (
                    0,
                    layer + 1,
                    app.layer_progress(layer),
                    app.diff.sections[layer].title.as_str(),
                    style,
                )
            }
            Item::Group { page, index } => (
                3,
                index + 1,
                app.group_progress(page),
                app.stack[page].title.as_str(),
                Style::new(),
            ),
        };
        let count = format!(" {}/{}", progress.reviewed, progress.total);
        let number = format!("{}{number:>2}", " ".repeat(indent));
        let title_width = width.saturating_sub(number.len() + 3 + count.len());
        let title = truncate_right(title, title_width);
        let pad = title_width.saturating_sub(title.chars().count());
        let line = Line::from(vec![
            Span::raw(number).dim(),
            Span::raw(" "),
            progress_mark(progress, &app.palette),
            Span::raw(" "),
            Span::styled(title, style),
            Span::raw(" ".repeat(pad)),
            Span::raw(count).dim(),
        ]);
        let page = page_of(item);
        let rect = sidebar_row(
            frame,
            &app.palette,
            inner,
            offset,
            line,
            page == Some(app.page),
            focused,
        );
        if let Some(page) = page {
            entries.push((page, rect));
        }
    }
    (outer, entries)
}

fn truncate_right(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let head: String = text.chars().take(width.saturating_sub(1)).collect();
    if width == 0 {
        head
    } else {
        format!("{head}…")
    }
}

/// The files list: as they come, or under their layers once `L` groups
/// them, which it offers only when the project has `.rrrev/arch.toml`.
fn render_files_sidebar(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    popup: bool,
) -> (Rect, Vec<(usize, Rect)>) {
    enum Item<'a> {
        Layer(&'a LayerGroup),
        File(usize),
    }
    let items: Vec<Item> = match app.file_groups() {
        Some(groups) => groups
            .iter()
            .flat_map(|g| {
                std::iter::once(Item::Layer(g)).chain(g.files.iter().map(|&f| Item::File(f)))
            })
            .collect(),
        None => (0..app.diff.files.len()).map(Item::File).collect(),
    };
    // In a stack the stack list carries the switch.
    let toggle = (app.has_layers() && !app.is_stack()).then(|| layer_toggle(app));
    let (outer, inner) = sidebar_frame(frame, area, app, "Files", items.len(), popup, toggle);
    let focused = app.focus == Focus::Sidebar;
    let height = inner.height as usize;
    let current = app.current_file();
    let selected = items
        .iter()
        .position(|item| matches!(*item, Item::File(f) if Some(f) == current));
    let first = sidebar_start(selected, height);
    // Files sit under their layer's name, a step in.
    let indent = if app.file_groups().is_some() { 1 } else { 0 };

    let mut entries = Vec::new();
    for (offset, item) in items.iter().skip(first).take(height).enumerate() {
        let idx = match *item {
            Item::Layer(group) => {
                let line = layer_line(app, group, inner.width as usize);
                sidebar_row(frame, &app.palette, inner, offset, line, false, focused);
                continue;
            }
            Item::File(idx) => idx,
        };
        let line = file_line(app, idx, (inner.width as usize).saturating_sub(indent));
        // Where the change starts takes the indent's place.
        let lead = match app.file_flow(idx) {
            Some(flow) if flow.entry => Span::styled("▶", Style::new().fg(app.palette.cyan)),
            _ => Span::raw(" ".repeat(indent)),
        };
        let mut spans = vec![lead];
        spans.extend(line.spans);
        entries.push((
            idx,
            sidebar_row(
                frame,
                &app.palette,
                inner,
                offset,
                Line::from(spans),
                Some(idx) == current,
                focused,
            ),
        ));
    }
    (outer, entries)
}

/// The `L` switch in the files or stack list's title, ticked while it
/// groups by layer.
fn layer_toggle(app: &App) -> Line<'static> {
    let (mark, style) = if app.by_layer {
        ("[x]", Style::new().fg(app.palette.cyan))
    } else {
        ("[ ]", Style::new().dim())
    };
    Line::from(vec![
        Span::raw(" L ").dim(),
        Span::styled(format!("{mark} layers "), style),
    ])
}

/// A layer's name over its files, with how much of them is reviewed.
fn layer_line(app: &App, group: &LayerGroup, width: usize) -> Line<'static> {
    let progress = group.files.iter().map(|&f| app.file_progress(f)).fold(
        Progress {
            reviewed: 0,
            total: 0,
        },
        |acc, p| Progress {
            reviewed: acc.reviewed + p.reviewed,
            total: acc.total + p.total,
        },
    );
    let count = format!(" {}/{}", progress.reviewed, progress.total);
    // Review mark, space.
    let title_width = width.saturating_sub(2 + count.len());
    let title = truncate_right(&group.title, title_width);
    let pad = title_width.saturating_sub(title.chars().count());
    Line::from(vec![
        progress_mark(progress, &app.palette),
        Span::raw(" "),
        Span::styled(title, Style::new().fg(app.palette.cyan).bold()),
        Span::raw(" ".repeat(pad)),
        Span::raw(count).dim(),
    ])
}

/// One file's row: status, review mark, fold, path and line counts.
fn file_line(app: &App, idx: usize, width: usize) -> Line<'static> {
    let p = app.palette;
    let file = &app.diff.files[idx];
    let (added, removed) = file.stats();
    let stats = format!(" +{added} -{removed}");
    let fold = if app.collapsed[idx] { "▸" } else { " " };
    // Under the file that leads to it, in its layer's tree.
    let guide = match app.file_flow(idx).map(|flow| flow.branch) {
        Some(Branch::Child { last: false }) => "├ ",
        Some(Branch::Child { last: true }) => "└ ",
        _ => "",
    };
    // Status letter, space, review mark, fold marker, space, guide.
    let path_width = width.saturating_sub(5 + guide.chars().count() + stats.chars().count());
    let path = truncate_left(file.path(), path_width);
    let (dir, name) = match path.rfind('/') {
        Some(i) => path.split_at(i + 1),
        None => ("", path.as_str()),
    };
    let pad = path_width.saturating_sub(path.chars().count());
    Line::from(vec![
        Span::styled(file.status.label(), status_style(file.status, &p)),
        Span::raw(" "),
        progress_mark(app.file_progress(idx), &p),
        Span::raw(format!("{fold} ")),
        Span::styled(guide, Style::new().fg(p.faint)),
        Span::raw(dir.to_string()).dim(),
        if app.diff.is_plumbing_file(idx) {
            Span::styled(name.to_string(), Style::new().fg(p.magenta))
        } else {
            Span::raw(name.to_string())
        },
        Span::raw(" ".repeat(pad)),
        Span::styled(format!(" +{added}"), Style::new().fg(p.green)),
        Span::styled(format!(" -{removed}"), Style::new().fg(p.red)),
    ])
}

/// Keeps the end of a path, which is the part that tells files apart.
fn truncate_left(path: &str, width: usize) -> String {
    let len = path.chars().count();
    if len <= width {
        return path.to_string();
    }
    if width == 0 {
        return String::new();
    }
    let tail: String = path.chars().skip(len - (width - 1)).collect();
    format!("…{tail}")
}

/// Draws the rows from `scroll` on, and returns where each one went.
fn render_body(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    highlighter: &mut Highlighter,
    scroll: usize,
) -> Vec<(Row, Rect)> {
    let p = app.palette;
    let mut drawn = Vec::new();
    // A tour has nothing to review: its menu is all there is.
    if app.is_tour() {
        return drawn;
    }
    if app.rows.is_empty() {
        let text = match &app.commits {
            Some(look) if look.loading.is_some() => " Loading the commit…",
            Some(_) => " This commit changes no files.",
            None => " No changes to review.",
        };
        frame.render_widget(Paragraph::new(text).dim(), area);
        return drawn;
    }
    let selection = app.selection();
    let mut y = area.y;
    for (idx, row) in app.rows.iter().enumerate().skip(scroll) {
        if y >= area.bottom() {
            break;
        }
        // The cursor's character on a code row, unless lines are selected.
        let at = (idx == app.cursor && app.focus == Focus::Diff && selection.is_none())
            .then(|| app.cursor_bytes())
            .flatten();
        let lines = row_lines(app, *row, highlighter, at);
        let row_area = Rect {
            y,
            height: (lines.len() as u16).min(area.bottom() - y),
            ..area
        };
        y += row_area.height;
        let mut paragraph = Paragraph::new(lines);
        let selected = match (*row, selection) {
            (Row::Line { file, hunk, line }, Some((f, h, start, end))) => {
                (file, hunk) == (f, h) && (start..=end).contains(&line)
            }
            _ => false,
        };
        if selected {
            paragraph = paragraph.style(Style::new().bg(p.selection));
        } else if idx == app.cursor && app.focus == Focus::Diff {
            paragraph = paragraph.style(Style::new().bg(p.cursor));
        }
        frame.render_widget(paragraph, row_area);
        drawn.push((*row, row_area));
    }
    drawn
}

/// Whether a comment on a live hunk covers this line.
fn is_commented(app: &App, file: usize, hunk: usize, line: usize) -> bool {
    let id = &app.hunk(file, hunk).id;
    app.review
        .comments()
        .iter()
        .any(|c| c.hunk == *id && (c.start..=c.end).contains(&line))
}

/// A row as drawn: one line, or several for a diff line or comment that
/// wraps (as many as `App::row_height` counts).
fn row_lines(
    app: &App,
    row: Row,
    highlighter: &mut Highlighter,
    at: Option<Range<usize>>,
) -> Vec<Line<'static>> {
    match row {
        // Reviewed hunks fade out so what's left to read stands out.
        Row::Line { file, hunk, line } if app.is_reviewed(file, hunk) => {
            diff_line(app, highlighter, file, hunk, line, at)
                .into_iter()
                .map(|l| l.patch_style(Style::new().dim()))
                .collect()
        }
        Row::Line { file, hunk, line } => diff_line(app, highlighter, file, hunk, line, at),
        Row::Context { file, hunk, no } => context_line(app, highlighter, file, hunk, no, at),
        Row::Comment { id, line, .. } => comment_line(app, id, line),
        row => vec![row_line(app, row)],
    }
}

/// A row that always fits on one line, cut off at the pane's edge.
fn row_line(app: &App, row: Row) -> Line<'static> {
    let p = app.palette;
    match row {
        Row::Group { group, line } => {
            let header = app.group_header(group);
            let Some((is_title, text)) = header.get(line).cloned() else {
                return Line::default();
            };
            let style = if is_title {
                Style::new().fg(p.magenta).bold()
            } else {
                Style::new().italic()
            };
            let mut spans = vec![
                Span::styled("▌ ", Style::new().fg(p.magenta)),
                Span::styled(text, style),
            ];
            // How far this step is, after its title; a commit isn't reviewed.
            if line == 0 && !app.in_commits() {
                let progress = app.group_progress(group);
                spans.push(if progress.is_complete() {
                    let next = if group + 1 < app.pages().len() {
                        " · ]f next step"
                    } else {
                        ""
                    };
                    Span::styled(
                        format!("  ✓ {0} of {0} · all good{next}", progress.total),
                        Style::new().fg(p.green),
                    )
                } else {
                    Span::raw(format!(
                        "  {} of {} hunks",
                        progress.reviewed, progress.total
                    ))
                    .dim()
                });
            }
            Line::from(spans)
        }
        Row::File { file } => {
            let f = &app.diff.files[file];
            let collapsed = app.collapsed[file];
            let mut spans = vec![
                Span::raw(if collapsed { "▸" } else { "▾" }),
                Span::styled(
                    format!(" {} ", f.status.label()),
                    status_style(f.status, &app.palette).reversed(),
                ),
                Span::raw(" "),
                Span::styled(
                    f.display_path(),
                    Style::new().bold().add_modifier(Modifier::UNDERLINED),
                ),
                Span::raw(" "),
                progress_mark(app.file_progress(file), &app.palette),
            ];
            // Only a file that's nothing but plumbing says so up here; plumbing
            // in a file with more to it shows on its hunks.
            if app.diff.is_plumbing_file(file) {
                spans.push(Span::raw(" "));
                spans.push(plumbing_badge(&app.palette));
            }
            if f.is_binary {
                spans.push(Span::raw(" (binary)").dim());
            } else if collapsed {
                spans.push(
                    Span::raw(format!(" ({} lines folded · za to unfold)", f.line_count())).dim(),
                );
            }
            Line::from(spans)
        }
        Row::Hunk { file, hunk } => {
            let header = &app.hunk(file, hunk).header;
            // The line ranges, then what the hunk is in: the definition from
            // the file's text, or git's own guess after the `@@`.
            let ranges = match header.match_indices("@@").nth(1) {
                Some((i, _)) => &header[..i + 2],
                None => header.as_str(),
            };
            let reviewed = app.is_reviewed(file, hunk);
            let mut spans = vec![
                if reviewed {
                    Span::styled("✓ ", Style::new().fg(p.green).bold())
                } else {
                    Span::raw("  ")
                },
                Span::styled(ranges.to_string(), Style::new().fg(p.cyan)),
            ];
            if let Some(scope) = app.diff.hunk_scope(file, hunk) {
                spans.push(Span::raw(" "));
                spans.push(Span::styled(scope, Style::new().bold()));
            }
            // A layer above changes lines this hunk adds.
            let later = app.changed_later_in(file, hunk);
            if !later.is_empty() {
                spans.push(Span::styled(
                    format!("  ↑ changed later in {}", later.join(", ")),
                    Style::new().fg(p.blue).italic(),
                ));
                spans.push(Span::raw(" · gu").dim());
            }
            // Plumbing in a file with more to it: marked on the hunk, and
            // folded to this header until opened.
            if app.diff.is_plumbing(file, hunk) && !app.diff.is_plumbing_file(file) {
                let style = Style::new().fg(p.magenta).italic();
                if app.is_hunk_folded(file, hunk) {
                    let h = app.hunk(file, hunk);
                    let count = |kind| {
                        h.lines
                            .iter()
                            .filter(|l| l.kind == kind && !l.content.trim().is_empty())
                            .count()
                    };
                    let (added, removed) = (count(LineKind::Added), count(LineKind::Removed));
                    spans.push(Span::styled(
                        format!("  ▸ plumbing +{added} −{removed}"),
                        style,
                    ));
                    spans.push(Span::raw(" · za to unfold").dim());
                    let line = Line::from(spans);
                    return if reviewed {
                        line.patch_style(Style::new().dim())
                    } else {
                        line
                    };
                }
                spans.push(Span::styled("  ▾ plumbing", style));
            }
            let (above, below) = app.hidden_around(file, hunk);
            let mut hidden = Vec::new();
            if above > 0 {
                hidden.push(format!("[e {above} above"));
            }
            if below > 0 {
                hidden.push(format!("]e {below} below"));
            }
            if above > 0 || below > 0 {
                hidden.push("ze function".to_string());
            }
            if !hidden.is_empty() && app.diff.context_source(file).is_some() {
                spans.push(Span::raw(format!("  ⋯ {}", hidden.join(" · "))).dim());
            }
            let line = Line::from(spans);
            if reviewed {
                line.patch_style(Style::new().dim())
            } else {
                line
            }
        }
        Row::Plumbing { file, hunk, start } => {
            let h = app.hunk(file, hunk);
            let end = app.run_at(file, hunk, start).map_or(start + 1, |r| r.end);
            let lines = &h.lines[start..end.min(h.lines.len())];
            let count = |kind| {
                lines
                    .iter()
                    .filter(|l| l.kind == kind && !l.content.trim().is_empty())
                    .count()
            };
            let (added, removed) = (count(LineKind::Added), count(LineKind::Removed));
            let line = Line::from(vec![
                Span::raw(" ".repeat(app.code_column().saturating_sub(2))),
                Span::styled(
                    format!("▸ plumbing +{added} −{removed}"),
                    Style::new().fg(p.magenta).italic(),
                ),
                Span::raw(format!(" · {} lines folded · za to unfold", lines.len())).dim(),
            ]);
            if app.is_reviewed(file, hunk) {
                line.patch_style(Style::new().dim())
            } else {
                line
            }
        }
        Row::Line { .. } | Row::Context { .. } | Row::Comment { .. } => {
            unreachable!("drawn by row_lines")
        }
    }
}

/// The tag on a file that only changes imports, exports or a lockfile.
fn plumbing_badge(p: &Palette) -> Span<'static> {
    Span::styled(" Plumbing ", Style::new().fg(p.magenta).reversed())
}

/// Puts `gutter` before the first line of `text`, wrapped to the room left
/// after it, and `hang` (as wide) before the rest.
fn hanging(
    app: &App,
    gutter: Vec<Span<'static>>,
    hang: Vec<Span<'static>>,
    text: Vec<Span<'static>>,
) -> Vec<Line<'static>> {
    hanging_in(app.viewport_width, gutter, hang, text)
}

/// [`hanging`] in a pane `width` columns wide.
fn hanging_in(
    width: usize,
    gutter: Vec<Span<'static>>,
    hang: Vec<Span<'static>>,
    text: Vec<Span<'static>>,
) -> Vec<Line<'static>> {
    let column: usize = gutter.iter().map(|s| s.content.chars().count()).sum();
    wrap_spans(text, width.saturating_sub(column))
        .into_iter()
        .enumerate()
        .map(|(i, chunk)| {
            let mut spans = if i == 0 { gutter.clone() } else { hang.clone() };
            spans.extend(chunk);
            Line::from(spans)
        })
        .collect()
}

/// Hard-wraps styled text every `room` chars, splitting spans where they
/// cross a break. A `room` of 0 means no wrapping.
fn wrap_spans(spans: Vec<Span<'static>>, room: usize) -> Vec<Vec<Span<'static>>> {
    let mut lines = vec![Vec::new()];
    if room == 0 {
        lines[0] = spans;
        return lines;
    }
    let mut used = 0;
    for span in spans {
        let mut rest: &str = &span.content;
        while !rest.is_empty() {
            if used == room {
                lines.push(Vec::new());
                used = 0;
            }
            let take = rest
                .char_indices()
                .nth(room - used)
                .map_or(rest.len(), |(i, _)| i);
            let (head, tail) = rest.split_at(take);
            used += head.chars().count();
            lines
                .last_mut()
                .expect("lines is never empty")
                .push(Span::styled(head.to_string(), span.style));
            rest = tail;
        }
    }
    lines
}

fn comment_line(app: &App, id: u64, line: usize) -> Vec<Line<'static>> {
    let p = app.palette;
    let Some(comment) = app.review.comment(id) else {
        return vec![Line::default()];
    };
    let text = comment.text.lines().nth(line).unwrap_or("").to_string();
    // The `┃` lines up with the change bar, so the text starts past the code's column.
    let indent = Span::raw(" ".repeat(app.code_column() - 2));
    let lead = if line == 0 { "┃ ✎ " } else { "┃   " };
    let gutter = vec![
        indent.clone(),
        Span::styled(lead, Style::new().fg(p.yellow)),
    ];
    let hang = vec![indent, Span::styled("┃   ", Style::new().fg(p.yellow))];
    let mut spans = Vec::new();
    if line == 0 {
        spans.push(Span::raw(app.outdated_label(comment)).italic());
        spans.push(Span::styled(
            app.changed_later_label(comment),
            Style::new().fg(p.blue).italic(),
        ));
    }
    spans.extend(highlighted(vec![(Style::new().fg(p.yellow), text)], app));
    let lines = hanging(app, gutter, hang, spans);
    if app.is_outdated(comment) {
        lines
            .into_iter()
            .map(|l| l.patch_style(Style::new().dim()))
            .collect()
    } else {
        lines
    }
}

fn diff_line(
    app: &App,
    highlighter: &mut Highlighter,
    file: usize,
    hunk: usize,
    line: usize,
    at: Option<Range<usize>>,
) -> Vec<Line<'static>> {
    diff_line_in(app, highlighter, file, hunk, line, at, app.viewport_width)
}

/// [`diff_line`] wrapped to a pane `width` columns wide.
fn diff_line_in(
    app: &App,
    highlighter: &mut Highlighter,
    file: usize,
    hunk: usize,
    line: usize,
    at: Option<Range<usize>>,
    width: usize,
) -> Vec<Line<'static>> {
    let p = app.palette;
    let l = app.line(file, hunk, line);
    let w = app.gutter_width;
    let no = |n: Option<u32>| n.map_or_else(|| " ".repeat(w), |n| format!("{n:>w$}"));
    let marker = if is_commented(app, file, hunk, line) {
        Span::styled("┃", Style::new().fg(p.yellow))
    } else {
        Span::raw(" ")
    };
    // The change shows only in the gutter: a coloured bar, and the changed
    // side's line number in the same colour. The code keeps its syntax colours.
    let change = match l.kind {
        LineKind::Added => Some(p.green),
        LineKind::Removed => Some(p.red),
        LineKind::Context | LineKind::NoNewline => None,
    };
    let number_style = |side_changed: bool| match change {
        Some(color) if side_changed => Style::new().fg(color),
        _ => Style::new().dim(),
    };
    let bar = match change {
        Some(color) => Span::styled("▌", Style::new().fg(color)),
        // With removals hidden, a thin mark where lines went with nothing in their place.
        None if !app.show_removals && app.removed_above(file, hunk, line) => {
            Span::styled("▔", Style::new().fg(p.red))
        }
        None => Span::raw(" "),
    };
    let text_style = match l.kind {
        LineKind::NoNewline => Style::new().dim().italic(),
        _ => Style::new(),
    };
    // A layer above rewrites or takes out this line.
    let later = if app.is_changed_later(file, hunk, line) {
        Span::styled("↑", Style::new().fg(p.blue).bold())
    } else {
        Span::raw(" ")
    };
    let gutter = vec![
        marker.clone(),
        Span::styled(no(l.old_no), number_style(l.kind == LineKind::Removed)),
        Span::raw(" "),
        Span::styled(no(l.new_no), number_style(l.kind == LineKind::Added)),
        later,
        bar.clone(),
        Span::raw(" "),
    ];
    // Wrapped code continues under itself, with the marker and bar running down.
    let hang_bar = if change.is_some() {
        bar.clone()
    } else {
        Span::raw(" ")
    };
    let hang = vec![
        marker,
        Span::raw(" ".repeat(2 * w + 2)),
        hang_bar,
        Span::raw(" "),
    ];
    let segments = match highlighter.line(&app.diff, file, hunk, line) {
        [] => vec![(text_style, l.content.clone())],
        segments => segments.to_vec(),
    };
    // What changed within the line, word by word, gets a tint behind it.
    let changes = app.diff.word_changes(file, hunk, line);
    let segments = emphasize(segments, changes, highlighter.emphasis(l.kind));
    let segments = with_cursor(segments, at);
    let segments = segments
        .into_iter()
        .map(|(style, text)| (style, text.replace('\t', "    ")))
        .collect();
    hanging_in(width, gutter, hang, highlighted(segments, app))
}

/// Splits `segments` where `ranges` (byte offsets into their joined text)
/// start and end, and patches `style` onto the parts inside them.
fn emphasize(segments: Vec<Segment>, ranges: &[Range<usize>], style: Style) -> Vec<Segment> {
    if ranges.is_empty() {
        return segments;
    }
    let mut out = Vec::new();
    let mut start = 0;
    for (seg_style, text) in segments {
        let end = start + text.len();
        let mut cuts: Vec<usize> = ranges
            .iter()
            .flat_map(|r| [r.start, r.end])
            .filter(|&c| c > start && c < end && text.is_char_boundary(c - start))
            .collect();
        cuts.sort_unstable();
        cuts.dedup();
        let mut from = start;
        for to in cuts.into_iter().chain([end]) {
            let inside = ranges.iter().any(|r| r.start <= from && to <= r.end);
            let piece = text[from - start..to - start].to_string();
            out.push((
                if inside {
                    seg_style.patch(style)
                } else {
                    seg_style
                },
                piece,
            ));
            from = to;
        }
        start = end;
    }
    out
}

/// A line of the file shown as extra context next to a hunk: numbered on
/// both sides, with a dotted bar to tell it from the diff's own lines.
fn context_line(
    app: &App,
    highlighter: &mut Highlighter,
    file: usize,
    hunk: usize,
    no: u32,
    at: Option<Range<usize>>,
) -> Vec<Line<'static>> {
    let p = app.palette;
    let Some((_, side)) = app.diff.context_source(file) else {
        return vec![Line::default()];
    };
    let h = app.hunk(file, hunk);
    let (old_no, new_no) = context_numbers(h, side, no, is_above(h, side, no));
    let w = app.gutter_width;
    let number = |n: Option<u32>| n.map_or_else(|| " ".repeat(w), |n| format!("{n:>w$}"));
    let bar = Span::styled("┊", Style::new().fg(p.muted));
    let gutter = vec![
        Span::raw(" "),
        Span::raw(number(old_no)).dim(),
        Span::raw(" "),
        Span::raw(number(new_no)).dim(),
        Span::raw(" "),
        bar.clone(),
        Span::raw(" "),
    ];
    let hang = vec![Span::raw(" ".repeat(2 * w + 3)), bar, Span::raw(" ")];
    let text = context_text(&app.diff, file, no).unwrap_or("");
    let segments = match highlighter.source_line(&app.diff, file, no) {
        [] => vec![(Style::new(), text.to_string())],
        segments => segments.to_vec(),
    };
    let segments = with_cursor(segments, at);
    let segments = segments
        .into_iter()
        .map(|(style, text)| (style, text.replace('\t', "    ")))
        .collect();
    hanging(app, gutter, hang, highlighted(segments, app))
}

/// Draws the cursor's character (bytes `at` of the line) reversed; on an
/// empty line, a reversed blank after it.
fn with_cursor(mut segments: Vec<Segment>, at: Option<Range<usize>>) -> Vec<Segment> {
    let Some(at) = at else { return segments };
    let style = Style::new().add_modifier(Modifier::REVERSED);
    if at.is_empty() {
        segments.push((style, " ".to_string()));
        return segments;
    }
    emphasize(segments, &[at], style)
}

/// The file view's file, which side of the diff it is, and the definitions
/// around the cursor.
fn render_file_crumbs(frame: &mut Frame, area: Rect, app: &App, view: &FileView) {
    let p = app.palette;
    let no = view.line_no();
    let scopes = match view.file {
        Some(file) => app.diff.scopes_at(file, view.side, no),
        None => scope::by_indentation(&view.lines, no),
    };
    let side = match view.side {
        Side::New => "new",
        Side::Old => "old",
    };
    let mut spans = vec![
        Span::raw(" "),
        Span::styled(view.path.clone(), Style::new().bold()),
        Span::styled(format!(" ({side})"), Style::new().fg(p.muted)),
    ];
    for s in scopes {
        spans.push(Span::styled(" › ", Style::new().fg(p.muted)));
        spans.push(Span::raw(s.label));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// A whole file, from its scroll line down: numbers and the diff's marks in
/// the gutter, the code unwrapped and scrolled sideways to keep the cursor in
/// sight.
fn render_file_view(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    view: &FileView,
    highlighter: &mut Highlighter,
) -> Option<(u16, u16)> {
    let p = app.palette;
    let width = view.lines.len().to_string().len();
    let gutter_width = (width + 4) as u16;
    let [gutter_area, text_area] =
        Layout::horizontal([Constraint::Length(gutter_width), Constraint::Min(0)]).areas(area);
    let old = view.side == Side::Old;
    let (own, other) = if old {
        (p.red, p.green)
    } else {
        (p.green, p.red)
    };
    let cursor_at = app.file_view_cursor();
    let mut gutter = Vec::new();
    let mut text = Vec::new();
    for i in view.scroll..view.lines.len().min(view.scroll + area.height as usize) {
        let mark = match view.marks.get(i).copied().flatten() {
            Some(Mark::Changed) => Span::styled("▌", Style::new().fg(own)),
            Some(Mark::Modified) => Span::styled("▌", Style::new().fg(p.yellow)),
            Some(Mark::Gap) => Span::styled("▔", Style::new().fg(other)),
            None => Span::raw(" "),
        };
        let number_style = match view.marks.get(i).copied().flatten() {
            Some(Mark::Changed) => Style::new().fg(own),
            Some(Mark::Modified) => Style::new().fg(p.yellow),
            _ => Style::new().dim(),
        };
        gutter.push(Line::from(vec![
            Span::styled(format!(" {:>width$} ", i + 1), number_style),
            mark,
            Span::raw(" "),
        ]));
        let line = &view.lines[i];
        let segments = match highlighter.file_line(&view.path, old, &view.lines, i) {
            [] => vec![(Style::new(), line.clone())],
            segments => segments.to_vec(),
        };
        let here = i == view.caret.line;
        let segments = with_cursor(segments, if here { cursor_at.clone() } else { None });
        let segments = segments
            .into_iter()
            .map(|(style, text)| (style, text.replace('\t', "    ")))
            .collect();
        let mut line = Line::from(highlighted(segments, app));
        if here {
            line = line.style(Style::new().bg(p.cursor));
        }
        text.push(line);
    }
    // Sideways, as far as it takes to show the cursor, with a little room after it.
    let room = text_area.width as usize;
    let before: usize = view.lines.get(view.caret.line).map_or(0, |line| {
        let column = view.cursor_column();
        line.chars()
            .take(column)
            .map(|c| if c == '\t' { 4 } else { 1 })
            .sum()
    });
    let left = if room > 0 && before + 1 > room.saturating_sub(4) {
        before + 5 - room
    } else {
        0
    };
    frame.render_widget(Paragraph::new(gutter), gutter_area);
    frame.render_widget(Paragraph::new(text).scroll((0, left as u16)), text_area);
    let row = view.caret.line.checked_sub(view.scroll)?;
    let across = before.checked_sub(left)?;
    (row < area.height as usize && across < room)
        .then(|| (text_area.x + across as u16, area.y + row as u16))
}

/// Where the cursor's character sits on screen in the diff: the row it's on,
/// then down and across as many wrapped lines as the code before it fills.
fn diff_cursor_cell(app: &App, drawn: &[(Row, Rect)]) -> Option<(u16, u16)> {
    let row = app.rows.get(app.cursor)?;
    let (_, rect) = drawn.iter().find(|(r, _)| r == row)?;
    let spot = app.cursor_spot().ok()?;
    let room = (rect.width as usize).checked_sub(app.code_column())?;
    let before = display_width(spot.text.get(..spot.column).unwrap_or(&spot.text));
    let y = rect.y + (before / room.max(1)) as u16;
    let x = rect.x + (app.code_column() + before % room.max(1)) as u16;
    (y < rect.bottom()).then_some((x, y))
}

/// How many columns `text` takes once drawn: tabs are four.
fn display_width(text: &str) -> usize {
    text.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

/// The path of the file under the cursor and the definitions around it,
/// outermost first: `src/output.rs › impl Output › fn truncate(…)`.
fn render_breadcrumbs(frame: &mut Frame, area: Rect, app: &App) {
    let p = app.palette;
    let Some(row) = app.current_row() else { return };
    let Some(file) = row.file() else {
        let title = app.page_label(app.page);
        frame.render_widget(
            Paragraph::new(Line::from(Span::raw(format!(" {title}")).dim())),
            area,
        );
        return;
    };
    let scopes: Vec<String> = match row {
        Row::Line { file, hunk, line }
        | Row::Plumbing {
            file,
            hunk,
            start: line,
        } => app
            .diff
            .scopes(file, hunk, line)
            .into_iter()
            .map(|s| s.label)
            .collect(),
        Row::Hunk { file, hunk } => {
            let line = app
                .hunk(file, hunk)
                .lines
                .iter()
                .position(|l| l.kind != LineKind::Context)
                .unwrap_or(0);
            if app.hunk(file, hunk).lines.is_empty() {
                Vec::new()
            } else {
                app.diff
                    .scopes(file, hunk, line)
                    .into_iter()
                    .map(|s| s.label)
                    .collect()
            }
        }
        Row::Context { file, no, .. } => {
            app.diff
                .context_source(file)
                .map_or_else(Vec::new, |(_, side)| {
                    app.diff
                        .scopes_at(file, side, no)
                        .into_iter()
                        .map(|s| s.label)
                        .collect()
                })
        }
        Row::Group { .. } | Row::File { .. } | Row::Comment { .. } => Vec::new(),
    };
    let path = app.diff.files[file].path().to_string();
    let width = area.width as usize;
    // Outer scopes give way first when it doesn't fit, then the path's head.
    let mut scopes = scopes;
    let len = |scopes: &[String]| {
        path.chars().count() + 2 + scopes.iter().map(|s| s.chars().count() + 3).sum::<usize>()
    };
    while scopes.len() > 1 && len(&scopes) > width {
        if scopes[0] == "…" {
            scopes.remove(1);
        } else {
            scopes[0] = "…".to_string();
        }
    }
    let separator = || Span::styled(" › ", Style::new().fg(p.muted));
    let room = width.saturating_sub(len(&scopes) - path.chars().count());
    let mut spans = vec![
        Span::raw(" "),
        Span::raw(truncate_left(&path, room.max(8))).dim(),
    ];
    for (i, scope) in scopes.iter().enumerate() {
        spans.push(separator());
        let innermost = i + 1 == scopes.len();
        spans.push(Span::styled(
            scope.clone(),
            if innermost {
                Style::new().bold()
            } else {
                Style::new()
            },
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// Questions about the code and their answers, with the question being
/// typed at the bottom. The latest exchange shows from its question down,
/// and `C-e` / `C-y` scroll from there.
fn render_ask_panel(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    highlighter: &mut Highlighter,
    docked_right: bool,
) {
    let p = app.palette;
    let typing = matches!(app.mode, Mode::Ask { .. });
    let border = if typing {
        Style::new().fg(p.magenta)
    } else {
        Style::new().fg(p.muted)
    };
    // Docked right it's set off by a line on its left; under the diff, on top.
    let borders = if docked_right {
        Borders::LEFT
    } else {
        Borders::TOP
    };
    let hint = if typing {
        " Enter ask · Alt-Enter newline · Esc cancel "
    } else {
        " a ask · C-e/C-y scroll · X clear · A/Esc hide "
    };
    let block = Block::new()
        .borders(borders)
        .border_style(border)
        .title(Span::styled(
            " Ask Claude ",
            Style::new().fg(p.magenta).bold(),
        ))
        .title(Span::raw("· reads the whole repository ").dim())
        .title_bottom(Line::from(hint).dim());
    let inner = block.inner(area);
    clear(frame, area, &app.palette);
    frame.render_widget(block, area);
    let inner = Rect {
        x: inner.x + 1,
        width: inner.width.saturating_sub(1),
        ..inner
    };
    let width = inner.width as usize;

    // The question being typed, at the bottom.
    let mut conversation_area = inner;
    if let Mode::Ask { target, input } = &app.mode {
        let (lines, (x, y)) =
            wrap_input(input.text(), input.cursor(), width.saturating_sub(2).max(1));
        let shown = lines.len().clamp(1, MAX_COMMENT_BOX_LINES as usize);
        let height = (shown as u16 + 3).min(inner.height);
        let box_area = Rect {
            y: inner.bottom() - height,
            height,
            ..inner
        };
        conversation_area.height -= height;
        let location = format!(
            "{}{}",
            target.location,
            target
                .scopes
                .last()
                .map_or(String::new(), |s| format!(" {s}"))
        );
        let input_block = Block::bordered()
            .border_style(Style::new().fg(p.magenta))
            .title(Span::styled(
                truncate_right(&format!(" {location} "), width.saturating_sub(2)),
                Style::new().fg(p.cyan),
            ));
        let field = input_block.inner(box_area);
        frame.render_widget(input_block, box_area);
        let skip = (y + 1).saturating_sub(field.height as usize);
        let placeholder = input.text().is_empty();
        let text: Vec<Line> = if placeholder {
            vec![Line::from("Ask what a line does, why it changed, who calls it…").dim()]
        } else {
            lines.into_iter().skip(skip).map(Line::from).collect()
        };
        frame.render_widget(Paragraph::new(text), field);
        frame.set_cursor_position((field.x + x as u16, field.y + (y - skip) as u16));
    }

    let mut lines: Vec<Line> = Vec::new();
    let mut latest = 0;
    for entry in &app.ask.entries {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        latest = lines.len();
        lines.push(Line::from(Span::styled(
            truncate_right(&entry.location, width),
            Style::new().fg(p.cyan),
        )));
        for text in wrap_words(&entry.question, width.saturating_sub(2)) {
            lines.push(Line::from(vec![
                Span::styled("│ ", Style::new().fg(p.magenta)),
                Span::raw(text).bold(),
            ]));
        }
        match &entry.answer {
            Answer::Pending => {
                let elapsed = app
                    .ask
                    .running
                    .map_or(0, |job| job.started.elapsed().as_secs());
                let started = app
                    .ask
                    .running
                    .map_or_else(std::time::Instant::now, |job| job.started);
                lines.push(
                    Line::from(format!("{} reading the code… {elapsed}s", spinner(started))).dim(),
                );
            }
            Answer::Done(text) => {
                lines.extend(markdown::render(text, width, &p, &mut |tag, source| {
                    highlighter.snippet(tag, source)
                }));
            }
            Answer::Failed(error) => {
                for piece in wrap_words(&format!("error: {error}"), width) {
                    lines.push(Line::from(Span::styled(piece, Style::new().fg(p.red))));
                }
            }
            Answer::Cancelled => lines.push(Line::from("cancelled").dim().italic()),
        }
    }
    if lines.is_empty() {
        for text in wrap_words(
            "Point at a line, a selection or a hunk and press a to ask about it.",
            width,
        ) {
            lines.push(Line::from(text).dim());
        }
    }
    let height = conversation_area.height as usize;
    // Everything fits: show it all. Otherwise from the latest question.
    let base = if lines.len() <= height {
        0
    } else {
        latest.min(lines.len() - height)
    };
    let max_scroll = lines.len().saturating_sub(height + base);
    app.ask.scroll = app.ask.scroll.min(max_scroll);
    let first = base + app.ask.scroll;
    frame.render_widget(
        Paragraph::new(lines).scroll((first as u16, 0)),
        conversation_area,
    );
}

/// The review summed up, with its verdict: how much was looked at, what
/// was said, and the keys to approve, request changes or hand over.
fn render_verdict(frame: &mut Frame, area: Rect, app: &App) -> Rect {
    let p = app.palette;
    let width = 84.min(area.width.saturating_sub(4));
    let inner_width = width.saturating_sub(4) as usize;
    let progress = app.progress();
    let stats = app.line_stats();
    let mut lines: Vec<Line> = Vec::new();

    let to_go = progress.total - progress.reviewed;
    let headline = if progress.total > 0 && to_go == 0 {
        format!("All {} hunks reviewed ✓", progress.total)
    } else {
        format!("{to_go} of {} hunks to go", progress.total)
    };
    let headline_style = if to_go == 0 {
        Style::new().fg(p.green).bold()
    } else {
        Style::new().bold()
    };
    lines.push(Line::from(Span::styled(headline, headline_style)));
    lines.push(Line::from(
        Span::raw(truncate_right(&app.title, inner_width)).dim(),
    ));
    lines.push(Line::default());

    lines.push(Line::from(Span::raw("WHAT YOU WENT THROUGH").dim().bold()));
    lines.push(stacked_bar(
        stats,
        inner_width.saturating_sub(10),
        &app.palette,
    ));
    let total = stats.total().max(1);
    let row = |label: &str, note: &str, count: usize, color: Color| {
        let bar_width = inner_width.saturating_sub(34).max(4);
        let filled = (count * bar_width).div_ceil(total).min(bar_width);
        Line::from(vec![
            Span::styled("■ ", Style::new().fg(color)),
            Span::raw(format!("{label:<11}")).bold(),
            Span::raw(format!("{note:<10}")).dim(),
            Span::raw(format!("{count:>5} lines  ")),
            Span::styled("━".repeat(filled), Style::new().fg(color)),
            Span::styled("━".repeat(bar_width - filled), Style::new().fg(p.muted)),
        ])
    };
    lines.push(row("Looks good", "by you", stats.good, p.green));
    lines.push(row("Read", "on screen", stats.read, p.blue));
    if stats.plumbing > 0 {
        lines.push(row("Plumbing", "folded", stats.plumbing, p.magenta));
    }
    lines.push(row("Not seen", "to go", stats.unseen, p.faint));
    lines.push(Line::default());

    let comments = app.review.comments().len();
    let plural = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    let chips = vec![
        Span::styled(
            format!(" {} of {} hunks good ", progress.reviewed, progress.total),
            Style::new().reversed(),
        ),
        Span::raw(" "),
        Span::styled(
            format!(" {} in your review ", plural(comments, "comment")),
            Style::new().fg(p.yellow).reversed(),
        ),
    ];
    lines.push(Line::from(chips));
    lines.push(Line::default());

    lines.push(Line::from(
        Span::raw(format!(
            "YOUR VERDICT, WITH YOUR {}",
            plural(comments, "COMMENT").to_uppercase()
        ))
        .dim()
        .bold(),
    ));
    let verdict = app.review.verdict();
    let message_lines: Vec<Line> = match (&app.mode, verdict) {
        (Mode::VerdictMessage { input }, _) => {
            let (rows, _) = wrap_input(
                input.text(),
                input.cursor(),
                inner_width.saturating_sub(2).max(1),
            );
            rows.into_iter()
                .map(|r| Line::from(format!("│ {r}")))
                .collect()
        }
        (_, Some(v)) if !v.message.trim().is_empty() => {
            wrap_words(&v.message, inner_width.saturating_sub(2))
                .into_iter()
                .map(|r| Line::from(format!("│ {r}")))
                .collect()
        }
        _ => vec![Line::from("│ m: say something to the author (optional for an approval)").dim()],
    };
    let message_top = lines.len();
    lines.extend(message_lines);
    let button = |key: &str, label: &str, kind: VerdictKind, color: Color| {
        let chosen = verdict.is_some_and(|v| v.kind == kind);
        let style = if chosen {
            Style::new().fg(p.on_accent).bg(color).bold()
        } else {
            Style::new().fg(color)
        };
        let mark = if chosen { "● " } else { "" };
        Span::styled(format!(" [{key}] {mark}{label} "), style)
    };
    lines.push(Line::default());
    lines.push(Line::from(vec![
        button(
            "r",
            "Request changes",
            VerdictKind::RequestChanges,
            p.yellow,
        ),
        Span::raw("  "),
        button("c", "Comment", VerdictKind::Comment, p.blue),
        Span::raw("  "),
        button("a", "Approve", VerdictKind::Approve, p.green),
    ]));
    lines.push(Line::default());
    let hand_over = match &app.pull_request {
        Some(pr) => format!(
            "p posts the verdict and {} to PR #{} as one review. Or hand {} to an agent: Y copies them as `path:line` and what you wrote.",
            match comments {
                1 => "your comment".to_string(),
                n => format!("your {n} comments"),
            },
            pr.number,
            if comments == 1 { "it" } else { "them" }
        ),
        None => format!(
            "Or hand all {} to an agent: Y copies them as `path:line` and what you wrote. e exports them with the verdict.",
            plural(comments, "comment")
        ),
    };
    for text in wrap_words(&hand_over, inner_width) {
        lines.push(Line::from(text).dim());
    }

    let height = (lines.len() as u16 + 2).min(area.height.saturating_sub(2));
    let rect = centered(area, width, height);
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(p.cyan).bold())
        .title(Span::styled(" Verdict ", Style::new().bold()))
        .title_bottom(
            Line::from(if app.pull_request.is_some() {
                " a/r/c verdict · m message · x clear · p post to GitHub · Y copy · Esc close "
            } else {
                " a/r/c verdict · m message · x clear · Y copy for agent · e export · Esc close "
            })
            .dim(),
        );
    let inner = block.inner(rect);
    let inner = Rect {
        x: inner.x + 1,
        width: inner.width.saturating_sub(2),
        ..inner
    };
    clear(frame, rect, &app.palette);
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines), inner);
    if let Mode::VerdictMessage { input } = &app.mode {
        let (_, (x, y)) = wrap_input(
            input.text(),
            input.cursor(),
            inner_width.saturating_sub(2).max(1),
        );
        let y = inner.y + (message_top + y) as u16;
        if y < inner.bottom() {
            frame.set_cursor_position((inner.x + 2 + x as u16, y));
        }
    }
    rect
}

/// One bar for everything changed: reviewed, read, plumbing and not seen yet, with
/// the share looked at after it.
fn stacked_bar(stats: LineStats, width: usize, p: &Palette) -> Line<'static> {
    let total = stats.total().max(1);
    let good = stats.good * width / total;
    let read = (stats.good + stats.read) * width / total - good;
    let plumbing = (stats.good + stats.read + stats.plumbing) * width / total - good - read;
    let rest = width - good - read - plumbing;
    Line::from(vec![
        Span::styled("█".repeat(good), Style::new().fg(p.green)),
        Span::styled("█".repeat(read), Style::new().fg(p.blue)),
        Span::styled("█".repeat(plumbing), Style::new().fg(p.magenta)),
        Span::styled("░".repeat(rest), Style::new().fg(p.muted)),
        Span::raw(format!(" {:>3}% seen", stats.seen_percent())).bold(),
    ])
}

const MAX_COMMENT_BOX_LINES: u16 = 8;

fn comment_box_area(app: &App, body: Rect) -> Option<Rect> {
    let Mode::Comment { input, .. } = &app.mode else {
        return None;
    };
    let (lines, _) = wrap_input(
        input.text(),
        input.cursor(),
        body.width.saturating_sub(2) as usize,
    );
    let height = (lines.len() as u16).clamp(1, MAX_COMMENT_BOX_LINES) + 2;
    let height = height.min(body.height.saturating_sub(1));
    Some(Rect {
        y: body.bottom() - height,
        height,
        ..body
    })
}

/// Returns where the text cursor goes.
fn render_comment_box(frame: &mut Frame, area: Rect, app: &App) -> (u16, u16) {
    let p = app.palette;
    let Mode::Comment { target, input } = &app.mode else {
        return (area.x, area.y);
    };
    let title = match *target {
        CommentTarget::New {
            file,
            hunk,
            start,
            end,
        } => {
            let h = app.hunk(file, hunk);
            let numbers: Vec<u32> = h.lines[start..=end]
                .iter()
                .filter_map(|l| l.new_no.or(l.old_no))
                .collect();
            let range = match (numbers.iter().min(), numbers.iter().max()) {
                (Some(a), Some(b)) if a != b => format!(":{a}-{b}"),
                (Some(a), _) => format!(":{a}"),
                _ => String::new(),
            };
            format!(" Comment on {}{range} ", app.diff.files[file].path())
        }
        CommentTarget::Edit { .. } => " Edit comment (empty deletes it) ".to_string(),
    };
    let block = Block::bordered()
        .border_style(Style::new().fg(p.yellow))
        .title(Span::styled(title, Style::new().bold()))
        .title_bottom(
            Line::from(" Enter save · Alt-Enter newline · C-o $EDITOR · Esc cancel ").dim(),
        );
    let inner = block.inner(area);
    clear(frame, area, &app.palette);
    frame.render_widget(block, area);

    let (lines, (x, y)) = wrap_input(input.text(), input.cursor(), inner.width as usize);
    // Scroll so the cursor's line is visible once the text outgrows the box.
    let skip = (y + 1).saturating_sub(inner.height as usize);
    let visible: Vec<Line> = lines.into_iter().skip(skip).map(Line::from).collect();
    frame.render_widget(Paragraph::new(visible), inner);
    let cursor = (inner.x + x as u16, inner.y + (y - skip) as u16);
    frame.set_cursor_position(cursor);
    cursor
}

/// Breaks input text into rows of at most `width` chars, hard-wrapping long
/// lines, and finds the cursor's `(column, row)` among them.
fn wrap_input(text: &str, cursor: usize, width: usize) -> (Vec<String>, (usize, usize)) {
    let width = width.max(1);
    let mut rows = vec![String::new()];
    let mut position = None;
    let full = |rows: &Vec<String>| rows.last().is_some_and(|r| r.chars().count() == width);
    for (i, ch) in text.chars().enumerate() {
        if ch != '\n' && full(&rows) {
            rows.push(String::new());
        }
        if i == cursor {
            position = Some((rows.last().map_or(0, |r| r.chars().count()), rows.len() - 1));
        }
        match ch {
            '\n' => rows.push(String::new()),
            ch => rows.last_mut().expect("rows is never empty").push(ch),
        }
    }
    let position = position.unwrap_or_else(|| {
        if full(&rows) {
            rows.push(String::new());
        }
        (rows.last().map_or(0, |r| r.chars().count()), rows.len() - 1)
    });
    (rows, position)
}

fn render_status(frame: &mut Frame, area: Rect, app: &App, pending: &str) {
    let p = app.palette;
    let prompt = match &app.mode {
        Mode::Command { input } => Some((':', input)),
        Mode::Search { input } => Some(('/', input)),
        _ => None,
    };
    if let Some((prefix, input)) = prompt {
        let text = format!("{prefix}{}", input.text());
        frame.render_widget(Paragraph::new(text), area);
        let x = 1 + input.cursor() as u16;
        frame.set_cursor_position((area.x + x.min(area.width.saturating_sub(1)), area.y));
        return;
    }
    let mode = match (&app.mode, app.focus) {
        (Mode::Visual { .. }, _) => " VISUAL ",
        (Mode::Comment { .. }, _) => " COMMENT ",
        (Mode::Ask { .. }, _) => " ASK ",
        (Mode::VerdictMessage { .. }, _) => " VERDICT ",
        _ if app.show_verdict => " VERDICT ",
        _ if app.arch.open => " ARCH ",
        _ if app.walkthrough.is_some() && app.is_tour() => " TOUR ",
        _ if app.walkthrough.is_some() => " WALKTHROUGH ",
        _ if app.language_prompt.is_some() => " LANGUAGE ",
        _ if app.dismiss_prompt.is_some() => " COPIED ",
        _ if app.ask.confirm_clear => " CLEAR ",
        _ if app.confirm_reset => " RESET ",
        _ if app.confirm_quit => " QUIT ",
        _ if app.confirm_post.is_some() => " POST ",
        _ if app.comments_menu.is_some() => " COMMENTS ",
        _ if app.file_finder.is_some() => " FIND ",
        _ if app.references.is_some() => " REFERENCES ",
        _ if app.theme_picker.is_some() => " THEME ",
        (_, Focus::Sidebar) if app.lists_commits() => " COMMITS ",
        (_, Focus::Sidebar) => " FILES ",
        _ => " NORMAL ",
    };
    let mode = if app.file_view.is_some() && mode == " NORMAL " {
        " FILE "
    } else {
        mode
    };
    let mut parts = vec![mode.to_string()];
    if app.arch.open {
        if let (Some(arch), Some(m)) = (app.arch.arch(), app.arch.current()) {
            let module = &arch.modules[m];
            parts.push(module.path.clone());
            parts.push(arch.layers[module.layer].name.clone());
        }
    } else if let Some(deck) = &app.walkthrough {
        parts.push(format!("slide {}/{}", deck.slide + 1, deck.slides.len()));
        parts.push(deck.current().title.trim().to_string());
    } else if let Some(view) = &app.file_view {
        parts.push(format!("{}:{}", view.path, view.line_no()));
        parts.push(format!("line {} of {}", view.line_no(), view.lines.len()));
    } else if let Some(row) = app.current_row() {
        let mut location = match row.file() {
            Some(file) => app.diff.files[file].display_path(),
            None => app.page_label(app.page),
        };
        if let Row::Line { file, hunk, line } = row {
            let l = app.line(file, hunk, line);
            if let Some(n) = l.new_no.or(l.old_no) {
                location.push_str(&format!(":{n}"));
            }
        }
        if let Row::Context { no, .. } = row {
            location.push_str(&format!(":{no}"));
        }
        parts.push(location);
        parts.push(app.page_position());
        if let (Some(file), Some(hunk)) = (row.file(), row.hunk()) {
            parts.push(format!(
                "hunk {}/{}",
                hunk + 1,
                app.diff.files[file].hunks.len()
            ));
        }
    }
    if let Some(status) = &app.lsp_status {
        parts.push(status.clone());
    }
    for (name, started) in &app.grammars.building {
        parts.push(format!("{} enabling {name}…", spinner(*started)));
    }
    let mut left = parts.join("  ");
    let pending = format!("{pending:>6}");
    let width = area.width as usize;
    let fits = |left: &str, right: &str| {
        left.chars().count() + pending.len() + right.chars().count() <= width
    };
    // Space goes to pending keys first, then a message, then the location
    // (also visible in the sidebar), and hints last.
    let (right, right_style) = match &app.message {
        Some(msg) => {
            let right = format!(" {msg} ");
            if !fits(&left, &right) {
                left = mode.to_string();
            }
            let style = if msg.starts_with("error:") {
                Style::new().fg(p.red)
            } else {
                Style::new()
            };
            (right, style.bold())
        }
        None => {
            let hints = match app.mode {
                Mode::Visual { .. } => " c comment  a ask  y copy  Esc cancel ",
                // The boxes list their own keys.
                Mode::Comment { .. } | Mode::Ask { .. } | Mode::VerdictMessage { .. } => " ",
                _ if app.show_verdict
                    || app.theme_picker.is_some()
                    || app.comments_menu.is_some()
                    || app.references.is_some()
                    || app.file_finder.is_some()
                    || app.hover.is_some() =>
                {
                    " "
                }
                _ if app.dismiss_prompt.is_some()
                    || app.language_prompt.is_some()
                    || app.ask.confirm_clear
                    || app.confirm_reset
                    || app.confirm_quit
                    || app.confirm_post.is_some() =>
                {
                    " "
                }
                _ if app.arch.open && app.arch.views().len() > 1 => {
                    " ? help  Tab next view  Enter focus  o diff  q close "
                }
                _ if app.arch.open && app.arch.focus.is_some() => {
                    " ? help  Enter go there  Backspace back  o diff  s functions  q bands "
                }
                _ if app.arch.open => {
                    " ? help  Enter focus  o diff  r reviewed  f filter  s functions  q close "
                }
                _ if app.walkthrough.is_some() => {
                    " ? help  l next  h previous  r reviewed  Enter go there  q close "
                }
                _ if app.file_view.is_some() => {
                    " ? help  ]c [c changes  / search  Enter nvim  q back to the diff "
                }
                _ if app.commits.as_ref().is_some_and(|look| look.quits) => {
                    " ? help  ]l [l commits  ]f [f files  gf its files  q quit "
                }
                _ if app.in_commits() => {
                    " ? help  ]l [l commits  ]f [f files  gf its files  q back to the review "
                }
                _ if !app.show_removals => {
                    " removals hidden: - to show  ? help  r review  c comment  a ask  q quit "
                }
                _ => {
                    " ? help  r review  c comment  a ask  [e ]e ze context  S verdict  ]u unreviewed  q quit "
                }
            };
            let hints = if fits(&left, hints) { hints } else { " " };
            (hints.to_string(), Style::new().dim())
        }
    };
    let used = left.chars().count() + pending.len() + right.chars().count();
    let line = Line::from(vec![
        Span::raw(left).bold(),
        Span::raw(" ".repeat(width.saturating_sub(used))),
        Span::raw(pending).dim(),
        Span::styled(right, right_style),
    ]);
    frame.render_widget(Paragraph::new(line).style(app.palette.bar()), area);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_boxes_above_the_symbol_or_below_when_there_is_no_room() {
        let area = Rect::new(0, 0, 100, 30);
        // Plenty of room above: the box ends on the row above the cell.
        assert_eq!(anchored(area, (10, 20), 40, 6), Rect::new(10, 14, 40, 6));
        // Near the top: it goes below instead.
        assert_eq!(anchored(area, (10, 2), 40, 6), Rect::new(10, 3, 40, 6));
        // Near the right edge: moved left to fit.
        assert_eq!(anchored(area, (90, 20), 40, 6), Rect::new(60, 14, 40, 6));
        // Taller than either side: cut to the larger one.
        assert_eq!(anchored(area, (10, 10), 40, 25), Rect::new(10, 11, 40, 19));
        // Nowhere with room for a box: in the middle.
        let tiny = Rect::new(0, 0, 100, 3);
        assert_eq!(anchored(tiny, (10, 1), 40, 3), centered(tiny, 40, 3));
    }

    #[test]
    fn draws_the_hover_box_over_the_symbol() {
        use crate::app::Action;
        use crate::app::test_support::sample_app;
        use crate::theme::Theme;
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = sample_app();
        let mut highlighter =
            Highlighter::new(Theme::terminal(), crate::appearance::Appearance::Dark);
        let mut anim = Animator::new(false);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        // Down to a line of code, then ask about it.
        app.update(Action::Down(3));
        app.update(Action::Hover);
        app.effect = None;
        app.finish_hover(Ok("fn a()\n\nDocs".into()), None);
        terminal
            .draw(|frame| render(frame, &mut app, &mut highlighter, &mut anim, ""))
            .unwrap();

        let (_, y) = app.cursor_cell.expect("the cursor is on screen");
        let buffer = terminal.backend().buffer();
        let row_text = |row: u16| -> String {
            (0..120)
                .map(|x| buffer[(x, row)].symbol().to_string())
                .collect()
        };
        // Near the top there's more room below, so the box starts on the row
        // right under the code line.
        // It starts left of the cursor if it would run off the right edge, so
        // the cursor's column is always under or over the box.
        let (x, _) = app.cursor_cell.unwrap();
        let top = row_text(y + 1);
        let left = top
            .chars()
            .position(|c| c == '┌')
            .expect("the box's corner");
        let right = top
            .chars()
            .position(|c| c == '┐')
            .expect("the box's corner");
        assert!((left..=right).contains(&(x as usize)), "{top}");
        assert!((y + 1..40).any(|row| row_text(row).contains("Docs")));
        assert!((y + 1..40).any(|row| row_text(row).contains("j/k scroll")));
    }

    #[test]
    fn counts_tabs_as_four_columns() {
        assert_eq!(display_width("a\tb"), 6);
    }

    #[test]
    fn paints_the_theme_and_lists_every_theme_in_the_picker() {
        use crate::app::Action;
        use crate::theme::Theme;
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new(
            String::new(),
            crate::diff::Diff::new(Vec::new()),
            Default::default(),
        );
        let mut highlighter =
            Highlighter::new(Theme::terminal(), crate::appearance::Appearance::Dark);
        let mut anim = Animator::new(false);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        app.set_theme(Theme::find("nord").unwrap());
        app.update(Action::PickTheme);
        terminal
            .draw(|frame| render(frame, &mut app, &mut highlighter, &mut anim, ""))
            .unwrap();

        let buffer = terminal.backend().buffer();
        let screen: String = buffer.content().iter().map(|c| c.symbol()).collect();
        for theme in THEMES {
            assert!(screen.contains(theme.name), "{}", theme.name);
        }
        // doom-nord's background, away from the bars and the picker.
        assert_eq!(buffer[(2, 10)].bg, Color::Rgb(0x2E, 0x34, 0x40));
    }

    #[test]
    fn draws_the_file_finder_in_narrow_and_wide_panes() {
        use crate::app::{Action, FinderAction, test_support::*};
        use crate::input::InputAction;
        use crate::repo_files::RepoFiles;
        use crate::theme::Theme;
        use ratatui::{Terminal, backend::TestBackend};

        for width in [50, 120] {
            let mut app = app_with(vec![file(
                "libs/shared/i18n-assets/en/locations.json",
                &[1],
            )]);
            let mut highlighter =
                Highlighter::new(Theme::terminal(), crate::appearance::Appearance::Dark);
            let mut anim = Animator::new(false);
            let mut terminal = Terminal::new(TestBackend::new(width, 14)).unwrap();
            app.update(Action::FindFile);
            app.finish_list_files(Ok(RepoFiles {
                paths: vec![
                    "libs/automation/hyperautomation/features/src/hooks/use-consume-location-state.ts".into(),
                    "README.md".into(),
                ],
                scoped: true,
            }));
            for c in "locat".chars() {
                app.finder_action(FinderAction::Input(InputAction::Insert(c)));
            }
            terminal
                .draw(|frame| render(frame, &mut app, &mut highlighter, &mut anim, ""))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let rows: Vec<String> = (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect();
            let shown = rows.concat();
            assert!(shown.contains("Files (scoped)"));
            assert!(shown.contains("› locat"));
            assert!(shown.contains("2/3"));
            assert!(shown.contains("locations.json"));
            assert!(shown.contains("location-state.ts"));
            assert!(!shown.contains("README"));
        }
    }

    #[test]
    fn offers_the_layer_toggle_only_with_a_config_and_groups_the_files() {
        use crate::app::{Action, test_support::*};
        use crate::theme::Theme;
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = app_with(vec![file("src/core/a.rs", &[1]), file("src/ui/b.rs", &[1])]);
        let mut highlighter =
            Highlighter::new(Theme::terminal(), crate::appearance::Appearance::Dark);
        let mut anim = Animator::new(false);
        let mut terminal = Terminal::new(TestBackend::new(120, 20)).unwrap();
        let mut rows = |app: &mut App| {
            terminal
                .draw(|frame| render(frame, app, &mut highlighter, &mut anim, ""))
                .unwrap();
            let buffer = terminal.backend().buffer();
            (0..buffer.area.height)
                .map(|y| {
                    (0..buffer.area.width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
        };
        assert!(!rows(&mut app).concat().contains("layers"));

        let project = crate::arch::Project::parse(
            "[[layer]]\nname = \"ui\"\nposition = 1\npaths = [\"src/ui/**\"]\n\n\
             [[layer]]\nname = \"core\"\nposition = 2\npaths = [\"src/core/**\"]\n",
        )
        .unwrap();
        app.set_arch_config(Some(project));
        assert!(rows(&mut app).concat().contains("L [ ] layers"));

        app.update(Action::ToggleByLayer);
        let shown = rows(&mut app);
        assert!(shown.concat().contains("L [x] layers"));
        // Only the sidebar's columns: the diff shows a file's path too.
        let at = |text: &str| {
            shown
                .iter()
                .position(|row| row.chars().take(36).collect::<String>().contains(text))
                .unwrap()
        };
        assert!(at(" ui ") < at("b.rs"));
        assert!(at("b.rs") < at(" core "));
        assert!(at(" core ") < at("a.rs"));
    }

    #[test]
    fn marks_where_the_change_starts_and_who_calls_each_file() {
        let app = crate::app::test_support::flowing_app_by_layer();
        let text = |line: Line| {
            line.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>()
        };
        assert!(text(file_line(&app, 2, 40)).contains(" src/ui/b.tsx"));
        assert!(text(file_line(&app, 0, 40)).contains("└ src/core/a.ts"));

        let mut app = app;
        let mut highlighter = Highlighter::new(
            crate::theme::Theme::terminal(),
            crate::appearance::Appearance::Dark,
        );
        let mut anim = Animator::new(false);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 20)).unwrap();
        terminal
            .draw(|frame| render(frame, &mut app, &mut highlighter, &mut anim, ""))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y: u16| -> String { (0..40).map(|x| buffer[(x, y)].symbol()).collect() };
        let entry = (0..20).map(row).find(|r| r.contains("b.tsx")).unwrap();
        assert!(entry.contains("▶"), "{entry}");
        let reached = (0..20).map(row).find(|r| r.contains("a.ts")).unwrap();
        assert!(!reached.contains("▶"), "{reached}");
    }

    #[test]
    fn draws_the_comments_list_and_the_dismiss_prompt() {
        use crate::app::Action;
        use crate::review::{Comment, ReviewState};
        use crate::theme::Theme;
        use ratatui::{Terminal, backend::TestBackend};

        let mut review = ReviewState::default();
        review.add_comment(Comment {
            id: 0,
            hunk: Default::default(),
            path: "src/lib.rs".into(),
            start: 0,
            end: 0,
            old_lines: None,
            new_lines: Some((4, 6)),
            code: Vec::new(),
            text: "why the lock?\nsecond line".into(),
        });
        let mut app = App::new(String::new(), crate::diff::Diff::new(Vec::new()), review);
        let mut highlighter =
            Highlighter::new(Theme::terminal(), crate::appearance::Appearance::Dark);
        let mut anim = Animator::new(false);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let mut screen = |app: &mut App| {
            terminal
                .draw(|frame| render(frame, app, &mut highlighter, &mut anim, ""))
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
        };

        app.update(Action::ListComments);
        let shown = screen(&mut app);
        assert!(shown.contains("Comments (1)"));
        assert!(shown.contains("src/lib.rs:4-6"));
        assert!(shown.contains("why the lock? …"));
        assert!(shown.contains("(outdated)"));
        assert!(shown.contains("dd dismiss"));

        app.update(Action::DeleteComment);
        let shown = screen(&mut app);
        assert!(shown.contains(" ✗ src/lib.rs"));
        assert!(shown.contains("dd confirm deletion"));
        app.update(Action::Down(1));
        assert!(screen(&mut app).contains("dd dismiss"));

        app.update(Action::CopyForAgent);
        assert!(screen(&mut app).contains("Copied the comment. Dismiss it now?"));
    }

    #[test]
    fn marks_what_a_layer_above_changes() {
        use crate::app::Action;
        use crate::app::test_support::{comment, stacked_fix_app};
        use crate::theme::Theme;
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = stacked_fix_app();
        app.update(Action::Down(6));
        comment(&mut app, "use 3");
        let mut highlighter =
            Highlighter::new(Theme::terminal(), crate::appearance::Appearance::Dark);
        let mut anim = Animator::new(false);
        let mut terminal = Terminal::new(TestBackend::new(70, 20)).unwrap();
        terminal
            .draw(|frame| render(frame, &mut app, &mut highlighter, &mut anim, ""))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect();
        let row = |text: &str| rows.iter().find(|r| r.contains(text)).unwrap().clone();
        assert!(row("@@ -0,0 +1,4 @@").contains("↑ changed later in Not committed yet"));
        assert!(row("    2").contains("↑▌"));
        assert!(!row("    1").contains("↑"));
        assert!(row("use 3").contains("(maybe addressed in Not committed yet)"));
    }

    #[test]
    fn draws_the_language_prompt_and_the_build_in_the_status_line() {
        use crate::app::EnableLanguage;
        use crate::theme::Theme;
        use ratatui::{Terminal, backend::TestBackend};

        let mut app = App::new(
            String::new(),
            crate::diff::Diff::new(Vec::new()),
            Default::default(),
        );
        let mut highlighter =
            Highlighter::new(Theme::terminal(), crate::appearance::Appearance::Dark);
        let mut anim = Animator::new(false);
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        let mut screen = |app: &mut App| {
            terminal
                .draw(|frame| render(frame, app, &mut highlighter, &mut anim, ""))
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>()
        };

        app.language_prompt = Some(EnableLanguage {
            name: "rust".into(),
            broken: None,
        });
        let shown = screen(&mut app);
        assert!(shown.contains("rust has no highlighting yet. Build its grammar now?"));
        assert!(shown.contains(" LANGUAGE "));
        app.language_prompt = Some(EnableLanguage {
            name: "rust".into(),
            broken: Some("wrong ABI".into()),
        });
        let shown = screen(&mut app);
        assert!(shown.contains("rust's grammar doesn't load. Build it again?"));
        assert!(shown.contains("wrong ABI"));

        app.answer_enable_language(true);
        let shown = screen(&mut app);
        assert!(!shown.contains("Build it again?"));
        assert!(shown.contains("enabling rust…"));
    }

    #[test]
    fn truncates_paths_from_the_left() {
        assert_eq!(truncate_left("src/main.rs", 20), "src/main.rs");
        assert_eq!(truncate_left("src/diff/git.rs", 8), "…/git.rs");
        assert_eq!(truncate_left("abc", 0), "");
    }

    #[test]
    fn truncates_titles_from_the_right() {
        assert_eq!(truncate_right("Core types", 20), "Core types");
        assert_eq!(truncate_right("Core types", 5), "Core…");
        assert_eq!(truncate_right("Core", 0), "");
    }

    #[test]
    fn wraps_spans_at_the_room_given() {
        let text = |lines: Vec<Vec<Span>>| -> Vec<String> {
            lines
                .iter()
                .map(|l| l.iter().map(|s| s.content.as_ref()).collect())
                .collect()
        };
        let spans = || vec![Span::raw("abcd"), Span::raw("éfg"), Span::raw("h")];
        assert_eq!(text(wrap_spans(spans(), 3)), ["abc", "déf", "gh"]);
        assert_eq!(text(wrap_spans(spans(), 0)), ["abcdéfgh"]);
        assert_eq!(text(wrap_spans(spans(), 8)), ["abcdéfgh"]);
        assert_eq!(text(wrap_spans(vec![], 4)), [""]);
        assert_eq!(
            wrap_spans(spans(), 3)[1].len(),
            2,
            "split where a span crosses a break"
        );
    }

    #[test]
    fn emphasizes_changed_ranges_across_segments() {
        let bold = Style::new().bold();
        let tint = Style::new().bg(Color::Red);
        let segments = vec![
            (bold, "let x".to_string()),
            (Style::new(), " = 16;".to_string()),
        ];
        let out = emphasize(segments, &[4..5, 8..10], tint);
        let pieces: Vec<(&str, bool)> = out
            .iter()
            .map(|(s, t)| (t.as_str(), s.bg == Some(Color::Red)))
            .collect();
        assert_eq!(
            pieces,
            [
                ("let ", false),
                ("x", true),
                (" = ", false),
                ("16", true),
                (";", false)
            ]
        );
        assert_eq!(
            out[1].0.add_modifier, bold.add_modifier,
            "keeps the syntax style under the tint"
        );
        assert_eq!(emphasize(vec![(bold, "x".into())], &[], tint).len(), 1);
    }

    #[test]
    fn wraps_input_and_tracks_the_cursor() {
        assert_eq!(wrap_input("", 0, 5), (vec![String::new()], (0, 0)));
        assert_eq!(wrap_input("abc", 3, 5), (vec!["abc".into()], (3, 0)));
        assert_eq!(
            wrap_input("abcdefg", 2, 5),
            (vec!["abcde".into(), "fg".into()], (2, 0))
        );
        assert_eq!(wrap_input("abcdefg", 6, 5).1, (1, 1));
        assert_eq!(
            wrap_input("ab\ncd", 2, 5),
            (vec!["ab".into(), "cd".into()], (2, 0))
        );
        assert_eq!(
            wrap_input("ab\n", 3, 5),
            (vec!["ab".into(), String::new()], (0, 1))
        );
        // A full last row puts an end-of-text cursor on a new row.
        assert_eq!(
            wrap_input("abcde", 5, 5),
            (vec!["abcde".into(), String::new()], (0, 1))
        );
    }
}
