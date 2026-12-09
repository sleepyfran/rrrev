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
use crate::arch::layout::{BOX_HEIGHT, Mark, Routes, Tone, line_char};
use crate::arch::{Arch, Edge, EdgeStatus, ModuleStatus};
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
    let title = Span::styled(" Architecture ", Style::new().fg(p.magenta).bold());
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

    let [diagram_area, panel_area] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(PANEL)]).areas(area);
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
    p: &Palette,
) {
    // Drawn whole on the side, then copied in for the rows inside `clip`,
    // so a box scrolled half out of view still shows its half.
    let whole = Rect::new(0, 0, width, BOX_HEIGHT);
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
    let lines = vec![
        Line::from(Span::styled(truncate_left(name, room), name_style)),
        Line::from(Span::styled(truncate_right(second, room), second_style)),
    ];
    let text = Rect {
        x: inner.x + 1,
        width: inner.width.saturating_sub(2),
        ..inner
    };
    ratatui::widgets::Widget::render(Paragraph::new(lines), text, &mut scratch);
    for row in 0..BOX_HEIGHT {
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
        let bands = &app.arch.bands.as_ref().expect("laid out").2;
        let placed = &bands.boxes[b];
        let top = placed.y.saturating_sub(2);
        let bottom = placed.y + BOX_HEIGHT + 2;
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
    let bands = &app.arch.bands.as_ref().expect("laid out").2;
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
        if y + (BOX_HEIGHT as i32) <= area.y as i32 || y >= (area.y + area.height) as i32 {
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
    let center_y = slots_y
        + (room.min(users.len().max(uses.len()).max(1)) as u16 * SLOT).saturating_sub(SLOT) / 2;
    let center_mid = center_y + 1;

    let mut routes = Routes::default();
    let mut marks: Vec<(u16, u16, char, Color)> = Vec::new();
    let mut side = |list: &[usize],
                    column: Column,
                    x: u16,
                    routes: &mut Routes,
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
        // A bus between the column and the centre, a line to each box.
        let bus = if column == Column::UsedBy {
            x + width + 2
        } else {
            x - 3
        };
        let mids: Vec<u16> = drawn.iter().map(|(_, _, y)| y + 1).collect();
        let top = mids
            .iter()
            .copied()
            .chain([center_mid])
            .min()
            .unwrap_or(center_mid);
        let bottom = mids
            .iter()
            .copied()
            .chain([center_mid])
            .max()
            .unwrap_or(center_mid);
        routes.path(&[(bus, top), (bus, bottom)], tone);
        for &mid in &mids {
            let edge_x = if column == Column::UsedBy {
                x + width
            } else {
                x - 1
            };
            routes.path(&[(edge_x, mid), (bus, mid)], tone);
        }
        let center_edge = if column == Column::UsedBy {
            center_x - 1
        } else {
            center_x + width
        };
        routes.path(&[(bus, center_mid), (center_edge, center_mid)], tone);
        for ((_, m, _), mid) in drawn.iter().zip(&mids) {
            let edge = edge_between(arch, focus.center, *m, column);
            let color = edge.map_or(tone_color(tone, &p), |e| edge_color(e, tone, &p));
            let arrow_x = if column == Column::UsedBy {
                x + width
            } else {
                x - 1
            };
            let c = if column == Column::UsedBy {
                '─'
            } else {
                '▶'
            };
            marks.push((arrow_x, *mid, c, color));
        }
        if column == Column::UsedBy {
            marks.push((center_x - 1, center_mid, '▶', tone_color(tone, &p)));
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
    let left = side(&users, Column::UsedBy, left_x, &mut routes, &mut marks);
    let right = side(&uses, Column::Uses, right_x, &mut routes, &mut marks);
    for (&(x, y), &(bits, tone)) in &routes.lines {
        if x < body.x + body.width && y < body.y + body.height {
            buf[(x, y)]
                .set_char(line_char(bits))
                .set_fg(tone_color(tone, &p));
        }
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
                    " h/l sides · j/k move · Enter go there / open its diff · Backspace back · o diff · r reviewed · q bands "
                } else {
                    " hjkl move · Enter focus · o open its diff · r reviewed · f filter · q back to the diff "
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
    let lines = vec![Line::from(head), Line::from(uses), Line::from(used_by)];
    frame.render_widget(Paragraph::new(lines), inner);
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
        let (base, head) = source.arch_snapshots(&|p| project.covers(p)).unwrap();
        let job = match app.arch.state {
            crate::app::ArchState::Loading { job, .. } => job,
            _ => panic!(),
        };
        let views = crate::arch::ViewArch::compare_all(&project, &base, &head, &Default::default());
        app.finish_arch(job, Ok(Some(views)));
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
