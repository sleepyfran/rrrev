//! The walkthrough picker: saved walkthroughs to open, then new ones to
//! write, in a box in the middle of the screen.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Paragraph},
};

use super::super::{centered, clear, truncate_right};
use crate::app::App;

/// Draws the picker over `area`. Returns where it was drawn.
pub(in crate::ui) fn render_walkthrough_menu(frame: &mut Frame, area: Rect, app: &App) -> Rect {
    let p = app.palette;
    let Some(menu) = &app.walkthrough_menu else {
        return Rect::default();
    };
    let width = 72.min(area.width.saturating_sub(2));
    let inner_width = width.saturating_sub(2) as usize;
    let mut lines: Vec<Line> = Vec::new();
    if let Some(job) = app.walking {
        lines.push(
            Line::from(if app.is_tour() {
                format!(
                    " {} Writing a tour… {}s (:tour cancel stops it)",
                    super::super::spinner(job.started),
                    job.started.elapsed().as_secs()
                )
            } else {
                " Writing one now… (:walkthrough cancel stops it)".to_string()
            })
            .dim(),
        );
    }
    for (i, entry) in menu.entries.iter().enumerate() {
        let selected = i == menu.selected;
        let (label, detail) = app.menu_label(entry);
        let room = inner_width.saturating_sub(3);
        let label = truncate_right(&label, room);
        let mut spans = vec![
            Span::styled(
                if selected { " ▸ " } else { "   " },
                Style::new().fg(p.magenta),
            ),
            Span::raw(label.clone()),
        ];
        let left = room.saturating_sub(label.chars().count() + 2);
        if !detail.is_empty() && detail.chars().count() <= left {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(detail, Style::new().fg(p.muted)));
        }
        let line = Line::from(spans);
        lines.push(if selected {
            line.style(Style::new().bg(p.cursor).bold())
        } else {
            line
        });
    }
    let height = lines.len() as u16 + 2;
    let rect = centered(area, width, height);
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(p.magenta).bold())
        .title(Span::styled(
            if app.is_tour() {
                format!(" {} ", app.title)
            } else {
                " Walkthrough ".to_string()
            },
            Style::new().bold(),
        ))
        .title_bottom(
            Line::from(if app.is_tour() {
                " j/k move · Enter pick · : command · q quit "
            } else {
                " j/k move · Enter pick · Esc close "
            })
            .dim(),
        );
    let inner = block.inner(rect);
    let first = usize::from(app.is_walking_through());
    let scroll = (menu.selected + first + 1).saturating_sub(inner.height as usize);
    clear(frame, rect, &p);
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines).scroll((scroll as u16, 0)), inner);
    rect
}
