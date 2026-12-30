//! The commits in the sidebar (`gl`): two lines each, its subject and then
//! its id, age and size, under their layers in a stack.

use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::{Line, Span},
};

use super::{sidebar_frame, sidebar_row, truncate_right};
use crate::app::{App, CommitsLook, Focus};
use crate::diff::commits::{Commit, CommitGroup};
use crate::theme::Palette;

enum Item<'a> {
    Layer(usize, &'a CommitGroup),
    Subject(usize, &'a Commit),
    Size(usize, &'a Commit),
}

/// Draws the list and returns where.
pub(super) fn render_commits_sidebar(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    look: &CommitsLook,
    popup: bool,
) -> Rect {
    let mut items = Vec::new();
    let mut index = 0;
    // Layers are numbered from the bottom of the stack, which is listed last.
    let mut layer = look
        .list
        .groups
        .iter()
        .filter(|g| g.title.is_some())
        .count();
    for group in &look.list.groups {
        if group.title.is_some() {
            items.push(Item::Layer(layer, group));
            layer -= 1;
        }
        for commit in &group.commits {
            items.push(Item::Subject(index, commit));
            items.push(Item::Size(index, commit));
            index += 1;
        }
    }
    let title = if look.list.latest {
        "Latest commits"
    } else {
        "Commits"
    };
    let (outer, inner) = sidebar_frame(frame, area, app, title, items.len(), popup, None);
    let focused = app.focus == Focus::Sidebar;
    let (width, height) = (inner.width as usize, inner.height as usize);
    let end = items
        .iter()
        .position(|i| matches!(i, Item::Size(at, _) if *at == look.selected))
        .map_or(0, |at| at + 1);
    // With a single line to show, it's the subject.
    let end = if height == 1 {
        end.saturating_sub(1)
    } else {
        end
    };
    let mut start = end.saturating_sub(height);
    // Rather than a commit's second line on its own at the top.
    if height > 2 && matches!(items.get(start), Some(Item::Size(..))) {
        start += 1;
    }
    let p = &app.palette;
    for (offset, item) in items.iter().skip(start).take(height).enumerate() {
        let (line, selected) = match *item {
            Item::Layer(layer, group) => (layer_line(layer, group, width, p), false),
            Item::Subject(at, commit) => {
                let subject = truncate_right(&commit.summary, width.saturating_sub(1));
                (Line::from(format!(" {subject}")), at == look.selected)
            }
            Item::Size(at, commit) => (size_line(commit, width, p), at == look.selected),
        };
        sidebar_row(frame, p, inner, offset, line, selected, focused);
    }
    outer
}

/// ` 2 #12 auth        3`, the layer's title and how many commits it has.
fn layer_line(layer: usize, group: &CommitGroup, width: usize, p: &Palette) -> Line<'static> {
    let number = format!("{layer:>2} ");
    let count = format!(" {}", group.commits.len());
    let room = width.saturating_sub(number.len() + count.len());
    let title = truncate_right(group.title.as_deref().unwrap_or(""), room);
    let pad = room.saturating_sub(title.chars().count());
    Line::from(vec![
        Span::raw(number).dim(),
        Span::styled(title, Style::new().fg(p.cyan).bold()),
        Span::raw(" ".repeat(pad)),
        Span::raw(count).dim(),
    ])
}

/// `   abc1234 · 3d · 3 files  +12 -4`, the counts at the right edge.
fn size_line(commit: &Commit, width: usize, p: &Palette) -> Line<'static> {
    let s = if commit.files == 1 { "" } else { "s" };
    let (added, removed) = (
        format!(" +{}", commit.added),
        format!(" -{}", commit.removed),
    );
    let room = width.saturating_sub(added.len() + removed.len());
    // Without room for all of it, the files go first and then the id.
    let (short, age) = (&commit.short, &commit.age);
    let files = format!("{} file{s}", commit.files);
    let left = if commit.is_uncommitted() {
        truncate_right(&format!("   {files}"), room)
    } else {
        [
            format!("   {short} · {age} · {files}"),
            format!("   {short} · {age}"),
        ]
        .into_iter()
        .find(|text| text.chars().count() <= room)
        .unwrap_or_else(|| truncate_right(&format!("   {age}"), room))
    };
    let pad = room.saturating_sub(left.chars().count());
    Line::from(vec![
        Span::raw(left).dim(),
        Span::raw(" ".repeat(pad)),
        Span::styled(added, Style::new().fg(p.green)),
        Span::styled(removed, Style::new().fg(p.red)),
    ])
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use crate::anim::Animator;
    use crate::app::test_support::{file, sample_app};
    use crate::app::{Action, App, Effect};
    use crate::diff::Diff;
    use crate::diff::commits::{Commit, CommitGroup, CommitList};
    use crate::highlight::Highlighter;

    fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
        let mut highlighter = Highlighter::new(app.theme, app.appearance);
        let mut anim = Animator::new(false);
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| super::super::render(frame, app, &mut highlighter, &mut anim, ""))
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    fn app_with_commits() -> App {
        let commit = |i: usize| Commit {
            id: format!("id{i}"),
            short: format!("abc{i:04}"),
            summary: format!("Subject number {i}"),
            age: "3d".into(),
            files: i,
            added: 120 + i,
            removed: 4,
        };
        let group = |title: &str, commits: std::ops::Range<usize>| CommitGroup {
            title: Some(title.into()),
            commits: commits.map(commit).collect(),
        };
        let mut app = sample_app();
        app.update(Action::ToggleCommits);
        let Some(Effect::ListCommits { job }) = app.effect.take() else {
            panic!("no list asked for");
        };
        let list = CommitList {
            groups: vec![group("#8 logic", 1..3), group("#7 types", 3..20)],
            ..Default::default()
        };
        app.finish_commits(job, Ok(list));
        app
    }

    fn show(app: &mut App) {
        let Some(Effect::LoadCommit { job, .. }) = app.effect.take() else {
            panic!("no commit asked for");
        };
        let diff = Diff::sectioned(vec![(
            "abc0001 Subject number 1".into(),
            "Ana, 2 days ago\n\nWhy it's needed.".into(),
            vec![file("a.rs", &[1]), file("b.rs", &[1])],
        )]);
        app.finish_commit(job, Ok(diff));
    }

    #[test]
    fn draws_the_commits_by_layer_next_to_the_one_picked() {
        let mut app = app_with_commits();
        assert!(screen(&mut app, 140, 30).concat().contains("Loading"));
        show(&mut app);
        let rows = screen(&mut app, 140, 30);
        let at = |text: &str| {
            // Past the title bar, which names the commit too.
            1 + rows[1..]
                .iter()
                .position(|r| r.chars().take(42).collect::<String>().contains(text))
                .unwrap_or_else(|| panic!("no {text} in {rows:#?}"))
        };
        assert!(rows[at("#8 logic")].contains(" 2 #8"));
        assert!(at("#8 logic") < at("Subject number 1"));
        assert!(at("Subject number 2") < at("#7 types"));
        assert!(rows[at("abc0001 · 3d · 1 file ")].contains("+121 -4"));
        // The whole commit on the right, under its message.
        let all = rows.concat();
        assert!(all.contains("Why it's needed.") && !all.contains("1/1 "));
        assert!(all.contains("a.rs") && all.contains("b.rs"));
        assert!(all.contains("commit 1/19"));
    }

    #[test]
    fn keeps_the_picked_commit_in_sight_in_small_panes() {
        for (width, height) in [(50, 12), (30, 7), (120, 9), (12, 4), (120, 3)] {
            let mut app = app_with_commits();
            show(&mut app);
            screen(&mut app, width, height);
            app.update(Action::Bottom);
            show(&mut app);
            let shown = screen(&mut app, width, height).concat();
            if width >= 30 && height >= 7 {
                assert!(shown.contains("Subject number 19"), "{width}x{height}");
            }
            if width >= 50 && height >= 9 {
                assert!(shown.contains("+139 -4"), "{width}x{height}");
            }
        }
    }
}
