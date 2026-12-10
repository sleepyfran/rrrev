//! The architecture view on screen: the bands, one per layer with the
//! modules as boxes, or the focus view, one module between what uses it and
//! what it uses. A panel at the bottom says in words what's selected.

use ratatui::{
    Frame,
    buffer::Buffer,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph, Wrap},
};

use super::{clear, spinner, truncate_left, truncate_right};
use crate::app::{App, ArchState, Column};
use crate::arch::layout::{BOX_HEIGHT, MAX_FUNCTION_ROWS, Mark, Routes, Tone, line_char};
use crate::arch::{Arch, Edge, EdgeStatus, Function, ModuleStatus};
use crate::theme::Palette;

/// Rows of the panel describing the selection.
const PANEL: u16 = 5;

pub(super) fn render_arch(frame: &mut Frame, area: Rect, app: &mut App) {
    let p = app.palette;
    clear(frame, area, &p);
    let message = match &app.arch.state {
        ArchState::Ready(_) => None,
        ArchState::NotLoaded => Some(("Not read yet".to_string(), p.faint)),
        ArchState::Loading { since, .. } => Some((
            format!(
                "{} Reading the architecture at both ends of the review… {}s",
                spinner(*since),
                since.elapsed().as_secs()
            ),
            p.faint,
        )),
        ArchState::Failed(e) => Some((format!("Couldn't read the architecture:\n\n{e}"), p.red)),
        ArchState::Missing => Some((
            format!(
                "No {} in this project.\n\nThe architecture view draws the review on the project's layers, so it needs to know them. Have your agent write the config: save the skill with\n\n  rrrev arch skill > ~/.claude/skills/rrrev-arch/SKILL.md\n\nask it to set up rrrev's architecture config, then :arch reload.\n\nq closes",
                crate::arch::config::PATH
            ),
            p.fg,
        )),
    };
    let title = match app.arch_scope_label() {
        Some(scope) => format!(" Architecture · {scope} "),
        None => " Architecture ".to_string(),
    };
    let title = Span::styled(title, Style::new().fg(p.magenta).bold());
    if let Some((text, color)) = message {
        let block = Block::new()
            .borders(Borders::ALL)
            .border_style(Style::new().fg(p.muted))
            .title(title);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let width = inner.width.min(80);
        let text_area = Rect {
            x: inner.x + (inner.width - width) / 2,
            y: inner.y + inner.height / 3,
            width,
            height: inner.height - inner.height / 3,
        };
        frame.render_widget(
            Paragraph::new(text)
                .style(Style::new().fg(color))
                .wrap(Wrap { trim: false }),
            text_area,
        );
        return;
    }

    let panel = PANEL + u16::from(function_note(app).is_some());
    let [diagram_area, panel_area] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(panel)]).areas(area);
    let in_focus = app.arch.focus.is_some();
    let subtitle = if in_focus {
        " · focus: what uses it ◀ ▶ what it uses ".to_string()
    } else {
        format!(" · {} (f) ", app.arch.filter.describe())
    };
    let tabs = view_tabs(app);
    let mut block = Block::new()
        .borders(Borders::TOP | Borders::LEFT | Borders::RIGHT)
        .border_style(Style::new().fg(p.muted))
        .title(title);
    let tabs_width = tabs.as_ref().map_or(0, Line::width);
    if let Some(tabs) = tabs {
        block = block.title(tabs);
    }
    block = block.title(Span::raw(subtitle.clone()).fg(p.faint));
    // What the colours mean, where there's room for it beside the title.
    let legend = Line::from(vec![
        Span::raw(" uses ").fg(p.cyan),
        Span::raw("· ").fg(p.muted),
        Span::raw("used by ").fg(p.magenta),
        Span::raw("· ").fg(p.muted),
        Span::raw("new use ").fg(p.green),
        Span::raw("· ").fg(p.muted),
        Span::raw("use removed ").fg(p.faint),
        Span::raw("· ").fg(p.muted),
        Span::raw("breaks layers ").fg(p.red),
    ]);
    if diagram_area.width as usize > legend.width() + tabs_width + subtitle.chars().count() + 20 {
        block = block.title(legend.right_aligned());
    }
    let inner = block.inner(diagram_area);
    frame.render_widget(block, diagram_area);
    if in_focus {
        render_focus(frame.buffer_mut(), inner, app);
    } else {
        render_bands(frame.buffer_mut(), inner, app);
    }
    render_panel(frame, panel_area, app);
}

/// The config's views as tabs, the one shown picked out, each with how many
/// of its modules the review changes, and the key that goes through them.
/// `None` with a single view.
fn view_tabs(app: &App) -> Option<Line<'static>> {
    let p = app.palette;
    let views = app.arch.views();
    if views.len() < 2 {
        return None;
    }
    let mut spans = vec![Span::raw(" ")];
    for (i, view) in views.iter().enumerate() {
        let text = format!(" {} {} ", view.name, view.arch.changed());
        spans.push(if i == app.arch.view {
            Span::raw(text).fg(p.bg).bg(p.magenta).bold()
        } else {
            Span::raw(text).fg(p.fg)
        });
    }
    spans.push(Span::raw(" Tab switches ").fg(p.faint));
    Some(Line::from(spans))
}

/// How a module's name and status are coloured.
fn status_color(status: ModuleStatus, p: &Palette) -> Color {
    match status {
        ModuleStatus::Added => p.green,
        ModuleStatus::Removed => p.red,
        ModuleStatus::Changed => p.yellow,
        ModuleStatus::Moved => p.blue,
        ModuleStatus::Unchanged => p.faint,
    }
}

fn tone_color(tone: Tone, p: &Palette) -> Color {
    match tone {
        Tone::Uses => p.cyan,
        Tone::UsedBy => p.magenta,
    }
}

/// What an edge's state adds to it, in words, if anything.
fn edge_note(edge: &Edge) -> Option<&'static str> {
    if !edge.allowed && edge.status != EdgeStatus::Removed {
        Some("breaks layers")
    } else {
        match edge.status {
            EdgeStatus::Added => Some("new use"),
            EdgeStatus::Removed => Some("use removed"),
            EdgeStatus::Kept => None,
        }
    }
}

fn edge_color(edge: &Edge, tone: Tone, p: &Palette) -> Color {
    if !edge.allowed && edge.status != EdgeStatus::Removed {
        p.red
    } else {
        match edge.status {
            EdgeStatus::Added => p.green,
            EdgeStatus::Removed => p.faint,
            EdgeStatus::Kept => tone_color(tone, p),
        }
    }
}

/// A module's second line: what the review does to it and how far its
/// review is.
fn status_line(app: &App, module: usize) -> String {
    let Some(arch) = app.arch.arch() else {
        return String::new();
    };
    let status = arch.modules[module].status;
    let progress = app.module_progress(module);
    if progress.total == 0 {
        status.word().to_string()
    } else if progress.is_complete() {
        format!("{} · reviewed", status.word())
    } else {
        format!(
            "{} · {}/{}",
            status.word(),
            progress.reviewed,
            progress.total
        )
    }
}

/// Draws a box at `rect`, clipped to `clip`, with a name and a status line.
#[allow(clippy::too_many_arguments)]
fn draw_box(
    buf: &mut Buffer,
    clip: Rect,
    (x, y): (u16, i32),
    width: u16,
    border: Style,
    thick: bool,
    name: &str,
    name_style: Style,
    second: &str,
    second_style: Style,
    extra: Vec<Line<'static>>,
    p: &Palette,
) {
    // Drawn whole on the side, then copied in for the rows inside `clip`,
    // so a box scrolled half out of view still shows its half.
    let height = BOX_HEIGHT + extra.len() as u16;
    let whole = Rect::new(0, 0, width, height);
    let mut scratch = Buffer::empty(whole);
    scratch.set_style(whole, p.base());
    let block = Block::new()
        .borders(Borders::ALL)
        .border_type(if thick {
            BorderType::Thick
        } else {
            BorderType::Plain
        })
        .border_style(border);
    let inner = block.inner(whole);
    ratatui::widgets::Widget::render(block, whole, &mut scratch);
    let room = inner.width.saturating_sub(2) as usize;
    let mut lines = vec![
        Line::from(Span::styled(truncate_left(name, room), name_style)),
        Line::from(Span::styled(truncate_right(second, room), second_style)),
    ];
    lines.extend(extra);
    let text = Rect {
        x: inner.x + 1,
        width: inner.width.saturating_sub(2),
        ..inner
    };
    ratatui::widgets::Widget::render(Paragraph::new(lines), text, &mut scratch);
    for row in 0..height {
        let sy = y + row as i32;
        if sy < clip.y as i32 || sy >= (clip.y + clip.height) as i32 {
            continue;
        }
        for col in 0..width {
            let sx = x + col;
            if sx >= clip.x + clip.width {
                break;
            }
            buf[(sx, sy as u16)] = scratch[(col, row)].clone();
        }
    }
}

fn render_bands(buf: &mut Buffer, area: Rect, app: &mut App) {
    let p = app.palette;
    if app.arch.bands(area.width).is_none() {
        return;
    }
    // Keep the selection on screen, with its layer's heading if there's room.
    if let Some(b) = app.arch.selected_box() {
        let bands = &app.arch.bands.as_ref().expect("laid out").3;
        let placed = &bands.boxes[b];
        let top = placed.y.saturating_sub(2);
        let bottom = placed.y + placed.height + 2;
        if top < app.arch.scroll {
            app.arch.scroll = top;
        } else if bottom > app.arch.scroll + area.height {
            app.arch.scroll = bottom.saturating_sub(area.height);
        }
    }
    let scroll = app.arch.scroll;
    let Some(arch) = app.arch.arch() else {
        return;
    };
    let bands = &app.arch.bands.as_ref().expect("laid out").3;
    let selected = app.arch.selected_box();
    let at = |x: u16, y: u16| -> Option<(u16, u16)> {
        let y = y.checked_sub(scroll)?;
        (x < area.width && y < area.height).then_some((area.x + x, area.y + y))
    };

    for band in &bands.bands {
        let Some((x, y)) = at(0, band.y) else {
            continue;
        };
        let name = &arch.layers[band.layer].name;
        let hidden = if band.hidden > 0 {
            format!(" {} more not shown ", band.hidden)
        } else {
            String::new()
        };
        let head = format!("── {name} ");
        let used = head.chars().count() + hidden.chars().count();
        let fill = "─".repeat((area.width as usize).saturating_sub(used + 1));
        let line = Line::from(vec![
            Span::raw("── ").fg(p.muted),
            Span::raw(format!("{name} ")).fg(p.fg).bold(),
            Span::raw(fill).fg(p.muted),
            Span::raw(hidden).fg(p.faint),
        ]);
        buf.set_line(x, y, &line, area.width);
        if band.shown == 0
            && let Some((x, y)) = at(3, band.y + 1)
        {
            buf.set_string(
                x,
                y,
                "nothing here in view · f shows more",
                Style::new().fg(p.faint),
            );
        }
    }

    let routes = selected
        .map(|s| Routes::new(arch, bands, s))
        .unwrap_or_default();
    for (&(x, y), &(bits, tone)) in &routes.lines {
        if let Some((sx, sy)) = at(x, y) {
            buf[(sx, sy)]
                .set_char(line_char(bits))
                .set_fg(tone_color(tone, &p));
        }
    }

    // How each box relates to the selection.
    let module = selected.map(|s| bands.boxes[s].module);
    let relation = |m: usize| -> Option<(Tone, &Edge)> {
        let s = module?;
        arch.uses_of(s)
            .find(|(n, _)| *n == m)
            .map(|(_, e)| (Tone::Uses, e))
            .or_else(|| {
                arch.users_of(s)
                    .find(|(n, _)| *n == m)
                    .map(|(_, e)| (Tone::UsedBy, e))
            })
    };
    let clip = area;
    for (i, placed) in bands.boxes.iter().enumerate() {
        let y = area.y as i32 + placed.y as i32 - scroll as i32;
        if y + (placed.height as i32) <= area.y as i32 || y >= (area.y + area.height) as i32 {
            continue;
        }
        let m = &arch.modules[placed.module];
        let is_selected = Some(i) == selected;
        let (border, thick) = if is_selected {
            (Style::new().fg(p.fg).bold(), true)
        } else if let Some((tone, edge)) = relation(placed.module) {
            (Style::new().fg(edge_color(edge, tone, &p)), false)
        } else if selected.is_some() {
            (Style::new().fg(p.muted), false)
        } else {
            (Style::new().fg(p.faint), false)
        };
        let mut name_style = Style::new().fg(if m.status == ModuleStatus::Unchanged {
            p.fg
        } else {
            status_color(m.status, &p)
        });
        if is_selected {
            name_style = name_style.bold();
        }
        if m.status == ModuleStatus::Removed {
            name_style = name_style.crossed_out();
        }
        let second = status_line(app, placed.module);
        let functions = function_lines(
            app.arch.functions_of(placed.module),
            bands.box_width.saturating_sub(4) as usize,
            0,
            MAX_FUNCTION_ROWS,
            None,
            &|_| false,
            &p,
        );
        draw_box(
            buf,
            clip,
            (area.x + placed.x, y),
            bands.box_width,
            border,
            thick,
            &m.label,
            name_style,
            &second,
            Style::new().fg(p.faint),
            functions,
            &p,
        );
    }

    for (&(x, y), &(c, mark)) in &routes.marks {
        if let Some((sx, sy)) = at(x, y) {
            let color = match mark {
                Mark::Joint(tone) => tone_color(tone, &p),
                Mark::Arrow(tone, status, allowed) => {
                    let edge = Edge {
                        from: 0,
                        to: 0,
                        status,
                        allowed,
                    };
                    edge_color(&edge, tone, &p)
                }
            };
            buf[(sx, sy)].set_char(c).set_fg(color);
        }
    }
}

/// Side boxes in the focus view take this many rows, gap included.
const SLOT: u16 = BOX_HEIGHT + 1;

fn render_focus(buf: &mut Buffer, area: Rect, app: &mut App) {
    let p = app.palette;
    let Some(focus) = app.arch.focus.clone() else {
        return;
    };
    let Some(arch) = app.arch.arch() else {
        return;
    };
    let (users, uses) = app.arch.columns(focus.center);
    let center = &arch.modules[focus.center];
    let functions = app.arch.functions_of(focus.center);
    let cursor = app.arch.selected_function();

    // Where the centre sits among the layers.
    let mut strip: Vec<Span> = Vec::new();
    for (i, layer) in arch.layers.iter().enumerate() {
        if i > 0 {
            strip.push(Span::raw(" ─ ").fg(p.muted));
        }
        if i == center.layer {
            strip.push(
                Span::raw(format!(" {} ", layer.name))
                    .fg(p.bg)
                    .bg(p.fg)
                    .bold(),
            );
        } else {
            strip.push(Span::raw(layer.name.clone()).fg(p.faint));
        }
    }
    buf.set_line(
        area.x + 1,
        area.y,
        &Line::from(strip),
        area.width.saturating_sub(2),
    );

    let body = Rect {
        y: area.y + 2,
        height: area.height.saturating_sub(2),
        ..area
    };
    if body.height < BOX_HEIGHT + 1 || body.width < 30 {
        return;
    }
    let width = ((body.width - 12) / 3).clamp(12, 34);
    let left_x = body.x + 1;
    let center_x = body.x + (body.width - width) / 2;
    let right_x = body.x + body.width - width - 1;
    let heading = |buf: &mut Buffer, x: u16, text: &str, color: Color| {
        buf.set_string(x, body.y, text, Style::new().fg(color).bold());
    };
    heading(
        buf,
        left_x,
        &format!("USED BY ({})", users.len()),
        p.magenta,
    );
    heading(buf, right_x, &format!("USES ({})", uses.len()), p.cyan);
    let slots_y = body.y + 1;
    let room = (body.height.saturating_sub(1) / SLOT).max(1) as usize;
    let first = |column: Column, len: usize| {
        let row = if focus.column == column { focus.row } else { 0 };
        if len <= room {
            0
        } else {
            row.saturating_sub(room - 1).min(len - room)
        }
    };

    // The centre's functions: as many as fit, scrolled to the highlighted
    // one, the last row saying what's left out when they don't all fit.
    let fits = (body.height.saturating_sub(1 + BOX_HEIGHT)) as usize;
    let rows = functions.len().min(fits);
    let window = if functions.len() > rows {
        rows.saturating_sub(1)
    } else {
        rows
    };
    let first_function = cursor
        .map_or(0, |c| c.saturating_sub(window.saturating_sub(1)))
        .min(functions.len().saturating_sub(window));
    let center_height = BOX_HEIGHT + rows as u16;
    let side_span = (room.min(users.len().max(uses.len()).max(1)) as u16 * SLOT).saturating_sub(1);
    let center_y = (slots_y + side_span.saturating_sub(center_height) / 2)
        .min((body.y + body.height).saturating_sub(center_height));
    let center_mid = center_y + 1;
    // The row a function is on in the centre box, if it's in view.
    let function_y = |f: usize| {
        (f >= first_function && f < first_function + window)
            .then(|| center_y + 3 + (f - first_function) as u16)
    };
    // Where a module using the centre points at: the rows of the functions
    // it calls, or the centre's name when it calls none of them.
    let targets = |m: usize| -> Vec<u16> {
        let ys: Vec<u16> = functions
            .iter()
            .enumerate()
            .filter(|(_, f)| f.used_by.contains(&m))
            .filter_map(|(i, _)| function_y(i))
            .collect();
        if ys.is_empty() { vec![center_mid] } else { ys }
    };
    // What's joined to what's highlighted: the modules calling the
    // highlighted function, or the functions the highlighted user calls.
    let highlighted_user = (focus.column == Column::UsedBy)
        .then(|| users.get(focus.row).copied())
        .flatten();
    let active_users: Vec<usize> = match (cursor, highlighted_user) {
        (Some(f), _) => functions[f].used_by.clone(),
        (_, Some(m)) if !functions.is_empty() => vec![m],
        _ => Vec::new(),
    };
    let called = |f: usize| highlighted_user.is_some_and(|m| functions[f].used_by.contains(&m));
    let dimmed = !functions.is_empty() && (cursor.is_some() || highlighted_user.is_some());

    let mut routes = Routes::default();
    let mut active = Routes::default();
    let mut marks: Vec<(u16, u16, char, Color)> = Vec::new();
    let mut side = |list: &[usize],
                    column: Column,
                    x: u16,
                    routes: &mut Routes,
                    active: &mut Routes,
                    marks: &mut Vec<(u16, u16, char, Color)>| {
        let start = first(column, list.len());
        let tone = if column == Column::UsedBy {
            Tone::UsedBy
        } else {
            Tone::Uses
        };
        let mut drawn = Vec::new();
        for (slot, &m) in list.iter().enumerate().skip(start).take(room) {
            let y = slots_y + (slot - start) as u16 * SLOT;
            drawn.push((slot, m, y));
        }
        if drawn.is_empty() {
            return drawn;
        }
        // A bus between the column and the centre, a line to each box, and
        // one from it to each row of the centre they point at.
        let bus = if column == Column::UsedBy {
            x + width + 2
        } else {
            x - 3
        };
        let center_edge = if column == Column::UsedBy {
            center_x - 1
        } else {
            center_x + width
        };
        let box_edge = if column == Column::UsedBy {
            x + width
        } else {
            x - 1
        };
        let ends: Vec<(usize, u16, Vec<u16>)> = drawn
            .iter()
            .map(|&(_, m, y)| {
                let to = if column == Column::UsedBy {
                    targets(m)
                } else {
                    vec![center_mid]
                };
                (m, y + 1, to)
            })
            .collect();
        let all_rows = ends
            .iter()
            .flat_map(|(_, mid, to)| to.iter().copied().chain([*mid]));
        let top = all_rows.clone().min().unwrap_or(center_mid);
        let bottom = all_rows.max().unwrap_or(center_mid);
        routes.path(&[(bus, top), (bus, bottom)], tone);
        let mut into: Vec<u16> = Vec::new();
        for (m, mid, to) in &ends {
            routes.path(&[(box_edge, *mid), (bus, *mid)], tone);
            for &y in to {
                routes.path(&[(bus, y), (center_edge, y)], tone);
                if !into.contains(&y) {
                    into.push(y);
                }
                if active_users.contains(m)
                    && (cursor.is_none() || function_y(cursor.unwrap_or(0)) == Some(y))
                {
                    active.path(
                        &[(box_edge, *mid), (bus, *mid), (bus, y), (center_edge, y)],
                        tone,
                    );
                }
            }
        }
        for ((_, m, _), (_, mid, _)) in drawn.iter().zip(&ends) {
            let edge = edge_between(arch, focus.center, *m, column);
            let mut color = edge.map_or(tone_color(tone, &p), |e| edge_color(e, tone, &p));
            if column == Column::UsedBy && dimmed && !active_users.contains(m) {
                color = p.muted;
            }
            let c = if column == Column::UsedBy {
                '─'
            } else {
                '▶'
            };
            marks.push((box_edge, *mid, c, color));
        }
        if column == Column::UsedBy {
            for y in into {
                let lit = !dimmed || active.lines.contains_key(&(center_edge, y));
                let color = if lit { tone_color(tone, &p) } else { p.muted };
                marks.push((center_edge, y, '▶', color));
            }
        }
        let more = list.len().saturating_sub(start + room);
        if more > 0 {
            let y = slots_y + room as u16 * SLOT - 1;
            if y < body.y + body.height {
                marks.push((x, y, '↓', p.faint));
                buf.set_string(x + 2, y, format!("{more} more"), Style::new().fg(p.faint));
            }
        }
        if start > 0 {
            buf.set_string(
                x + width.saturating_sub(10),
                body.y,
                format!("↑ {start} more"),
                Style::new().fg(p.faint),
            );
        }
        drawn
    };
    let left = side(
        &users,
        Column::UsedBy,
        left_x,
        &mut routes,
        &mut active,
        &mut marks,
    );
    let right = side(
        &uses,
        Column::Uses,
        right_x,
        &mut routes,
        &mut active,
        &mut marks,
    );
    let inside = |x: u16, y: u16| x < body.x + body.width && y < body.y + body.height;
    // The lines, with what's joined to the highlighted one drawn over the
    // rest, which greys out.
    for (&(x, y), &(bits, tone)) in &routes.lines {
        if !inside(x, y) {
            continue;
        }
        let lit = active.lines.get(&(x, y));
        let color = match lit {
            Some(_) => tone_color(tone, &p),
            None if dimmed && tone == Tone::UsedBy => p.muted,
            None => tone_color(tone, &p),
        };
        let bits = bits | lit.map_or(0, |(b, _)| *b);
        buf[(x, y)].set_char(line_char(bits)).set_fg(color);
    }

    let clip = body;
    let neighbour_box =
        |buf: &mut Buffer, m: usize, slot: usize, y: u16, x: u16, column: Column| {
            let module = &arch.modules[m];
            let highlighted = focus.column == column && focus.row == slot;
            let tone = if column == Column::UsedBy {
                Tone::UsedBy
            } else {
                Tone::Uses
            };
            let edge = edge_between(arch, focus.center, m, column);
            let color = edge.map_or(tone_color(tone, &p), |e| edge_color(e, tone, &p));
            let border = if highlighted {
                Style::new().fg(p.fg).bold()
            } else if column == Column::UsedBy && dimmed && !active_users.contains(&m) {
                Style::new().fg(p.muted)
            } else {
                Style::new().fg(color)
            };
            let mut second = format!(
                "{} · {}",
                arch.layers[module.layer].name,
                module.status.word()
            );
            if let Some(note) = edge.and_then(edge_note) {
                second = format!("{note} · {second}");
            }
            let name_style = Style::new().fg(if module.status == ModuleStatus::Unchanged {
                p.fg
            } else {
                status_color(module.status, &p)
            });
            draw_box(
                buf,
                clip,
                (x, y as i32),
                width,
                border,
                highlighted,
                &module.label,
                if highlighted {
                    name_style.bold()
                } else {
                    name_style
                },
                &second,
                Style::new().fg(if edge.is_some_and(|e| !e.allowed) {
                    p.red
                } else {
                    p.faint
                }),
                Vec::new(),
                &p,
            );
        };
    for &(slot, m, y) in &left {
        neighbour_box(buf, m, slot, y, left_x, Column::UsedBy);
    }
    for &(slot, m, y) in &right {
        neighbour_box(buf, m, slot, y, right_x, Column::Uses);
    }
    let highlighted = focus.column == Column::Center;
    let progress = status_line(app, focus.center);
    let lines = function_lines(
        functions,
        width.saturating_sub(4) as usize,
        first_function,
        rows,
        cursor,
        &called,
        &p,
    );
    draw_box(
        buf,
        clip,
        (center_x, center_y as i32),
        width,
        Style::new()
            .fg(if highlighted { p.fg } else { p.faint })
            .bold(),
        true,
        &center.label,
        Style::new().fg(status_color(center.status, &p)).bold(),
        &format!("{} · {progress}", arch.layers[center.layer].name),
        Style::new().fg(p.faint),
        lines,
        &p,
    );
    for (x, y, c, color) in marks {
        if x >= body.x && x < body.x + body.width && y >= body.y && y < body.y + body.height {
            buf[(x, y)].set_char(c).set_fg(color);
        }
    }
    if users.is_empty() {
        buf.set_string(
            left_x,
            slots_y + 1,
            "nothing uses it",
            Style::new().fg(p.faint),
        );
    }
    if uses.is_empty() {
        buf.set_string(
            right_x,
            slots_y + 1,
            "uses nothing in a layer",
            Style::new().fg(p.faint),
        );
    }
}

/// A box's rows for `functions`, `rows` of them from `first`, the last one
/// saying how many are left out when they don't all fit; `cursor` is
/// picked out, and the ones `called` says the highlighted module calls.
fn function_lines(
    functions: &[Function],
    room: usize,
    first: usize,
    rows: usize,
    cursor: Option<usize>,
    called: &dyn Fn(usize) -> bool,
    p: &Palette,
) -> Vec<Line<'static>> {
    if rows == 0 || functions.is_empty() {
        return Vec::new();
    }
    let cut = functions.len() > rows;
    let window = if cut { rows - 1 } else { rows };
    let mut lines: Vec<Line<'static>> = functions
        .iter()
        .enumerate()
        .skip(first)
        .take(window)
        .map(|(i, f)| {
            let (mark, color) = match f.status {
                ModuleStatus::Added => ('+', p.green),
                ModuleStatus::Removed => ('-', p.red),
                _ => ('~', p.yellow),
            };
            let mut text = Style::new().fg(if f.status == ModuleStatus::Removed {
                p.faint
            } else {
                p.fg
            });
            if f.status == ModuleStatus::Removed {
                text = text.crossed_out();
            }
            if called(i) {
                text = text.fg(p.magenta).bold();
            }
            let signature = truncate_right(&f.signature, room.saturating_sub(2));
            let mut line = Line::from(vec![
                Span::styled(format!("{mark} "), Style::new().fg(color)),
                Span::styled(signature, text),
            ]);
            if cursor == Some(i) {
                let pad = room.saturating_sub(line.width());
                line.spans.push(Span::raw(" ".repeat(pad)));
                line = line.bg(p.cursor).bold();
            }
            line
        })
        .collect();
    if cut {
        let above = first;
        let below = functions.len() - first - window;
        let text = match (above, below) {
            (0, n) => format!("… {n} more"),
            (n, 0) => format!("… {n} more above"),
            (a, b) => format!("… {a} above, {b} below"),
        };
        lines.push(Line::from(Span::styled(text, Style::new().fg(p.faint))));
    }
    lines
}

/// The edge between the centre and a module in one of its columns.
fn edge_between(arch: &Arch, center: usize, other: usize, column: Column) -> Option<&Edge> {
    match column {
        Column::UsedBy => arch
            .users_of(center)
            .find(|(m, _)| *m == other)
            .map(|(_, e)| e),
        _ => arch
            .uses_of(center)
            .find(|(m, _)| *m == other)
            .map(|(_, e)| e),
    }
}

/// The selection in words: its name, layer and status, what it uses and
/// what uses it, and anything against the layers' rules.
fn render_panel(frame: &mut Frame, area: Rect, app: &App) {
    let p = app.palette;
    let block = Block::new()
        .borders(Borders::ALL)
        .border_style(Style::new().fg(p.muted))
        .title_bottom(
            Line::from(format!(
                "{}{}",
                if app.arch.views().len() > 1 { " Tab next view ·" } else { "" },
                if app.arch.focus.is_some() {
                    " h/l sides · j/k move · Enter go there / the function's change · Backspace back · o file's diff · r reviewed · s functions · q bands "
                } else {
                    " hjkl move · Enter focus · o open its diff · r reviewed · f filter · s functions · q back to the diff "
                }
            ))
            .fg(p.faint)
            .right_aligned(),
        );
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let (Some(arch), Some(m)) = (app.arch.arch(), app.arch.current()) else {
        return;
    };
    let module = &arch.modules[m];
    let mut head = vec![
        Span::raw(module.label.clone())
            .fg(status_color(module.status, &p))
            .bold(),
        Span::raw(format!(
            " · {} · {}",
            arch.layers[module.layer].name,
            status_line(app, m)
        ))
        .fg(p.fg),
        Span::raw(format!("  {}", module.path)).fg(p.faint),
    ];
    if let Some(old) = &module.old_path {
        head.push(Span::raw(format!(" (was {old})")).fg(p.faint));
    }
    let list = |items: Vec<(usize, &Edge)>| -> Vec<Span<'static>> {
        let mut spans = Vec::new();
        for (i, (n, e)) in items.into_iter().enumerate() {
            if i > 0 {
                spans.push(Span::raw(", ").fg(p.faint));
            }
            spans.push(Span::raw(arch.modules[n].label.clone()).fg(p.fg));
            if let Some(note) = edge_note(e) {
                let color = edge_color(e, Tone::Uses, &p);
                spans.push(Span::raw(format!(" ({note})")).fg(color));
            }
        }
        if spans.is_empty() {
            spans.push(Span::raw("nothing").fg(p.faint));
        }
        spans
    };
    let mut uses = vec![Span::raw("uses: ").fg(p.cyan)];
    uses.extend(list(arch.uses_of(m).collect()));
    let mut used_by = vec![Span::raw("used by: ").fg(p.magenta)];
    used_by.extend(list(arch.users_of(m).collect()));
    let mut lines = vec![Line::from(head), Line::from(uses), Line::from(used_by)];
    lines.extend(function_note(app));
    frame.render_widget(Paragraph::new(lines), inner);
}

/// In the focus view, the function picked out in words and who calls it,
/// or the centre's functions the highlighted module calls.
fn function_note(app: &App) -> Option<Line<'static>> {
    let p = app.palette;
    let arch = app.arch.arch()?;
    let focus = app.arch.focus.as_ref()?;
    let functions = app.arch.functions_of(focus.center);
    let names = |modules: Vec<usize>| -> String {
        let mut labels: Vec<&str> = modules
            .iter()
            .map(|&m| arch.modules[m].label.as_str())
            .collect();
        labels.sort();
        labels.join(", ")
    };
    if let Some(f) = app.arch.selected_function() {
        let f = &functions[f];
        let callers = if f.used_by.is_empty() {
            Span::raw("no other module in the layers").fg(p.faint)
        } else {
            Span::raw(names(f.used_by.clone())).fg(p.fg)
        };
        return Some(Line::from(vec![
            Span::raw(format!("{} ", f.status.word())).fg(status_color(f.status, &p)),
            Span::raw(f.signature.clone()).fg(p.fg).bold(),
            Span::raw(" · called by: ").fg(p.magenta),
            callers,
            Span::raw(format!(" ({})", f.callers.describe())).fg(p.faint),
        ]));
    }
    if focus.column != Column::UsedBy || functions.is_empty() {
        return None;
    }
    let m = app.arch.focused()?;
    let called: Vec<&str> = functions
        .iter()
        .filter(|f| f.used_by.contains(&m))
        .map(|f| f.name.as_str())
        .collect();
    let center = &arch.modules[focus.center].label;
    Some(Line::from(if called.is_empty() {
        vec![
            Span::raw(format!(
                "calls none of the functions the review touches in {center}"
            ))
            .fg(p.faint),
        ]
    } else {
        vec![
            Span::raw(format!("calls in {center}: ")).fg(p.magenta),
            Span::raw(called.join(", ")).fg(p.fg),
        ]
    }))
}

#[cfg(test)]
mod demo {
    //! `RRREV_ARCH_DEMO=<repo> cargo test arch_demo -- --ignored --nocapture`
    //! draws the view on that repository's last commit, for eyeballing.
    use crate::anim::Animator;
    use crate::app::{App, ArchAction};
    use crate::diff::DiffSource;
    use crate::diff::git::{DiffSpec, GitSource};
    use crate::highlight::Highlighter;
    use crate::review::ReviewState;
    use ratatui::{Terminal, backend::TestBackend};

    fn draw(app: &mut App, width: u16, height: u16) -> String {
        let mut highlighter = Highlighter::new(app.theme, app.appearance);
        let mut anim = Animator::new(false);
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| crate::ui::render(frame, app, &mut highlighter, &mut anim, ""))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Asks the language servers who calls each function, as the main
    /// loop does, until they've all answered or a few minutes pass.
    fn resolve_calls(app: &mut App, workdir: &std::path::Path) {
        use std::collections::HashMap;
        use std::time::{Duration, Instant};
        let mut lsp = crate::lsp::Lsp::new(workdir, crate::languages::Registry::global());
        let mut calls = HashMap::new();
        let mut later = Vec::new();
        let queries = app.call_queries(|path| match lsp.server_for(path) {
            Some(index) => Ok(lsp.server(index).name.clone()),
            None => Err(lsp.why_none(path)),
        });
        for query in queries {
            crate::ask_calls(&mut lsp, app, &mut calls, query, 1);
        }
        let until = Instant::now() + Duration::from_secs(300);
        while (!calls.is_empty() || !later.is_empty()) && Instant::now() < until {
            for reply in lsp.poll() {
                if let Some(call) = calls.remove(&(reply.server, reply.id)) {
                    crate::take_calls(&mut lsp, app, reply, call, &mut later);
                }
            }
            if lsp.status().is_none() {
                let now = Instant::now();
                let (due, rest): (Vec<_>, Vec<_>) = later.drain(..).partition(|(at, _)| *at <= now);
                later = rest;
                for (_, call) in due {
                    let tries = call.tries + 1;
                    crate::ask_calls(&mut lsp, app, &mut calls, call.query, tries);
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        eprintln!(
            "calls left: {} asked, {} to ask again",
            calls.len(),
            later.len()
        );
    }

    #[test]
    #[ignore]
    fn arch_demo() {
        let Ok(repo) = std::env::var("RRREV_ARCH_DEMO") else {
            return;
        };
        let keys = std::env::var("RRREV_ARCH_KEYS").unwrap_or_default();
        let (w, h) = (150, 45);
        let source = GitSource::discover(&repo, DiffSpec::Last(1)).unwrap();
        let mut app = App::new(
            "demo".into(),
            source.load().unwrap(),
            ReviewState::default(),
        );
        app.update(crate::app::Action::OpenArch);
        app.effect = None;
        let project = crate::arch::Project::load(source.workdir())
            .unwrap()
            .unwrap();
        let (base, head) = source.arch_snapshots(None, &|p| project.covers(p)).unwrap();
        let job = match app.arch.state {
            crate::app::ArchState::Loading { job, .. } => job,
            _ => panic!(),
        };
        let views = crate::arch::ViewArch::compare_all(&project, &base, &head, &Default::default());
        app.finish_arch(job, Ok(Some(views)));
        if std::env::var("RRREV_ARCH_LSP").is_ok() {
            resolve_calls(&mut app, source.workdir());
        }
        draw(&mut app, w, h);
        for key in keys.chars() {
            let action = match key {
                'h' => ArchAction::Left,
                'l' => ArchAction::Right,
                'j' => ArchAction::Down,
                'k' => ArchAction::Up,
                'E' => ArchAction::Enter,
                'f' => ArchAction::Filter,
                'B' => ArchAction::Back,
                'q' => ArchAction::Close,
                'T' => ArchAction::NextView,
                _ => continue,
            };
            app.arch_action(action);
            draw(&mut app, w, h);
        }
        println!("{}", draw(&mut app, w, h));
    }
}
