//! The file finder (`<space><space>`): the query on top, then the files
//! that match it, the review's own marked with their status.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Paragraph},
};

use super::{centered, clear, progress_mark, status_style};
use crate::app::{App, FileFinder};
use crate::theme::Palette;

/// Draws the finder over `area` and returns where it went.
pub fn render_file_finder(frame: &mut Frame, area: Rect, app: &App) -> Rect {
    let p = app.palette;
    let Some(finder) = &app.file_finder else {
        return Rect::default();
    };
    let width = 120.min(area.width.saturating_sub(if app.compact { 2 } else { 6 }));
    let height = area.height.saturating_sub(4).max(5);
    let rect = centered(area, width, height);
    let title = if finder.scoped {
        " Files (scoped) "
    } else {
        " Files "
    };
    let block = Block::bordered()
        .border_type(BorderType::Thick)
        .border_style(Style::new().fg(p.cyan).bold())
        .title(Span::styled(title, Style::new().bold()))
        .title_bottom(Line::from(" ↑/↓ move · Enter open · Esc close ").dim());
    let inner = block.inner(rect);
    clear(frame, rect, &p);
    frame.render_widget(block, rect);
    if inner.height < 2 || inner.width < 4 {
        return rect;
    }

    let query = Rect { height: 1, ..inner };
    let count = if finder.loading {
        format!(
            " {}/{} listing the rest…",
            finder.matches.len(),
            finder.entries.len()
        )
    } else {
        format!(" {}/{}", finder.matches.len(), finder.entries.len())
    };
    let text = finder.query();
    let room = (inner.width as usize).saturating_sub(2 + count.chars().count());
    let prompt = Line::from(vec![
        Span::styled("› ", Style::new().fg(p.cyan).bold()),
        if text.is_empty() {
            Span::raw(super::truncate_right("type to find a file", room)).fg(p.faint)
        } else {
            Span::raw(text.to_string())
        },
    ]);
    frame.render_widget(Paragraph::new(prompt), query);
    frame.render_widget(
        Paragraph::new(Span::raw(count).fg(p.muted)).right_aligned(),
        query,
    );
    frame.set_cursor_position((
        (query.x + 2 + finder.input.cursor() as u16).min(query.right().saturating_sub(1)),
        query.y,
    ));

    let list = Rect {
        y: inner.y + 1,
        height: inner.height - 1,
        ..inner
    };
    let rows = list.height as usize;
    let start = (finder.selected + 1).saturating_sub(rows);
    let lines: Vec<Line> = (start..finder.matches.len().min(start + rows))
        .map(|i| entry_line(app, finder, i, list.width as usize, &p))
        .collect();
    frame.render_widget(Paragraph::new(lines), list);
    rect
}

/// One match: the status and review mark of a file the review changes,
/// then its path, folder dim and matched characters lit.
fn entry_line(
    app: &App,
    finder: &FileFinder,
    i: usize,
    width: usize,
    p: &Palette,
) -> Line<'static> {
    let m = &finder.matches[i];
    let entry = &finder.entries[m.entry];
    let selected = i == finder.selected;
    let mut spans = vec![Span::styled(
        if selected { "▸ " } else { "  " },
        Style::new().fg(p.cyan),
    )];
    match entry
        .file
        .and_then(|f| app.diff.files.get(f).map(|d| (f, d)))
    {
        Some((f, file)) => {
            spans.push(Span::styled(
                file.status.label(),
                status_style(file.status, p),
            ));
            spans.push(progress_mark(app.file_progress(f), p));
            spans.push(Span::raw(" "));
        }
        None => spans.push(Span::raw("   ")),
    }
    let room = width.saturating_sub(5);
    spans.extend(path_spans(&entry.path, &m.indices, room, p));
    let line = Line::from(spans);
    if selected {
        line.style(Style::new().bg(p.cursor).bold())
    } else {
        line
    }
}

/// The path cut to `room` from the left, as the file name tells files
/// apart, with the characters at `matched` lit.
fn path_spans(path: &str, matched: &[usize], room: usize, p: &Palette) -> Vec<Span<'static>> {
    let chars: Vec<char> = path.chars().collect();
    let name_at = chars.iter().rposition(|&c| c == '/').map_or(0, |i| i + 1);
    let (skip, mut spans) = if chars.len() > room && room > 0 {
        (chars.len() - (room - 1), vec![Span::raw("…").fg(p.muted)])
    } else {
        (0, Vec::new())
    };
    if room == 0 {
        return spans;
    }
    let mut run = String::new();
    let mut run_style = None;
    let mut matched = matched.iter().peekable();
    for (i, &c) in chars.iter().enumerate() {
        while matched.next_if(|&&m| m < i).is_some() {}
        let lit = matched.next_if(|&&m| m == i).is_some();
        if i < skip {
            continue;
        }
        let style = if lit {
            Style::new().fg(p.cyan).bold()
        } else if i < name_at {
            Style::new().fg(p.muted)
        } else {
            Style::new().fg(p.fg)
        };
        if run_style != Some(style) {
            if let Some(style) = run_style {
                spans.push(Span::styled(std::mem::take(&mut run), style));
            }
            run_style = Some(style);
        }
        run.push(c);
    }
    if let Some(style) = run_style {
        spans.push(Span::styled(run, style));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;

    fn text(spans: &[Span]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn cuts_long_paths_from_the_left_and_keeps_matches_lit() {
        let p = Theme::terminal().palette(crate::appearance::Appearance::Light);
        let spans = path_spans("libs/shared/en/locations.json", &[15, 16, 17], 16, &p);
        assert_eq!(text(&spans), "…/locations.json");
        let lit: String = spans
            .iter()
            .filter(|s| s.style.fg == Some(p.cyan))
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(lit, "loc");
        assert_eq!(text(&path_spans("a/b.rs", &[], 20, &p)), "a/b.rs");
        assert_eq!(text(&path_spans("a/b.rs", &[0], 0, &p)), "");
        assert_eq!(text(&path_spans("", &[], 5, &p)), "");
    }
}
