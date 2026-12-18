//! Fixtures shared by the app's tests.

use super::{Action, App};
use crate::diff::{Diff, DiffLine, FileDiff, FileStatus, Hunk, LineKind, Sources};
use crate::input::InputAction;
use crate::review::ReviewState;

/// Every line is an addition whose content includes the path and hunk
/// index, so each hunk gets a distinct id.
pub fn file(path: &str, hunk_sizes: &[usize]) -> FileDiff {
    let hunk = |(h, &n): (usize, &usize)| Hunk {
        id: Default::default(),
        header: "@@ -1,1 +1,1 @@".to_string(),
        old_start: 1,
        old_lines: 1,
        new_start: 1,
        new_lines: 1,
        lines: (0..n)
            .map(|i| DiffLine {
                kind: LineKind::Added,
                old_no: None,
                new_no: Some(i as u32 + 1),
                content: format!("{path} {h} {i}"),
            })
            .collect(),
    };
    FileDiff {
        old_path: Some(path.into()),
        new_path: Some(path.into()),
        status: FileStatus::Modified,
        is_binary: false,
        hunks: hunk_sizes.iter().enumerate().map(hunk).collect(),
    }
}

/// One added line per hunk, at `(line, content)`: hunks with their own
/// place in the file, for following them across edits.
pub fn file_at(path: &str, hunks: &[(u32, &str)]) -> FileDiff {
    let hunk = |&(no, content): &(u32, &str)| Hunk {
        id: Default::default(),
        header: format!("@@ -{no},0 +{no},1 @@"),
        old_start: no,
        old_lines: 0,
        new_start: no,
        new_lines: 1,
        lines: vec![DiffLine {
            kind: LineKind::Added,
            old_no: None,
            new_no: Some(no),
            content: content.into(),
        }],
    };
    FileDiff {
        old_path: Some(path.into()),
        new_path: Some(path.into()),
        status: FileStatus::Modified,
        is_binary: false,
        hunks: hunks.iter().map(hunk).collect(),
    }
}

pub fn app_with(files: Vec<FileDiff>) -> App {
    App::new(String::new(), Diff::new(files), ReviewState::default())
}

/// a.rs rows: 0 header, 1 hunk, 2-4 lines, 5 hunk, 6-7 lines.
/// b.rs rows: 0 header, 1 hunk, 2-5 lines.
pub fn sample_app() -> App {
    app_with(vec![file("a.rs", &[3, 2]), file("b.rs", &[4])])
}

/// a.rs changes an import (hunk 0) and a function (hunk 1); b.rs only
/// its imports.
pub fn plumbing_app() -> App {
    use std::sync::Arc;
    let lines = |text: &str| {
        Some(Arc::new(
            text.lines().map(str::to_string).collect::<Vec<_>>(),
        ))
    };
    let old = "use a::B;\nuse c::D;\n\nfn f() {}\n";
    let new = "use a::B;\nuse e::F;\n\nfn f() { 1 }\n";
    let at = |line: u32, content: &str| {
        let mut f = file_at("x", &[(line, content)]).hunks.remove(0);
        f.lines.insert(
            0,
            DiffLine {
                kind: LineKind::Removed,
                old_no: Some(line),
                new_no: None,
                content: "-".into(),
            },
        );
        f
    };
    let mut imports = at(2, "use e::F;");
    imports.lines[0].content = "use c::D;".into();
    let mut code = at(4, "fn f() { 1 }");
    code.lines[0].content = "fn f() {}".into();
    let mut a = file("a.rs", &[]);
    a.hunks = vec![imports.clone(), code];
    let mut b = file("b.rs", &[]);
    b.hunks = vec![imports];
    let sources = || Sources {
        old: lines(old),
        new: lines(new),
    };
    let diff = Diff::new(vec![a, b]).with_sources(vec![sources(), sources()]);
    App::new(String::new(), diff, ReviewState::default())
}

/// `(page, cursor row)`.
pub fn position(app: &App) -> (usize, usize) {
    (app.page, app.cursor)
}

pub fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        app.update_input(InputAction::Insert(c));
    }
}

/// Runs `:text`.
pub fn command(app: &mut App, text: &str) {
    app.update(Action::EnterCommand);
    type_text(app, text);
    app.update_input(InputAction::Submit);
}

/// Comments `text` on whatever the cursor or selection is on.
pub fn comment(app: &mut App, text: &str) {
    app.update(Action::StartComment);
    type_text(app, text);
    app.update_input(InputAction::Submit);
}

/// Files under two layers, `ui` over `core`, from a change where `ui/b`
/// calls `core/c`, which calls `core/a`, and an unchanged page calls
/// `ui/b`; the diff lists them the other way up.
pub fn flowing_app() -> (App, Vec<crate::arch::ViewArch>) {
    flowing_app_of(&[
        ("src/ui/page.tsx", &["b"]),
        ("src/ui/b.tsx", &["c"]),
        ("src/core/c.ts", &["a"]),
        ("src/core/a.ts", &[]),
    ])
}

/// Files under two layers, `ui` over `core`. Each `(path, calls)` defines
/// a function named after its file that calls the ones named. Every file
/// but `src/ui/page.tsx` changes, and the diff lists them by path.
pub fn flowing_app_of(modules: &[(&str, &[&str])]) -> (App, Vec<crate::arch::ViewArch>) {
    use crate::arch::{Snapshot, ViewArch};
    use std::collections::BTreeMap;
    let stem = |path: &str| {
        let file = path.rsplit('/').next().unwrap();
        file.split('.').next().unwrap().to_string()
    };
    let changed: BTreeMap<&str, ()> = modules
        .iter()
        .filter(|(p, _)| *p != "src/ui/page.tsx")
        .map(|(p, _)| (*p, ()))
        .collect();
    let mut app = app_with(changed.keys().map(|p| file(p, &[1])).collect());
    let project = crate::arch::Project::parse(
        "[aliases]\n\"@/\" = \"src/\"\n\n\
         [[layer]]\nname = \"ui\"\nposition = 1\npaths = [\"src/ui/**\"]\n\n\
         [[layer]]\nname = \"core\"\nposition = 2\npaths = [\"src/core/**\"]\n",
    )
    .unwrap();
    app.set_arch_config(Some(project.clone()));
    let snapshot = |end: &str| {
        let files: BTreeMap<String, String> = modules
            .iter()
            .map(|(path, calls)| {
                let mut text = String::new();
                for call in *calls {
                    let (target, _) = modules.iter().find(|(p, _)| stem(p) == *call).unwrap();
                    let target = target.strip_prefix("src/").unwrap();
                    let target = target.rsplit_once('.').unwrap().0;
                    text.push_str(&format!("import {{ {call} }} from '@/{target}';\n"));
                }
                let body: Vec<String> = calls.iter().map(|c| format!("{c}()")).collect();
                let end = if *path == "src/ui/page.tsx" { "" } else { end };
                text.push_str(&format!(
                    "export function {}() {{ return [{}, '{end}']; }}\n",
                    stem(path),
                    body.join(", ")
                ));
                (path.to_string(), text)
            })
            .collect();
        Snapshot {
            all: files.keys().cloned().collect(),
            files,
        }
    };
    let views = ViewArch::compare_all(
        &project,
        &snapshot("old"),
        &snapshot("new"),
        &BTreeMap::new(),
    );
    (app, views)
}

/// [`flowing_app`] with the files list by layer and the architecture read.
pub fn flowing_app_by_layer() -> App {
    let (mut app, views) = flowing_app();
    app.update(Action::ToggleByLayer);
    let Some(super::Effect::LoadArch { job, .. }) = app.effect.take() else {
        panic!("no load");
    };
    app.finish_arch(job, Ok(Some(views)));
    app
}

fn diff_line(kind: LineKind, old_no: Option<u32>, new_no: Option<u32>, text: &str) -> DiffLine {
    DiffLine {
        kind,
        old_no,
        new_no,
        content: text.into(),
    }
}

fn one_hunk(path: &str, old: (u32, u32), new: (u32, u32), lines: Vec<DiffLine>) -> FileDiff {
    FileDiff {
        old_path: Some(path.into()),
        new_path: Some(path.into()),
        status: FileStatus::Modified,
        is_binary: false,
        hunks: vec![Hunk {
            id: Default::default(),
            header: format!("@@ -{},{} +{},{} @@", old.0, old.1, new.0, new.1),
            old_start: old.0,
            old_lines: old.1,
            new_start: new.0,
            new_lines: new.1,
            lines,
        }],
    }
}

/// A layer adding `fn f` to a.rs, then what isn't committed yet
/// changing its second line.
/// Layer rows: 0-1 group, 2 file, 3 hunk, 4-7 lines.
/// On top: 0-1 group, 2 file, 3 hunk, 4 `1`, 5 `-2`, 6 `+3`, 7 `}`.
pub fn stacked_fix_app() -> App {
    use crate::diff::{Point, Span};
    use LineKind::{Added as A, Context as C, Removed as R};
    let layer = one_hunk(
        "a.rs",
        (0, 0),
        (1, 4),
        vec![
            diff_line(A, None, Some(1), "fn f() {"),
            diff_line(A, None, Some(2), "    1"),
            diff_line(A, None, Some(3), "    2"),
            diff_line(A, None, Some(4), "}"),
        ],
    );
    let fix = one_hunk(
        "a.rs",
        (2, 3),
        (2, 3),
        vec![
            diff_line(C, Some(2), Some(2), "    1"),
            diff_line(R, Some(3), None, "    2"),
            diff_line(A, None, Some(3), "    3"),
            diff_line(C, Some(4), Some(4), "}"),
        ],
    );
    let diff = Diff::sectioned(vec![
        ("#1 layer".into(), "Layer 1 of 1.".into(), vec![layer]),
        ("Not committed yet".into(), "On top.".into(), vec![fix]),
    ])
    .with_spans(vec![
        Span {
            old: Point::Tree(Some("t0".into())),
            new: Point::Tree(Some("t1".into())),
        },
        Span {
            old: Point::Tree(Some("t1".into())),
            new: Point::Disk,
        },
    ]);
    let mut app = App::new(String::new(), diff, ReviewState::default());
    app.set_viewport(80, 40);
    app
}
