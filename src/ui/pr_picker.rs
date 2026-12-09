//! The `rrrev pr` picker: the open pull requests, narrowed down by what's
//! typed.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Style, Stylize},
    text::{Line, Span},
    widgets::Paragraph,
};

use super::truncate_right;
use crate::pr_picker::PrPicker;
use crate::theme::Palette;

/// How much of a title shows before the details get any room.
const TITLE_FIRST: usize = 50;

pub fn render_pr_picker(frame: &mut Frame, picker: &PrPicker, p: &Palette) {
    let area = frame.area();
    frame.buffer_mut().set_style(area, p.base());
    let area = Rect {
        x: area.x + 1,
        width: area.width.saturating_sub(2),
        ..area
    };
    let [title, query, _, list, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(area);

    let count = if picker.shown.len() == picker.prs.len() {
        format!("{} open", picker.prs.len())
    } else {
        format!("{} of {} open", picker.shown.len(), picker.prs.len())
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::raw("Review a pull request").bold(),
            Span::raw(format!("  {count}")).fg(p.muted),
        ])),
        title,
    );

    let text = picker.query.text();
    let prompt = Line::from(vec![
        Span::styled("› ", Style::new().fg(p.cyan).bold()),
        if text.is_empty() {
            Span::raw("type to narrow down by number, title, author or branch").fg(p.faint)
        } else {
            Span::raw(text.to_string())
        },
    ]);
    frame.render_widget(Paragraph::new(prompt), query);
    frame.set_cursor_position((
        (query.x + 2 + picker.query.cursor() as u16).min(query.right().saturating_sub(1)),
        query.y,
    ));

    let width = list.width as usize;
    let number_width = picker
        .prs
        .iter()
        .map(|pr| pr.number.to_string().len() + 1)
        .max()
        .unwrap_or(2);
    // The base most of them go into goes without saying.
    let mut bases: std::collections::HashMap<&str, usize> = Default::default();
    for pr in &picker.prs {
        *bases.entry(pr.base_ref_name.as_str()).or_default() += 1;
    }
    let usual_base = bases.into_iter().max_by_key(|&(_, n)| n).map(|(b, _)| b);
    let height = list.height as usize;
    let scroll = (picker.selected + 1).saturating_sub(height);
    let mut lines: Vec<Line> = Vec::new();
    for (row, &i) in picker.shown.iter().enumerate().skip(scroll).take(height) {
        let pr = &picker.prs[i];
        let selected = row == picker.selected;
        let base = if Some(pr.base_ref_name.as_str()) == usual_base {
            String::new()
        } else {
            format!(" → {}", pr.base_ref_name)
        };
        let meta = format!(
            "  {}  {}  {}{base}",
            pr.updated(),
            pr.author.login,
            pr.head_ref_name
        );
        let draft = if pr.is_draft { " draft" } else { "" };
        let fixed = 2 + number_width + 1 + draft.len();
        // The title comes first, up to a point; the details get the rest.
        let wanted = pr.title.chars().count().min(TITLE_FIRST);
        let meta = truncate_right(&meta, width.saturating_sub(fixed + wanted));
        let title_width = width.saturating_sub(fixed + meta.chars().count());
        let title = truncate_right(&pr.title, title_width);
        let pad = title_width.saturating_sub(title.chars().count());
        let line = Line::from(vec![
            Span::styled(if selected { "▸ " } else { "  " }, Style::new().fg(p.cyan)),
            Span::styled(
                format!("{:<number_width$} ", format!("#{}", pr.number)),
                Style::new().fg(p.yellow),
            ),
            Span::raw(title),
            Span::styled(draft, Style::new().fg(p.magenta)),
            Span::raw(" ".repeat(pad)),
            Span::styled(meta, Style::new().fg(p.muted)),
        ]);
        lines.push(if selected {
            line.style(Style::new().bg(p.cursor).bold())
        } else {
            line
        });
    }
    if picker.shown.is_empty() {
        lines.push(Line::from("  No open pull request matches").fg(p.muted));
    }
    frame.render_widget(Paragraph::new(lines), list);

    frame.render_widget(
        Paragraph::new(Line::from(" ↑/↓ C-j/C-k move · Enter review · Esc quit ").fg(p.muted)),
        footer,
    );
}
