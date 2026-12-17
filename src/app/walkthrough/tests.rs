use super::super::test_support::*;
use super::menu::MenuEntry;
use super::*;
use crate::app::{Action, Mode, View};
use crate::arch::Project;
use crate::diff::Diff;
use crate::review::ReviewState;
use crate::walkthrough::{FileSide, Lines, Piece, Step};

fn at(app: &App, file: usize, hunk: usize) -> Piece {
    part(app, (file, hunk), None, Vec::new(), None)
}

/// A hunk piece with a range, highlights or a caption.
fn part(
    app: &App,
    (file, hunk): (usize, usize),
    range: Option<(u32, u32)>,
    highlight: Vec<Lines>,
    caption: Option<&str>,
) -> Piece {
    Piece::Hunk {
        hunk: app.diff.files[file].hunks[hunk].id.clone(),
        from: range.map(|r| r.0),
        to: range.map(|r| r.1),
        highlight,
        caption: caption.map(str::to_string),
    }
}

fn id(app: &App, file: usize, hunk: usize) -> HunkId {
    app.diff.files[file].hunks[hunk].id.clone()
}

fn step(title: &str, show: Vec<Piece>) -> Step {
    Step {
        title: title.into(),
        group: None,
        body: format!("The {title}."),
        show,
    }
}

/// Two steps over the sample app: b.rs, then a.rs's second hunk; a.rs's
/// first hunk is plumbing.
fn sample(app: &App) -> Walkthrough {
    Walkthrough {
        summary: "Adds things.".into(),
        steps: vec![
            step("Types", vec![at(app, 1, 0)]),
            step(
                "Logic",
                vec![part(app, (0, 1), Some((2, 2)), Vec::new(), None)],
            ),
        ],
        plumbing: vec![id(app, 0, 0)],
        journeys: Vec::new(),
    }
}

/// Runs `:walkthrough <args>` and takes the run it starts.
fn start(app: &mut App, args: &str) -> (u64, WalkthroughRequest) {
    command(app, &format!("walkthrough {args}"));
    let Some(Effect::WalkThrough { job, request, .. }) = app.effect.take() else {
        panic!("no walkthrough effect: {:?}", app.message)
    };
    (job, request)
}

fn walked_through_app() -> App {
    let mut app = sample_app();
    let (job, request) = start(&mut app, "all");
    assert_eq!(request.diff.hunks.len(), 3);
    assert_eq!(request.focus, None);
    assert!(request.layers.is_empty());
    assert!(app.is_walking_through());
    let walkthrough = sample(&app);
    app.finish_walkthrough(job, Ok(walkthrough));
    app
}

fn titles(app: &App) -> Vec<&str> {
    let deck = app.walkthrough.as_ref().unwrap();
    deck.slides.iter().map(|s| s.title.as_str()).collect()
}

fn menu(app: &App) -> Vec<MenuEntry> {
    app.walkthrough_menu.as_ref().unwrap().entries.clone()
}

#[test]
fn a_walkthrough_opens_as_slides_and_is_saved() {
    let app = walked_through_app();
    assert!(!app.is_walking_through());
    assert_eq!(titles(&app), ["Overview", "Types", "Logic", "Left out"]);
    let deck = app.walkthrough.as_ref().unwrap();
    assert_eq!(deck.slides[0].kind, SlideKind::Overview);
    assert!(
        deck.slides[0]
            .body
            .starts_with("Adds things.\n\n2. Types\n3. Logic\n")
    );
    assert!(deck.slides[0].body.contains("1 hunk of plumbing left out"));
    // No groups, no layers: no rail.
    assert!(deck.rail.is_empty());
    let files: Vec<(usize, Vec<usize>, usize)> = deck.slides[0]
        .files
        .iter()
        .map(|f| (f.file, f.slides.clone(), f.plumbing))
        .collect();
    assert_eq!(files, [(0, vec![3], 1), (1, vec![2], 0)]);
    // Only the second line of a.rs's second hunk.
    assert_eq!(
        deck.slides[2].code,
        [Shown::Hunk {
            file: 0,
            hunk: 1,
            lines: vec![1],
            highlight: Vec::new(),
            caption: None,
        }]
    );
    // The plumbing is listed, not shown, and r marks it.
    assert!(deck.slides[3].body.contains("`a.rs:1`"));
    assert!(deck.slides[3].code.is_empty());
    assert_eq!(deck.slides[3].hunks, [(0, 0)]);
    let saved = app.review.walkthrough(&Scope::default()).unwrap();
    assert_eq!(saved.walkthrough.steps.len(), 2);
    assert_eq!(saved.hunks.len(), 3);
    assert_eq!(
        app.message.as_deref(),
        Some("2 steps, 1 hunk of plumbing left out · l / h next / previous · q close")
    );
}

#[test]
fn slides_move_scroll_and_remember_where_they_were() {
    let mut app = walked_through_app();
    app.walkthrough_action(WalkthroughAction::Prev(1));
    assert_eq!(app.message.as_deref(), Some("First slide"));
    app.walkthrough_action(WalkthroughAction::Next(1));
    app.walkthrough_action(WalkthroughAction::CodeDown(3));
    assert_eq!(app.walkthrough.as_ref().unwrap().code_scroll, 3);
    // A new slide starts from its top.
    app.walkthrough_action(WalkthroughAction::Next(1));
    let deck = app.walkthrough.as_ref().unwrap();
    assert_eq!((deck.slide, deck.code_scroll), (2, 0));
    assert!(deck.to_highlight);
    app.walkthrough_action(WalkthroughAction::Last);
    app.walkthrough_action(WalkthroughAction::Next(1));
    assert_eq!(app.walkthrough.as_ref().unwrap().slide, 3);
    assert!(app.message.as_deref().unwrap().starts_with("Last slide"));

    app.walkthrough_action(WalkthroughAction::Close);
    assert!(app.walkthrough.is_none());
    assert_eq!(app.review.walkthrough(&Scope::default()).unwrap().slide, 3);
    app.update(Action::OpenWalkthrough);
    assert_eq!(app.walkthrough.as_ref().unwrap().slide, 3);
}

#[test]
fn the_picker_opens_saved_ones_and_writes_new_ones() {
    let mut app = sample_app();
    // Nothing saved yet: gw offers to write one.
    app.update(Action::OpenWalkthrough);
    assert_eq!(
        menu(&app),
        [MenuEntry::Write(Scope::default()), MenuEntry::Describe]
    );
    assert_eq!(
        app.menu_label(&MenuEntry::Write(Scope::default())).0,
        "New: everything in the change"
    );
    app.update(Action::Select);
    assert!(app.walkthrough_menu.is_none());
    let Some(Effect::WalkThrough { job, .. }) = app.effect.take() else {
        panic!()
    };
    let walkthrough = sample(&app);
    app.finish_walkthrough(job, Ok(walkthrough));
    app.walkthrough_action(WalkthroughAction::Close);

    command(&mut app, "walkthrough");
    assert_eq!(
        menu(&app),
        [
            MenuEntry::Open(Scope::default()),
            MenuEntry::Write(Scope::default()),
            MenuEntry::Describe
        ]
    );
    let (label, detail) = app.menu_label(&MenuEntry::Open(Scope::default()));
    assert_eq!(
        (label.as_str(), detail.as_str()),
        ("Open: everything in the change", "2 steps")
    );
    assert_eq!(
        app.menu_label(&MenuEntry::Write(Scope::default())).1,
        "writes it again"
    );
    app.update(Action::Select);
    assert!(app.walkthrough.is_some());
    assert_eq!(app.effect, None);
    app.walkthrough_action(WalkthroughAction::Close);

    // A specific part: the command line, ready for its description.
    command(&mut app, "walkthrough");
    app.update(Action::Bottom);
    app.update(Action::Select);
    let Mode::Command { input } = &app.mode else {
        panic!("not typing a command")
    };
    assert_eq!(input.text(), "walkthrough about ");
    type_text(&mut app, "how b is used");
    app.update_input(crate::input::InputAction::Submit);
    let Some(Effect::WalkThrough { request, .. }) = app.effect.take() else {
        panic!()
    };
    assert_eq!(request.focus.as_deref(), Some("how b is used"));

    // Esc puts it away.
    app.cancel_walkthrough();
    command(&mut app, "walkthrough");
    app.update(Action::Cancel);
    assert!(app.walkthrough_menu.is_none());
}

#[test]
fn a_walkthrough_of_one_part_leaves_the_rest_alone() {
    let mut app = sample_app();
    let (job, request) = start(&mut app, "about the   types");
    assert_eq!(request.focus.as_deref(), Some("the types"));
    assert!(app.message.as_deref().unwrap().contains("“the types”"));
    let walkthrough = Walkthrough {
        summary: "Only types.".into(),
        steps: vec![step("Types", vec![at(&app, 1, 0)])],
        plumbing: Vec::new(),
        journeys: Vec::new(),
    };
    app.finish_walkthrough(job, Ok(walkthrough));
    // Not unplaced: just not about it.
    assert_eq!(titles(&app), ["Overview", "Types"]);
    let overview = &app.walkthrough.as_ref().unwrap().slides[0].body;
    assert!(overview.contains("2 hunks of the change aren't part of it"));
    assert!(!overview.contains("didn't place"));
    let scope = Scope {
        layer: None,
        focus: Some("the types".into()),
    };
    assert!(app.review.walkthrough(&scope).is_some());

    // Nothing about it in the diff: said so, nothing saved.
    app.walkthrough_action(WalkthroughAction::Close);
    let (job, _) = start(&mut app, "about the network");
    let walkthrough = Walkthrough {
        summary: "Nothing here touches the network.".into(),
        ..Walkthrough::default()
    };
    app.finish_walkthrough(job, Ok(walkthrough));
    assert_eq!(
        app.message.as_deref(),
        Some("Nothing to show: Nothing here touches the network.")
    );
    assert_eq!(app.review.walkthroughs().len(), 1);
}

#[test]
fn steps_show_files_snippets_and_highlights() {
    let mut app = sample_app();
    let (job, _) = start(&mut app, "all");
    let walkthrough = Walkthrough {
        summary: String::new(),
        steps: vec![Step {
            title: "Flow".into(),
            group: Some("Screens".into()),
            body: "It flows.".into(),
            show: vec![
                part(
                    &app,
                    (0, 0),
                    None,
                    vec![Lines { from: 2, to: 3 }],
                    Some("the change"),
                ),
                Piece::File {
                    path: "src/caller.rs".into(),
                    side: FileSide::New,
                    from: 10,
                    to: 11,
                    highlight: vec![Lines { from: 11, to: 11 }],
                    caption: None,
                    text: vec!["fn caller() {".into(), "    b();".into()],
                },
                Piece::Snippet {
                    language: Some("json".into()),
                    code: "{\"id\": 1}\n".into(),
                    caption: Some("what it sends".into()),
                },
            ],
        }],
        plumbing: Vec::new(),
        journeys: Vec::new(),
    };
    app.finish_walkthrough(job, Ok(walkthrough));
    let deck = app.walkthrough.as_ref().unwrap();
    assert_eq!(deck.rail, ["Screens"]);
    let flow = &deck.slides[1];
    assert_eq!(flow.groups, ["Screens"]);
    assert!(deck.slides[0].body.contains("**Screens**\n\n2. Flow\n"));
    assert!(matches!(
        &flow.code[0],
        Shown::Hunk { highlight, caption: Some(_), .. } if highlight == &[1, 2]
    ));
    assert!(matches!(
        &flow.code[1],
        Shown::File { file: None, from: 10, text, .. } if text.len() == 2
    ));
    assert!(matches!(&flow.code[2], Shown::Snippet { code, .. } if code == &["{\"id\": 1}"]));
    // Only the hunk counts toward r.
    assert_eq!(flow.hunks, [(0, 0)]);
}

#[test]
fn steps_go_under_their_layers_when_the_project_has_them() {
    let mut app = app_with(vec![
        file("src/ui/view.rs", &[1]),
        file("src/core/model.rs", &[1]),
    ]);
    app.set_arch_config(Some(
        Project::parse(
            "[[layer]]\nname = \"ui\"\nposition = 1\npaths = [\"src/ui/**\"]\n\n\
             [[layer]]\nname = \"core\"\nposition = 2\npaths = [\"src/core/**\"]\n",
        )
        .unwrap(),
    ));
    let (job, request) = start(&mut app, "all");
    assert_eq!(request.layers, ["ui", "core"]);
    assert_eq!(request.diff.hunks[1].layer.as_deref(), Some("core"));
    let walkthrough = Walkthrough {
        summary: String::new(),
        steps: vec![
            step("View", vec![at(&app, 0, 0)]),
            step("Model", vec![at(&app, 1, 0)]),
        ],
        plumbing: Vec::new(),
        journeys: Vec::new(),
    };
    app.finish_walkthrough(job, Ok(walkthrough));
    let deck = app.walkthrough.as_ref().unwrap();
    assert_eq!(deck.rail, ["ui", "core"]);
    assert_eq!(deck.slides[2].groups, ["core"]);
}

#[test]
fn r_marks_the_slide_and_enter_goes_to_its_code() {
    let mut app = walked_through_app();
    app.walkthrough_action(WalkthroughAction::Next(1));
    app.walkthrough_action(WalkthroughAction::Review);
    assert!(app.is_reviewed(1, 0));
    assert_eq!(app.message.as_deref(), Some("Marked its hunk reviewed"));
    app.walkthrough_action(WalkthroughAction::Review);
    assert!(!app.is_reviewed(1, 0));

    app.walkthrough_action(WalkthroughAction::Next(1));
    app.walkthrough_action(WalkthroughAction::Open);
    assert!(app.walkthrough.is_none());
    assert_eq!(app.view, View::Files);
    assert_eq!(app.current_row(), Some(Row::Hunk { file: 0, hunk: 1 }));
}

#[test]
fn while_open_only_help_and_closing_get_through() {
    let mut app = walked_through_app();
    app.update(Action::NextFile(1));
    assert_eq!(app.page, 0);
    app.update(Action::ToggleHelp);
    assert_eq!(app.help_scroll, Some(0));
    app.update(Action::Cancel);
    app.update(Action::Quit);
    assert!(app.walkthrough.is_none());
    assert!(!app.should_quit);
}

#[test]
fn hunks_it_did_not_place_are_shown_on_the_last_slide() {
    let mut app = sample_app();
    let (job, _) = start(&mut app, "all");
    let mut walkthrough = sample(&app);
    walkthrough.plumbing.clear();
    app.finish_walkthrough(job, Ok(walkthrough));
    let deck = app.walkthrough.as_ref().unwrap();
    let last = deck.slides.last().unwrap();
    assert_eq!(last.kind, SlideKind::LeftOut);
    assert_eq!(last.code.len(), 1);
    assert_eq!(last.code[0].hunk(), Some((0, 0)));
    assert!(last.body.contains("Not in the walkthrough"));
    assert!(deck.slides[0].body.contains("1 hunk it didn't place"));
}

#[test]
fn commands_cancel_clear_and_failures() {
    let mut app = sample_app();
    let (first, _) = start(&mut app, "all");
    command(&mut app, "walkthrough all");
    assert!(
        app.message
            .as_deref()
            .unwrap()
            .starts_with("Already writing")
    );
    command(&mut app, "walkthrough cancel");
    assert_eq!(
        app.effect.take(),
        Some(Effect::CancelWalkThrough { job: first })
    );
    // The cancelled run's answer changes nothing.
    let walkthrough = sample(&app);
    app.finish_walkthrough(first, Ok(walkthrough));
    assert!(app.walkthrough.is_none());
    assert!(app.review.walkthroughs().is_empty());

    let (job, _) = start(&mut app, "all");
    app.finish_walkthrough(job, Err(anyhow::anyhow!("no network")));
    assert_eq!(
        app.message.as_deref(),
        Some("error: walkthrough failed: no network")
    );

    command(&mut app, "walkthrough clear");
    assert_eq!(app.message.as_deref(), Some("No walkthroughs to clear"));
    command(&mut app, "walkthrough layer");
    assert!(app.message.as_deref().unwrap().starts_with("Not a stack"));
    for wrong in ["walkthrough sideways", "walkthrough about"] {
        command(&mut app, wrong);
        assert!(app.message.as_deref().unwrap().starts_with("error: usage"));
    }
}

#[test]
fn a_saved_walkthrough_reopens_in_a_new_session() {
    let app = walked_through_app();
    let mut reopened = App::new(String::new(), app.diff.clone(), app.review);
    assert!(reopened.walkthrough.is_none());
    reopened.update(Action::OpenWalkthrough);
    assert_eq!(reopened.walkthrough.as_ref().unwrap().slides.len(), 4);
}

#[test]
fn a_walkthrough_is_dropped_once_the_change_moves_on() {
    let app = walked_through_app();
    // The same files, but b.rs changed differently.
    let diff = Diff::new(vec![file("a.rs", &[3, 2]), file("b.rs", &[5])]);
    let mut moved = App::new(String::new(), diff, app.review);
    moved.update(Action::OpenWalkthrough);
    assert!(moved.walkthrough.is_none());
    assert_eq!(
        menu(&moved),
        [MenuEntry::Write(Scope::default()), MenuEntry::Describe]
    );
    assert!(moved.review.walkthroughs().is_empty());

    // An answer to a run the change moved on from is dropped too.
    let mut app = sample_app();
    let (job, _) = start(&mut app, "all");
    let walkthrough = sample(&app);
    app.diff = Diff::new(vec![file("a.rs", &[3, 2])]);
    app.finish_walkthrough(job, Ok(walkthrough));
    assert!(
        app.message
            .as_deref()
            .unwrap()
            .starts_with("The change moved on")
    );
    assert!(app.review.walkthroughs().is_empty());
}

#[test]
fn in_a_stack_it_walks_through_all_layers_or_the_one_under_the_cursor() {
    let diff = Diff::sectioned(vec![
        (
            "#1 types".into(),
            "Layer 1 of 2.".into(),
            vec![file("a.rs", &[3])],
        ),
        (
            "#2 logic".into(),
            "Layer 2 of 2.".into(),
            vec![file("b.rs", &[2, 1])],
        ),
    ]);
    let mut app = App::new(String::new(), diff, ReviewState::default());
    app.update(Action::NextLayer(1));
    let layer = Scope {
        layer: Some("#2 logic".into()),
        focus: None,
    };
    command(&mut app, "walkthrough");
    assert_eq!(
        menu(&app),
        [
            MenuEntry::Write(Scope::default()),
            MenuEntry::Write(layer.clone()),
            MenuEntry::Describe
        ]
    );
    assert_eq!(
        app.menu_label(&MenuEntry::Write(Scope::default())).0,
        "New: all layers"
    );
    assert_eq!(
        app.menu_label(&MenuEntry::Write(layer.clone())).0,
        "New: this layer, #2 logic"
    );
    app.update(Action::Cancel);

    let (job, request) = start(&mut app, "layer");
    assert_eq!(request.diff.hunks.len(), 2);
    assert!(request.diff.title.contains("layer 2/2: #2 logic"));
    let walkthrough = Walkthrough {
        summary: String::new(),
        // a.rs is another layer's: dropped.
        steps: vec![step("Logic", vec![at(&app, 1, 1), at(&app, 0, 0)])],
        plumbing: Vec::new(),
        journeys: Vec::new(),
    };
    app.finish_walkthrough(job, Ok(walkthrough));
    let deck = app.walkthrough.as_ref().unwrap();
    assert_eq!(deck.slides[1].code.len(), 1);
    // b.rs's first hunk is the one left out; nothing of layer 1.
    assert_eq!(deck.slides.last().unwrap().code[0].hunk(), Some((1, 0)));
    assert!(app.review.walkthrough(&layer).is_some());

    // All layers covers both.
    app.walkthrough_action(WalkthroughAction::Close);
    let (_, request) = start(&mut app, "all");
    assert_eq!(request.diff.hunks.len(), 3);
}

/// A tour of a project with nothing changed.
fn tour_app(tour: Tour, about: Option<&str>) -> App {
    let mut app = App::new(
        "a tour of x".into(),
        Diff::default(),
        ReviewState::default(),
    );
    app.start_tour(tour, about.map(str::to_string));
    app
}

fn take_tour_run(app: &mut App) -> (u64, WalkthroughRequest) {
    let Some(Effect::WalkThrough { job, request, .. }) = app.effect.take() else {
        panic!("no tour started: {:?}", app.message)
    };
    (job, request)
}

fn file_piece(path: &str, from: u32, highlight: Option<u32>) -> Piece {
    Piece::File {
        path: path.into(),
        side: FileSide::New,
        from,
        to: from + 1,
        highlight: highlight
            .map(|h| vec![Lines { from: h, to: h }])
            .unwrap_or_default(),
        caption: None,
        text: vec!["fn main() {".into(), "}".into()],
    }
}

fn big_picture() -> Walkthrough {
    Walkthrough {
        summary: "A tool.".into(),
        steps: vec![
            Step {
                group: Some("Map".into()),
                ..step("Parts", vec![file_piece("src/main.rs", 1, Some(2))])
            },
            step("Ideas", Vec::new()),
        ],
        plumbing: Vec::new(),
        journeys: vec![
            crate::walkthrough::Journey {
                title: "A key press".into(),
                about: "From keymap.rs to the screen.".into(),
            },
            crate::walkthrough::Journey {
                title: "  ".into(),
                about: "dropped".into(),
            },
        ],
    }
}

#[test]
fn a_first_tour_writes_the_big_picture_and_opens_it_over_the_menu() {
    let mut app = tour_app(Tour::default(), None);
    let (job, request) = take_tour_run(&mut app);
    assert!(request.tour);
    assert_eq!(request.focus, None);
    assert!(request.diff.hunks.is_empty());
    // The menu stays up while it's written.
    assert!(app.walkthrough_menu.is_some());
    app.finish_walkthrough(job, Ok(big_picture()));
    assert!(app.walkthrough_menu.is_none());
    let deck = app.walkthrough.as_ref().unwrap();
    assert!(deck.slides[0].body.contains("**Follow next**"));
    assert!(deck.slides[0].body.contains("- A key press\n"));
    assert_eq!(deck.rail, ["Map"]);

    // Enter opens the slide's file at its highlighted line.
    app.walkthrough_action(WalkthroughAction::Next(1));
    app.walkthrough_action(WalkthroughAction::Open);
    assert_eq!(
        app.effect.take(),
        Some(Effect::OpenInEditor {
            path: "src/main.rs".into(),
            line: 2,
        })
    );
    // Closing goes back home, with how far it got.
    app.walkthrough_action(WalkthroughAction::Close);
    app.tour_home();
    assert!(app.walkthrough_menu.is_some());
    assert_eq!(
        app.menu_label(&MenuEntry::Open(Scope::default())),
        ("The big picture".to_string(), "read 2 of 3".to_string())
    );
}

#[test]
fn the_menu_offers_the_journeys_and_following_one_says_where_it_starts() {
    let mut app = tour_app(Tour::default(), None);
    let (job, _) = take_tour_run(&mut app);
    app.finish_walkthrough(job, Ok(big_picture()));
    app.walkthrough_action(WalkthroughAction::Close);
    app.tour_home();
    let entries = menu(&app);
    let journey = crate::walkthrough::Journey {
        title: "A key press".into(),
        about: "From keymap.rs to the screen.".into(),
    };
    assert_eq!(
        entries,
        [
            MenuEntry::Open(Scope::default()),
            MenuEntry::Follow(journey.clone()),
            MenuEntry::Describe,
            MenuEntry::Write(Scope::default()),
        ]
    );
    app.update(Action::Down(1));
    app.update(Action::Select);
    let (_, request) = take_tour_run(&mut app);
    assert_eq!(request.focus.as_deref(), Some("A key press"));
    assert!(request.hints.starts_with("Where it starts: From keymap.rs"));
    assert!(request.hints.contains("not these again:\n- A key press\n"));
    // Esc doesn't leave the menu: there's nothing under it.
    app.update(Action::Cancel);
    assert!(app.walkthrough_menu.is_some());
}

#[test]
fn a_tour_can_follow_something_right_away_and_be_shared() {
    let mut app = tour_app(Tour::default(), Some("how comments are saved"));
    let (job, request) = take_tour_run(&mut app);
    assert_eq!(request.focus.as_deref(), Some("how comments are saved"));
    app.finish_walkthrough(job, Ok(big_picture()));
    command(&mut app, "tour share");
    let Some(Effect::ShareTour { path, json }) = app.effect.take() else {
        panic!("not shared: {:?}", app.message)
    };
    assert_eq!(path, ".rrrev/tours/how-comments-are-saved.json");
    let shared: crate::walkthrough::SavedWalkthrough = serde_json::from_str(&json).unwrap();
    assert_eq!(shared.slide, 0);
    assert_eq!(shared.walkthrough.journeys.len(), 1);
}

#[test]
fn shared_tours_show_until_taken_and_say_when_their_code_moved() {
    let saved = crate::walkthrough::SavedWalkthrough {
        scope: Scope::default(),
        hunks: Default::default(),
        walkthrough: big_picture(),
        slide: 3,
        seen: 3,
    };
    let tour = Tour {
        shared: vec![SharedTour {
            name: "big-picture".into(),
            saved,
            drift: 2,
        }],
        drift: Vec::new(),
    };
    let mut app = tour_app(tour, None);
    // A shared tour is there, so none is written on the way in.
    assert!(app.effect.is_none());
    assert_eq!(menu(&app)[0], MenuEntry::Shared(0));
    assert_eq!(
        app.menu_label(&MenuEntry::Shared(0)).1,
        "from the team · 2 pieces changed since"
    );
    app.update(Action::Select);
    assert!(app.walkthrough.is_some());
    assert_eq!(app.walkthrough.as_ref().unwrap().slide, 0);
    app.walkthrough_action(WalkthroughAction::Close);
    app.tour_home();
    assert_eq!(menu(&app)[0], MenuEntry::Open(Scope::default()));
    assert!(!menu(&app).contains(&MenuEntry::Shared(0)));
    assert_eq!(
        app.menu_label(&MenuEntry::Open(Scope::default())).1,
        "read 1 of 3 · 2 pieces changed since"
    );
}

#[test]
fn tour_commands_are_only_for_tours() {
    let mut app = sample_app();
    command(&mut app, "tour share");
    assert!(app.message.as_deref().unwrap().contains("rrrev tour"));
    assert!(app.effect.is_none());
}
