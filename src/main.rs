mod agent;
mod anim;
mod app;
mod appearance;
mod arch;
mod ask;
mod clipboard;
mod commit_loads;
mod config;
mod diff;
mod export;
mod github;
mod help;
mod highlight;
mod input;
mod keymap;
mod languages;
mod lsp;
mod markdown;
mod pr_picker;
mod repo_files;
mod review;
mod rex;
mod text;
mod theme;
mod tour;
mod ui;
mod walkthrough;
mod watch;

use std::collections::HashMap;
use std::fs;
use std::io::stdout;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use clap::{Parser, Subcommand};
use ratatui::{
    DefaultTerminal,
    crossterm::{
        event::{self, Event, KeyEventKind},
        execute,
        terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
    },
};

use agent::Cancel;
use agent::claude::ClaudeCli;
use anim::Animator;
use app::{App, Effect};
use appearance::Appearance;
use ask::Assistant;
use commit_loads::{CommitLoads, Loaded, Request};
use diff::DiffSource;
use diff::git::{DiffSpec, GitSource, JjReview};
use export::{CommentSink, FileSink, Format};
use highlight::Highlighter;
use keymap::KeyHandler;
use review::ReviewState;
use walkthrough::{Narrator, Walkthrough};

/// Keyboard-driven code review in the terminal.
#[derive(Parser)]
#[command(version, args_conflicts_with_subcommands = true)]
struct Cli {
    #[command(subcommand)]
    command: Option<Mode>,

    /// What to review, in git's own syntax: `<rev>`, `a..b` or `a...b`. The
    /// subcommands say the same in plain words. Defaults to everything not
    /// committed yet, new files included.
    spec: Option<String>,

    /// Review only the changes staged with `git add`.
    #[arg(long, conflicts_with = "spec")]
    staged: bool,

    /// Print this review's comments to stdout as `md` or `json` and exit,
    /// e.g. to pipe them into an agent.
    #[arg(long, value_name = "FORMAT", global = true)]
    export: Option<String>,
}

#[derive(Subcommand)]
enum Mode {
    /// Review the last commit, or the last COUNT commits together.
    Last {
        #[arg(default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
        count: u32,
    },
    /// Review what one commit changed.
    Commit {
        /// A commit id, branch or tag.
        commit: String,
    },
    /// Review the changes from one commit to another.
    Between {
        /// Where to start: a commit id, branch or tag.
        from: String,
        /// Where to end: a commit id, branch or tag.
        to: String,
    },
    /// Review everything since a commit, uncommitted changes included.
    Since {
        /// A commit id, branch or tag.
        commit: String,
    },
    /// Review what this branch adds since it split off another one,
    /// uncommitted changes included.
    Branch {
        /// The branch it split off. Defaults to `main`, or `master`.
        base: Option<String>,
    },
    /// Review the current branch's stack (`gh stack`) one layer per group,
    /// each layer against the one below, plus what isn't committed yet.
    Stack,
    /// Review a jj stack one change per group, each against its parent: by
    /// default the stack around the working copy, from the first change on
    /// top of trunk up. Needs a workspace colocated with git.
    Jj {
        /// Which changes to review instead, as a jj revset.
        revset: Option<String>,
    },
    /// Review a GitHub pull request (with `gh`): it's fetched and checked
    /// out in a worktree of its own, under `.git/rrrev/worktrees`, so the
    /// language servers can read it and your checkout stays as it is. The
    /// verdict page posts the review back to it.
    Pr {
        /// Its number, URL or branch. Without one, rrrev lists the open
        /// pull requests to pick from.
        pr: Option<String>,
        /// Instead of reviewing, remove the worktrees earlier reviews left
        /// behind. One with changes of your own is kept. Your comments and
        /// verdicts stay.
        #[arg(long, conflicts_with = "pr")]
        cleanup: bool,
    },
    /// Go through the commits one by one, as `gl` does: the ones this branch
    /// adds, or the latest ones, with what isn't committed yet on top. `q`
    /// quits.
    Commits,
    /// Turn languages' highlighting and outlines on or off, and list them.
    Lang {
        #[command(subcommand)]
        command: LangCommand,
    },
    /// Get a tour of the project as it is, with Claude: the big picture
    /// first (its parts, the ideas the code passes around, where things
    /// go), then journeys through the code, one at a time. Needs the
    /// `claude` CLI.
    Tour {
        /// Something to follow through the code right away, in your words,
        /// like `what happens when a key is pressed`.
        about: Vec<String>,
    },
    /// The architecture view's config, `.rrrev/arch.toml`: check it, or
    /// print the skill that has an agent write it.
    Arch {
        #[command(subcommand)]
        command: ArchCommand,
    },
}

#[derive(Subcommand)]
enum ArchCommand {
    /// What the config makes of the working tree: each layer's modules,
    /// the uses between layers, violations and code in no layer.
    Check,
    /// Print the skill that teaches an agent to write the config, e.g. to
    /// save as `~/.claude/skills/rrrev-arch/SKILL.md`.
    Skill,
}

/// The agent skill for writing `.rrrev/arch.toml`.
const ARCH_SKILL: &str = include_str!("../skills/rrrev-arch/SKILL.md");

fn arch_command(command: ArchCommand) -> Result<()> {
    match command {
        ArchCommand::Skill => print!("{ARCH_SKILL}"),
        ArchCommand::Check => {
            let source = GitSource::discover(".", DiffSpec::WorkTree)?;
            let Some(project) = arch::Project::load(source.workdir())? else {
                return Err(anyhow!(
                    "no {} here; `rrrev arch skill` prints the skill that has an agent write one",
                    arch::config::PATH
                ));
            };
            let (_, head) = source.arch_snapshots(None, &|path| project.covers(path))?;
            print!("{}", arch::report::check(&project, &head));
        }
    }
    Ok(())
}

#[derive(Subcommand)]
enum LangCommand {
    /// Every language rrrev knows, whether its grammar is enabled and whether
    /// its LSP server is installed.
    List,
    /// Fetch and build languages' grammars, with git and the C compiler.
    Enable {
        #[arg(required = true)]
        names: Vec<String>,
    },
    /// Delete languages' built grammars.
    Disable {
        #[arg(required = true)]
        names: Vec<String>,
    },
}

fn lang(command: LangCommand) -> Result<()> {
    let registry = languages::Registry::global();
    let find = |name: &str| {
        registry
            .get(name)
            .ok_or_else(|| anyhow!("no language `{name}`; `rrrev lang list` shows them all"))
    };
    match command {
        LangCommand::List => print!("{}", languages::manage::list(registry)),
        LangCommand::Enable { names } => {
            for name in names {
                let language = find(&name)?;
                println!("Building {name}…");
                println!("{}", languages::manage::enable(language)?);
            }
        }
        LangCommand::Disable { names } => {
            for name in names {
                println!("{}", languages::manage::disable(find(&name)?)?);
            }
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    // A broken languages.toml should say so before the screen is taken over.
    languages::Registry::install(languages::Registry::load()?);
    let mut pull_request = None;
    let mut tour_about = None;
    let mut on_commits = false;
    let source = match cli.command {
        Some(Mode::Tour { about }) => {
            let program = ClaudeCli::from_env().program;
            if !tour::ai_available(&program) {
                return Err(anyhow!(
                    "a tour is written by Claude, and `{program}` can't be run here. \
                     Install Claude Code, or point RRREV_CLAUDE at it"
                ));
            }
            tour_about = Some(about.join(" "));
            GitSource::discover(".", DiffSpec::Tour)?
        }
        Some(Mode::Last { count }) => GitSource::discover(".", DiffSpec::Last(count))?,
        Some(Mode::Commit { commit }) => GitSource::discover(".", DiffSpec::Commit(commit))?,
        Some(Mode::Between { from, to }) => GitSource::discover(".", DiffSpec::Range { from, to })?,
        Some(Mode::Since { commit }) => GitSource::discover(".", DiffSpec::RevToWorkTree(commit))?,
        Some(Mode::Branch { base }) => GitSource::branch(".", base)?,
        Some(Mode::Stack) => GitSource::stack(".")?,
        Some(Mode::Commits) => {
            on_commits = true;
            GitSource::discover(".", DiffSpec::WorkTree)?
        }
        Some(Mode::Jj { revset }) => GitSource::jj(".", revset)?,
        Some(Mode::Pr { cleanup: true, .. }) => {
            let done = github::cleanup(Path::new("."))?;
            for number in &done.removed {
                println!("Removed the worktree for PR #{number}.");
            }
            for (number, why) in &done.kept {
                println!("Kept the worktree for PR #{number}: {why}.");
            }
            if done.removed.is_empty() && done.kept.is_empty() {
                println!("No pull request worktrees to remove.");
            }
            return Ok(());
        }
        Some(Mode::Pr { pr, .. }) => {
            let selector = match pr {
                Some(pr) => pr,
                None => match pick_pr()? {
                    Some(number) => number.to_string(),
                    None => return Ok(()),
                },
            };
            let (pr, worktree) = github::checkout(Path::new("."), &selector)?;
            let spec = DiffSpec::PullRequest {
                number: pr.number,
                label: pr.describe(),
                base: pr.base.clone(),
                head: pr.head.clone(),
            };
            pull_request = Some(pr);
            GitSource::discover(worktree, spec)?
        }
        Some(Mode::Lang { command }) => return lang(command),
        Some(Mode::Arch { command }) => return arch_command(command),
        None => GitSource::discover(".", DiffSpec::from_args(cli.spec.as_deref(), cli.staged))?,
    };
    // Load before entering the alternate screen so errors print normally.
    let state_file = source.state_file();
    let mut review = ReviewState::load(&state_file)?;
    // A tour's code is read again as it is now; how much moved shows in
    // its menu.
    let tour_start = tour_about.as_ref().map(|_| {
        let mut read = |path: &str, _| source.read_file(None, path, false);
        app::Tour {
            drift: tour::refresh(&mut review, &mut read),
            shared: tour::load_shared(source.workdir(), &mut read),
        }
    });
    // For `I`, the change sets since each jj layer's original version.
    source.set_jj_review(JjReview {
        originals: review.originals(),
        ..Default::default()
    });

    if let Some(format) = cli.export {
        let format = Format::parse(&format)
            .ok_or_else(|| anyhow!("unknown export format `{format}`, use md or json"))?;
        let export = export::collect(&source.describe(), &source.load()?, &review);
        print!("{}", export::render(&export, format)?);
        return Ok(());
    }

    let appearance = Appearance::detect();
    let theme = config::theme();
    // Created first so it outlives the screen: the servers it starts are
    // stopped once the terminal is back to normal.
    let mut lsp = lsp::Lsp::new(source.workdir(), languages::Registry::global());
    let mut terminal = ratatui::init();
    let result = match load_on_screen(&mut terminal, &source, theme.palette(appearance)) {
        Ok(Some((title, diff))) => {
            let mut app = App::new(title, diff, review);
            app.pull_request = pull_request;
            // Its layers group the files list on `L`; a broken one only
            // hides that, and the architecture view says what's wrong.
            app.set_arch_config(arch::Project::load(source.workdir()).ok().flatten());
            // The jj layers seen for the first time are as they started.
            app.record_originals();
            if let Some(start) = tour_start {
                app.start_tour(start, tour_about);
            }
            app.grammars.status = Some(languages::manage::status);
            app.set_appearance(appearance);
            app.set_theme(theme);
            if on_commits {
                app.start_on_commits();
            }
            let claude = Arc::new(ClaudeCli::from_env());
            let narrator: Arc<dyn Narrator> = claude.clone();
            let assistant: Arc<dyn Assistant> = claude;
            let highlighter = Highlighter::new(app.theme, app.appearance);
            start_servers(&mut lsp, &app);
            run(
                &mut terminal,
                &mut app,
                &state_file,
                &source,
                Ai {
                    narrator,
                    assistant,
                },
                highlighter,
                &mut lsp,
            )
        }
        Ok(None) => Ok(()),
        Err(e) => Err(e),
    };
    ratatui::restore();
    result
}

/// `rrrev pr` with no PR named: lists the open ones and lets the user pick.
/// `None` if they left without picking.
fn pick_pr() -> Result<Option<u64>> {
    eprintln!("Listing the open pull requests…");
    let prs = github::list(Path::new("."))?;
    if prs.is_empty() {
        return Err(anyhow!("there are no open pull requests here"));
    }
    let palette = config::theme().palette(Appearance::detect());
    let mut picker = pr_picker::PrPicker::new(prs);
    let mut terminal = ratatui::init();
    let picked = (|| -> Result<Option<u64>> {
        loop {
            terminal.draw(|frame| ui::render_pr_picker(frame, &picker, &palette))?;
            if let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
            {
                match picker.handle(key) {
                    Some(pr_picker::Picked::Pr(number)) => return Ok(Some(number)),
                    Some(pr_picker::Picked::Cancelled) => return Ok(None),
                    None => {}
                }
            }
        }
    })();
    ratatui::restore();
    picked
}

/// Loads the diff and its title on a thread of their own, with a spinner
/// on screen meanwhile: in a big repository it takes seconds. `None` if
/// the user quit before it was done.
fn load_on_screen(
    terminal: &mut DefaultTerminal,
    source: &GitSource,
    palette: theme::Palette,
) -> Result<Option<(String, diff::Diff)>> {
    let loader = source.reopen()?;
    let loading = thread::spawn(move || -> Result<(String, diff::Diff)> {
        let diff = loader.load()?;
        Ok((loader.describe(), diff))
    });
    let started = Instant::now();
    while !loading.is_finished() {
        terminal.draw(|frame| ui::render_loading(frame, &palette, started))?;
        // Nobody waits for the load on the way out: it only reads.
        if event::poll(TICK)?
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
            && keymap::is_quit(key)
        {
            return Ok(None);
        }
    }
    let loaded = loading
        .join()
        .map_err(|_| anyhow!("loading the changes crashed"))??;
    Ok(Some(loaded))
}

/// How often the screen redraws without input, to move the spinner along and
/// pick up background results.
const TICK: Duration = Duration::from_millis(100);

/// What a background walkthrough run sends back: its job id and its answer.
type WalkthroughResult = (u64, Result<Walkthrough>);
/// What a background question sends back: its job id and the answer.
type AskResult = (u64, Result<String>);
/// What a load for the review's sake sends back: the review generation it
/// was for, and the diff with its title and whether `I` had nothing to
/// show, so the stack came instead.
type ReviewLoad = (u64, Result<(diff::Diff, String, bool)>);
/// What a grammar build sends back: the language, and whether it worked.
type BuildResult = (String, Result<()>);
/// What posting a review to its pull request sends back.
type PostResult = Result<github::Posted>;
/// What reading the architecture sends back: its job id, and each view's
/// architecture, or `None` when the project has no config.
type ArchResult = (u64, Result<Option<Vec<arch::ViewArch>>>);

/// The AI behind `:walkthrough` and the ask panel.
struct Ai {
    narrator: Arc<dyn Narrator>,
    assistant: Arc<dyn Assistant>,
}

/// A background AI run on its own thread.
struct Running {
    job: u64,
    cancel: Cancel,
    thread: thread::JoinHandle<()>,
}

impl Running {
    fn stop(self) {
        self.cancel.cancel();
        let _ = self.thread.join();
    }
}

fn run(
    terminal: &mut DefaultTerminal,
    app: &mut App,
    state_file: &Path,
    source: &GitSource,
    ai: Ai,
    mut highlighter: Highlighter,
    lsp: &mut lsp::Lsp,
) -> Result<()> {
    let mut keys = KeyHandler::default();
    let (answers_tx, answers): (Sender<AskResult>, Receiver<AskResult>) = mpsc::channel();
    let (walks_tx, walks): (Sender<WalkthroughResult>, Receiver<WalkthroughResult>) =
        mpsc::channel();
    let (builds_tx, builds): (Sender<BuildResult>, Receiver<BuildResult>) = mpsc::channel();
    let (reviews_tx, reviews): (Sender<ReviewLoad>, Receiver<ReviewLoad>) = mpsc::channel();
    let (archs_tx, archs): (Sender<ArchResult>, Receiver<ArchResult>) = mpsc::channel();
    let (posts_tx, posts): (Sender<PostResult>, Receiver<PostResult>) = mpsc::channel();
    let (listings_tx, listings) = mpsc::channel();
    let mut asking: Option<Running> = None;
    let mut walking: Option<Running> = None;
    let mut anim = Animator::from_env();
    let appearance = appearance::Watch::start();
    // The question out to a language server, if any: a new one calls off
    // the last, so only the latest answer counts.
    let mut asked: Option<Asked> = None;
    // Alongside `gh`: where the symbol is declared, for the box's title, and
    // that answer when it comes before the hover's.
    let mut declared: Option<(usize, u64)> = None;
    let mut declared_at: Option<PathBuf> = None;
    // The architecture view's questions about who calls each function, out
    // to the servers, and the ones to ask again once a server is ready.
    let mut calls: HashMap<(usize, u64), CallAsked> = HashMap::new();
    let mut calls_later: Vec<(Instant, CallAsked)> = Vec::new();
    // Edits made elsewhere while the review is open, waiting for a moment
    // the review can take them.
    let diffs = watch::DiffWatch::start(source, &app.diff);
    let mut file_watch = watch::FileWatch::default();
    let mut waiting: Option<diff::Diff> = None;
    // The review's generation the source last loaded for.
    let mut synced = app.source_generation;
    // The commits for `gl`, read once it's pressed, and an answer waiting
    // for a moment the screen can take it.
    let mut commit_loads: Option<CommitLoads> = None;
    let mut commits_ready: Option<Loaded> = None;
    // Which of the review and its commits was last drawn.
    let mut shows = app.shows;
    // What to say once that load is on screen, which a reload would clear.
    let mut note: Option<String> = None;
    while !app.should_quit {
        app.offer_grammar();
        app.tour_home();
        if app.shows != shows {
            // Everything kept by file, and every question about where the
            // cursor was, is about another diff.
            shows = app.shows;
            highlighter.clear();
            if let Some(old) = asked.take() {
                lsp.server(old.server).cancel(old.id);
            }
            start_servers(lsp, app);
        }
        terminal
            .draw(|frame| ui::render(frame, app, &mut highlighter, &mut anim, &keys.pending()))?;

        if let Some(mode) = appearance.changed() {
            app.set_appearance(mode);
        }
        // What's for the review waits until it's back from its commits.
        while !app.in_commits()
            && let Ok((job, result)) = walks.try_recv()
        {
            if walking.as_ref().is_some_and(|r| r.job == job) {
                walking = None;
            }
            app.finish_walkthrough(job, result);
        }
        for reply in lsp.poll() {
            if let Some(call) = calls.remove(&(reply.server, reply.id)) {
                take_calls(lsp, app, reply, call, &mut calls_later);
                continue;
            }
            if declared
                .take_if(|d| *d == (reply.server, reply.id))
                .is_some()
            {
                let path = reply
                    .result
                    .ok()
                    .and_then(|r| lsp::locations(&r).into_iter().next())
                    .map(|(path, _, _)| path);
                match (&path, &app.hover) {
                    (Some(path), Some(_)) => app.set_hover_file(path),
                    _ => declared_at = path,
                }
                continue;
            }
            let Some(asked) = asked.take_if(|a| (a.server, a.id) == (reply.server, reply.id))
            else {
                continue;
            };
            // An answer that comes after the cursor moved on is dropped,
            // rather than pulling it back from wherever it went.
            if !app.still_at(&asked.from) {
                continue;
            }
            match asked.question {
                Question::GoTo(kind) => {
                    let targets = reply
                        .result
                        .map(|result| targets(lsp, reply.server, &result));
                    app.finish_go_to(kind, targets, asked.note);
                }
                Question::References => {
                    let targets = reply
                        .result
                        .map(|result| targets(lsp, reply.server, &result));
                    app.finish_references(targets, asked.note);
                }
                Question::Hover => {
                    app.finish_hover(reply.result.map(|r| app::hover_text(&r)), asked.note);
                    if let Some(path) = declared_at.take() {
                        app.set_hover_file(&path);
                    }
                }
            }
        }
        if !calls_later.is_empty() && lsp.status().is_none() {
            let now = Instant::now();
            let (due, later): (Vec<_>, Vec<_>) =
                calls_later.drain(..).partition(|(at, _)| *at <= now);
            calls_later = later;
            for (_, call) in due {
                ask_calls(lsp, app, &mut calls, call.query, call.tries + 1);
            }
        }
        app.lsp_status = lsp.status();
        if let Some(diff) = diffs.changed() {
            waiting = Some(diff);
        }
        if source.is_jj() && !app.in_commits() && app.source_generation != synced {
            synced = app.source_generation;
            start_review_load(app, source, reviews_tx.clone());
        }
        while !app.in_commits()
            && let Ok((generation, result)) = reviews.try_recv()
        {
            // A load for a switch that's since been switched again is stale.
            if generation != synced {
                continue;
            }
            app.switching = None;
            match result {
                Ok((diff, title, fell_back)) => {
                    if fell_back {
                        app.interdiff = false;
                        note = Some("No change sets since the original".to_string());
                    }
                    app.title = title;
                    waiting = Some(diff);
                }
                Err(e) => app.message = Some(format!("error: {e:#}")),
            }
        }
        // One loaded before the review last changed how to look is stale.
        if source.is_jj() && waiting.as_ref().is_some_and(|d| d.generation != synced) {
            waiting = None;
        }
        if app.can_reload() {
            follow_edits(
                app,
                &mut waiting,
                &mut file_watch,
                source,
                &mut highlighter,
                lsp,
            );
        }
        if waiting.is_none()
            && let Some(said) = note.take()
        {
            app.message = Some(said);
        }
        while let Ok((job, result)) = answers.try_recv() {
            if asking.as_ref().is_some_and(|r| r.job == job) {
                asking = None;
            }
            app.finish_ask(job, result);
        }
        while let Ok((job, result)) = archs.try_recv() {
            app.finish_arch(job, result);
            let queries = app.call_queries(|path| match lsp.server_for(path) {
                Some(index) => Ok(lsp.server(index).name.clone()),
                None => Err(lsp.why_none(path)),
            });
            for query in queries {
                ask_calls(lsp, app, &mut calls, query, 1);
            }
        }
        while !app.in_commits()
            && let Ok(result) = posts.try_recv()
        {
            app.finish_post(result);
        }
        while let Ok(files) = listings.try_recv() {
            app.finish_list_files(files);
        }
        while let Ok((name, result)) = builds.try_recv() {
            if result.is_ok() {
                // What was looked up while it was missing goes, so the
                // next draw uses it.
                languages::grammar::forget(&name);
                highlighter.forget(&app.diff, &name);
            }
            app.finish_enable_language(&name, result);
        }
        if let Some(loaded) = commit_loads.as_ref().and_then(CommitLoads::latest) {
            commits_ready = Some(loaded);
        }
        // Last, as it can put another diff on screen.
        if app.can_show_commits() {
            match commits_ready.take() {
                Some(Loaded::List(job, list)) => app.finish_commits(job, list),
                Some(Loaded::Commit(job, diff)) => app.finish_commit(job, diff),
                None => {}
            }
        }
        if event::poll(if anim.is_animating() {
            anim::FRAME
        } else {
            TICK
        })? && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            if app.language_prompt.is_some() {
                if let Some(build) = keymap::confirm_action(key) {
                    app.answer_enable_language(build);
                }
            } else if app.dismiss_prompt.is_some() {
                if let Some(dismiss) = keymap::confirm_action(key) {
                    app.answer_dismiss_copied(dismiss);
                }
            } else if app.ask.confirm_clear {
                if let Some(clear) = keymap::confirm_action(key) {
                    app.answer_clear_ask(clear);
                }
            } else if app.confirm_reset {
                if let Some(reset) = keymap::confirm_action(key) {
                    app.answer_reset_originals(reset);
                }
            } else if app.confirm_quit {
                if let Some(quit) = keymap::confirm_action(key) {
                    app.answer_quit(quit);
                }
            } else if app.confirm_post.is_some() {
                if let Some(post) = keymap::confirm_action(key) {
                    app.answer_post(post);
                }
            } else if app.file_finder.is_some() {
                if let Some(action) = keymap::finder_action(key) {
                    app.finder_action(action);
                }
            } else if app.is_typing() {
                if let Some(action) = keymap::input_action(key) {
                    app.update_input(action);
                }
            } else if app.walkthrough_menu.is_some() && app.help_scroll.is_none() {
                // The walkthrough picker goes by the usual motions, over any view.
                if let Some(action) = keys.handle(key) {
                    app.update(action);
                }
            } else if app.show_verdict && app.help_scroll.is_none() && app.theme_picker.is_none() {
                // The verdict page has its own keys, but `?` still opens the help.
                if let Some(action) = keymap::verdict_action(key) {
                    app.verdict_action(action);
                } else if let Some(action) = keys.handle(key) {
                    app.update(action);
                }
            } else if app.arch.open && app.help_scroll.is_none() && app.theme_picker.is_none() {
                // So does the architecture view.
                if let Some(action) = keymap::arch_action(key) {
                    app.arch_action(action);
                } else if let Some(action) = keys.handle(key) {
                    app.update(action);
                }
            } else if app.walkthrough.is_some()
                && app.help_scroll.is_none()
                && app.theme_picker.is_none()
            {
                // So does the walkthrough.
                if let Some(action) = keymap::walkthrough_action(key) {
                    app.walkthrough_action(action);
                } else if let Some(action) = keys.handle(key) {
                    app.update(action);
                }
            } else if let Some(action) = keys.handle(key) {
                app.update(action);
            }
        }

        match app.effect.take() {
            Some(Effect::OpenEditor { initial }) => {
                let text = edit_in_editor(terminal, &initial);
                if let Err(e) = &text {
                    app.message = Some(format!("error: {e:#}"));
                }
                app.finish_editor(text.ok().flatten());
            }
            Some(Effect::OpenInNeovim {
                path,
                line,
                column,
                contents,
            }) => {
                let file = source.workdir().join(&path);
                // Edits are only worth making to the text on screen: a file
                // on disk that's moved on from it (or a commit that isn't
                // checked out) stays shut.
                if read_source(&file).as_ref() != Some(&contents) {
                    app.message = Some(format!(
                        "{path} on disk isn't the version shown, so there's nothing here to edit"
                    ));
                } else if let Err(e) =
                    open_in_neovim(terminal, source.workdir(), &file, line, column)
                {
                    app.message = Some(format!("error: {e:#}"));
                } else if app.in_commits() {
                    // The commit stays as it is; the watcher has the edits
                    // for the review.
                    lsp.changed(&path);
                } else {
                    match source.load() {
                        Ok(mut diff) => {
                            let kept = diff.carry_over(&app.diff);
                            // The user just made these edits, so the title bar doesn't flag them.
                            app.reload(diff, read_source(&file));
                            highlighter.keep_files(&kept, &app.diff, std::slice::from_ref(&path));
                            lsp.changed(&path);
                            start_servers(lsp, app);
                        }
                        Err(e) => app.message = Some(format!("error: could not reload: {e:#}")),
                    }
                }
            }
            Some(Effect::Export { format, path }) => {
                let path = path.unwrap_or_else(|| default_export_path(state_file, format));
                let export = export::collect(&app.title, &app.diff, &app.review);
                app.message = Some(match (FileSink { path, format }).send(&export) {
                    Ok(note) => note,
                    Err(e) => format!("error: {e:#}"),
                });
            }
            Some(Effect::WalkThrough { job, request, span }) => {
                let (narrator, done, cancel) = (
                    Arc::clone(&ai.narrator),
                    walks_tx.clone(),
                    Cancel::default(),
                );
                let token = cancel.clone();
                // The files its steps show are read where the review's
                // ends are, on the same thread, once it's written.
                let loader = source.reopen();
                let mut request = request;
                let workdir = source.workdir().to_path_buf();
                let thread = thread::spawn(move || {
                    // A tour starts from what git says about the project.
                    if request.tour {
                        let project = arch::Project::load(&workdir).ok().flatten();
                        request.hints += &tour::hints(&workdir, project.as_ref());
                    }
                    let result = narrator
                        .walk_through(&request, &token)
                        .map(|mut walkthrough| {
                            if let Ok(loader) = &loader {
                                walkthrough.load_files(&mut |path, side| {
                                    let old = side == walkthrough::FileSide::Old;
                                    loader.read_file(span.as_ref(), path, old)
                                });
                            }
                            walkthrough
                        });
                    let _ = done.send((job, result));
                });
                walking = Some(Running {
                    job,
                    cancel,
                    thread,
                });
            }
            Some(Effect::OpenInEditor { path, line }) => {
                let file = source.workdir().join(&path);
                if let Err(e) = open_in_neovim(terminal, source.workdir(), &file, line, 1) {
                    app.message = Some(format!("error: {e:#}"));
                }
            }
            Some(Effect::ShareTour { path, json }) => {
                let file = source.workdir().join(&path);
                let written = file
                    .parent()
                    .map_or(Ok(()), fs::create_dir_all)
                    .and_then(|_| fs::write(&file, json + "\n"));
                app.message = Some(match written {
                    Ok(()) => {
                        format!("Saved to {path}: commit it and the team gets it in rrrev tour")
                    }
                    Err(e) => format!("error: could not write {path}: {e}"),
                });
            }
            Some(Effect::CancelWalkThrough { job }) => {
                if let Some(run) = walking.take_if(|r| r.job == job) {
                    run.cancel.cancel();
                }
            }
            Some(Effect::Ask { job, request }) => {
                let (assistant, done, cancel) = (
                    Arc::clone(&ai.assistant),
                    answers_tx.clone(),
                    Cancel::default(),
                );
                let token = cancel.clone();
                let thread = thread::spawn(move || {
                    let _ = done.send((job, assistant.ask(&request, &token)));
                });
                asking = Some(Running {
                    job,
                    cancel,
                    thread,
                });
            }
            Some(Effect::CancelAsk { job }) => {
                if let Some(run) = asking.take_if(|r| r.job == job) {
                    run.cancel.cancel();
                }
            }
            Some(Effect::SaveTheme { theme }) => {
                if let Err(e) = config::save_theme(theme) {
                    app.message = Some(format!("error: could not save the theme: {e:#}"));
                }
            }
            Some(Effect::GoTo { kind, spot }) => {
                ask(lsp, app, &mut asked, Question::GoTo(kind), &spot)
            }
            Some(Effect::References { spot }) => {
                ask(lsp, app, &mut asked, Question::References, &spot)
            }
            Some(Effect::Hover { spot }) => {
                ask(lsp, app, &mut asked, Question::Hover, &spot);
                if let Some((server, id)) = declared.take() {
                    lsp.server(server).cancel(id);
                }
                declared_at = None;
                if asked.is_some() {
                    declared = ask_about(lsp, "textDocument/definition", &spot)
                        .ok()
                        .map(|(server, id, _)| (server, id));
                }
            }
            Some(Effect::Lsp { restart }) => {
                if restart {
                    asked = None;
                    declared = None;
                    lsp.stop_all();
                    start_servers(lsp, app);
                }
                app.message = Some(lsp.describe());
            }
            Some(Effect::Copy { text }) => {
                if let Err(e) = clipboard::copy(&text) {
                    app.message = Some(format!("error: could not copy: {e:#}"));
                    // Nothing was handed over, so nothing to dismiss.
                    app.dismiss_prompt = None;
                }
            }
            Some(Effect::LoadArch { job, moves, span }) => {
                // Reading every file at both ends takes a moment in a big
                // project; nobody waits for it on quit.
                let done = archs_tx.clone();
                match source.reopen() {
                    Ok(loader) => {
                        thread::spawn(move || {
                            let _ = done.send((job, load_arch(&loader, span.as_ref(), &moves)));
                        });
                    }
                    Err(e) => app.finish_arch(job, Err(e)),
                }
            }
            Some(Effect::ListCommits { job }) => {
                if commit_loads.is_none() {
                    match CommitLoads::start(source) {
                        Ok(loads) => commit_loads = Some(loads),
                        Err(e) => app.finish_commits(job, Err(e)),
                    }
                }
                if let Some(loads) = &commit_loads {
                    loads.ask(Request::List { job });
                }
            }
            Some(Effect::LoadCommit { job, id }) => {
                if let Some(loads) = &commit_loads {
                    loads.ask(Request::Commit { job, id });
                }
            }
            Some(Effect::ListFiles) => {
                // Listing a big repository's new files takes a moment; the
                // finder opens on the review's files meanwhile.
                let (done, dir) = (listings_tx.clone(), source.workdir().to_path_buf());
                thread::spawn(move || {
                    let _ = done.send(repo_files::list(&dir).map_err(|e| format!("{e:#}")));
                });
            }
            Some(Effect::OpenFile { path }) => {
                let lines = read_text(&source.workdir().join(&path));
                app.finish_open_file(path, lines);
            }
            Some(Effect::PostReview { pr, post }) => {
                // A request or two to GitHub; the screen carries on. Quitting
                // doesn't wait for it, and may cut it short before it's sent.
                let (done, dir) = (posts_tx.clone(), source.workdir().to_path_buf());
                thread::spawn(move || {
                    let _ = done.send(github::submit(&dir, &pr, &post.review, &post.export));
                });
            }
            Some(Effect::EnableLanguage { name }) => {
                // Fetching and compiling takes a while; the screen carries on.
                // Nobody waits for it on quit: a build cut short leaves nothing
                // in place.
                let done = builds_tx.clone();
                thread::spawn(move || {
                    let result = match languages::Registry::global().get(&name) {
                        Some(language) => languages::manage::enable(language).map(drop),
                        None => Err(anyhow!("no language `{name}`")),
                    };
                    let _ = done.send((name, result));
                });
            }
            None => {}
        }

        // A failed save shouldn't end the session; the next change retries.
        // On a commit there's nothing to save: its marks are thrown away.
        if !app.in_commits()
            && app.review.take_dirty()
            && let Err(e) = app.review.save(state_file)
        {
            app.message = Some(format!("error: could not save review state: {e:#}"));
        }
    }
    // Don't leave an AI process running after we're gone.
    for run in [asking, walking].into_iter().flatten() {
        run.stop();
    }
    Ok(())
}

/// The architecture at both ends of `span`, or of the whole review without
/// one, each view of it as `.rrrev/arch.toml` lays it out; `None` when the
/// project has no config.
fn load_arch(
    source: &GitSource,
    span: Option<&diff::Span>,
    moves: &std::collections::BTreeMap<String, String>,
) -> Result<Option<Vec<arch::ViewArch>>> {
    let Some(project) = arch::Project::load(source.workdir())? else {
        return Ok(None);
    };
    let (base, head) = source.arch_snapshots(span, &|path| project.covers(path))?;
    Ok(Some(arch::ViewArch::compare_all(
        &project, &base, &head, moves,
    )))
}

/// How many times to ask a server who calls a function before going by
/// names: an empty answer, or a refusal, means it isn't ready yet.
const CALL_TRIES: u32 = 8;

/// A question out to a language server about who calls a function in the
/// architecture view, and how many times it's been asked.
struct CallAsked {
    query: app::CallQuery,
    tries: u32,
}

/// Asks the server for a function's references, from where its name is,
/// so they're resolved by type and not by name. The file on disk has to
/// be the revision the view shows, or the place would be wrong.
fn ask_calls(
    lsp: &mut lsp::Lsp,
    app: &mut App,
    calls: &mut HashMap<(usize, u64), CallAsked>,
    query: app::CallQuery,
    tries: u32,
) {
    let full = lsp.workdir().join(&query.path);
    let on_disk = fs::read_to_string(&full).ok().and_then(|text| {
        text.lines()
            .nth(query.at.line as usize)
            .map(|l| l.trim_end_matches('\r').to_string())
    });
    if on_disk.as_deref() != Some(query.at.text.as_str()) {
        let why = "the file on disk isn't the version shown".to_string();
        return app.finish_calls(&query, Err(why));
    }
    let Some(index) = lsp.server_for(&query.path) else {
        let why = lsp.why_none(&query.path);
        return app.finish_calls(&query, Err(why));
    };
    lsp.open(&query.path);
    let server = lsp.server(index);
    let character = lsp::to_character(&query.at.text, query.at.column, server.encoding);
    let id = server.request(
        "textDocument/references",
        serde_json::json!({
            "textDocument": {"uri": lsp::uri(&full)},
            "position": {"line": query.at.line, "character": character},
            "context": {"includeDeclaration": true},
        }),
    );
    calls.insert((index, id), CallAsked { query, tries });
}

/// A server's answer about who calls a function: the files its references
/// are in. One that finds nothing, not even the definition, or refuses,
/// is asked again a little later, as it's still loading the project.
fn take_calls(
    lsp: &mut lsp::Lsp,
    app: &mut App,
    reply: lsp::Reply,
    call: CallAsked,
    later: &mut Vec<(Instant, CallAsked)>,
) {
    let name = lsp.server(reply.server).name.clone();
    let again = Instant::now() + Duration::from_secs(2);
    let gone = matches!(
        lsp.server(reply.server).state,
        lsp::server::State::Exited(_)
    );
    match reply.result {
        Ok(result) => {
            let places = lsp::locations(&result);
            if places.is_empty() && call.tries < CALL_TRIES && !gone {
                later.push((again, call));
                return;
            }
            if places.is_empty() {
                let why = format!("{name} found nothing, not even the definition");
                return app.finish_calls(&call.query, Err(why));
            }
            let workdir = lsp.workdir().to_path_buf();
            let paths = places
                .into_iter()
                .map(|(path, _, _)| {
                    path.strip_prefix(&workdir)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .into_owned()
                })
                .collect();
            app.finish_calls(&call.query, Ok((name, paths)));
        }
        Err(_) if call.tries < CALL_TRIES && !gone => later.push((again, call)),
        Err(e) => app.finish_calls(&call.query, Err(format!("{name}: {e}"))),
    }
}

/// What a request to a language server was for.
#[derive(Clone, Copy)]
enum Question {
    GoTo(app::GoTo),
    References,
    Hover,
}

impl Question {
    fn method(self) -> &'static str {
        match self {
            Question::GoTo(kind) => kind.method(),
            Question::References => "textDocument/references",
            Question::Hover => "textDocument/hover",
        }
    }
}

/// A question out to a language server: which request it is, what it was
/// for, what to say with the answer, and where the cursor was.
struct Asked {
    server: usize,
    id: u64,
    question: Question,
    note: Option<&'static str>,
    from: app::Place,
}

/// Asks `question` about `spot`, calling off the question still out, if any.
fn ask(
    lsp: &mut lsp::Lsp,
    app: &mut App,
    asked: &mut Option<Asked>,
    question: Question,
    spot: &app::Spot,
) {
    if let Some(old) = asked.take() {
        lsp.server(old.server).cancel(old.id);
    }
    match ask_about(lsp, question.method(), spot) {
        Ok((server, id, note)) => {
            *asked = Some(Asked {
                server,
                id,
                question,
                note,
                from: app.place(),
            })
        }
        Err(why) => app.message = Some(why),
    }
}

/// Sends a request about `spot` (`gd`, `gr`, `gh`…). Returns the server and
/// request id, and a note for when the code on disk isn't what's shown.
fn ask_about(
    lsp: &mut lsp::Lsp,
    method: &str,
    spot: &app::Spot,
) -> Result<(usize, u64, Option<&'static str>), String> {
    let Some(index) = lsp.server_for(&spot.path) else {
        return Err(format!(
            "No language server for {}: {}",
            spot.path,
            lsp.describe()
        ));
    };
    lsp.open(&spot.path);
    let full = lsp.workdir().join(&spot.path);
    let on_disk = fs::read_to_string(&full)
        .ok()
        .and_then(|text| text.lines().nth(spot.line as usize).map(str::to_string));
    let note = (on_disk.as_deref() != Some(spot.text.as_str()))
        .then_some("may be off: this revision isn't the one checked out");
    let server = lsp.server(index);
    let character = lsp::to_character(&spot.text, spot.column, server.encoding);
    let mut params = serde_json::json!({
        "textDocument": {"uri": lsp::uri(&full)},
        "position": {"line": spot.line, "character": character},
    });
    if method == "textDocument/references" {
        params["context"] = serde_json::json!({"includeDeclaration": true});
    }
    let id = server.request(method, params);
    Ok((index, id, note))
}

/// The places in a server's answer, with each file's text read from disk.
fn targets(lsp: &mut lsp::Lsp, server: usize, result: &serde_json::Value) -> Vec<app::Target> {
    let encoding = lsp.server(server).encoding;
    let workdir = lsp.workdir().to_path_buf();
    let mut files: HashMap<PathBuf, Option<diff::Source>> = HashMap::new();
    lsp::locations(result)
        .into_iter()
        .filter_map(|(path, line, character)| {
            let lines = files
                .entry(path.clone())
                .or_insert_with(|| {
                    let text = fs::read_to_string(&path).ok()?;
                    Some(Arc::new(text.lines().map(str::to_string).collect()))
                })
                .clone()?;
            let column = lines
                .get(line as usize)
                .map_or(0, |l| lsp::to_byte(l, character, encoding));
            let shown = path
                .strip_prefix(&workdir)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            Some(app::Target {
                path: shown,
                line: line as usize,
                column,
                lines,
            })
        })
        .collect()
}

/// Starts the language servers the diff's files need, so they're warm by
/// the first `gd`. Files are only sent once something is asked about them:
/// sending them all would have the servers check every one, which in a big
/// diff keeps them busy long after the review opens.
fn start_servers(lsp: &mut lsp::Lsp, app: &App) {
    let mut seen = std::collections::HashSet::new();
    for file in &app.diff.files {
        if file.new_path.is_some() && seen.insert(file.path()) {
            lsp.server_for(file.path());
        }
    }
}

/// Next to the review state, e.g. `.git/rrrev/worktree-comments.md`, so the
/// export doesn't show up as a change in the diff being reviewed.
fn default_export_path(state_file: &Path, format: Format) -> PathBuf {
    let stem = state_file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("review");
    state_file.with_file_name(format!("{stem}-comments.{}", format.extension()))
}

/// Hands the terminal to `$VISUAL`/`$EDITOR` on a temp file holding `initial`.
/// Returns the saved text, or `None` if the editor exited with an error
/// (like vim's `:cq`).
fn edit_in_editor(terminal: &mut DefaultTerminal, initial: &str) -> Result<Option<String>> {
    let path = std::env::temp_dir().join(format!("rrrev-comment-{}.md", std::process::id()));
    fs::write(&path, initial)?;
    let editor = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .unwrap_or_else(|_| "vi".to_string());

    // Through the shell so an editor with arguments (`code --wait`) works;
    // the path goes in as `$1` so it's never parsed as shell syntax.
    let status = hand_over(
        terminal,
        Command::new("sh")
            .arg("-c")
            .arg(format!("{editor} \"$1\""))
            .arg("sh")
            .arg(&path),
    )?
    .with_context(|| format!("cannot run editor `{editor}`"))?;
    let text = status
        .success()
        .then(|| fs::read_to_string(&path))
        .transpose()?;
    let _ = fs::remove_file(&path);
    Ok(text)
}

/// Runs `command` in rrrev's terminal, the screen handed over until it
/// exits and taken back after. The outer `Result` is the terminal's, the
/// inner one whether `command` could run at all.
fn hand_over(
    terminal: &mut DefaultTerminal,
    command: &mut Command,
) -> Result<std::io::Result<ExitStatus>> {
    disable_raw_mode()?;
    execute!(stdout(), LeaveAlternateScreen)?;
    let status = command.status();
    enable_raw_mode()?;
    execute!(stdout(), EnterAlternateScreen)?;
    terminal.clear()?;
    Ok(status)
}

/// Opens `file` in Neovim at `line` and `column`, from `workdir`.
fn open_in_neovim(
    terminal: &mut DefaultTerminal,
    workdir: &Path,
    file: &Path,
    line: u32,
    column: usize,
) -> Result<()> {
    // Inside Rex, Neovim floats over rrrev. If that fails, fall back to
    // taking over the pane.
    if let Some(pane) = rex::pane()
        && rex::open_in_neovim(&pane, workdir, file, line, column).is_ok()
    {
        return Ok(());
    }
    hand_over(
        terminal,
        Command::new("nvim")
            .current_dir(workdir)
            .arg(format!("+call cursor({line}, {column})"))
            .arg("--")
            .arg(file),
    )?
    .context("cannot run `nvim`")?;
    Ok(())
}

/// A file's text as the diff splits it, or `None` if it can't be read.
/// A file to show in the file view, unless it's binary.
fn read_text(path: &Path) -> Result<diff::Source, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    if bytes.iter().take(8000).any(|&b| b == 0) {
        return Err("a binary file, with no text to show".to_string());
    }
    Ok(diff::Sources::lines(&bytes))
}

fn read_source(path: &Path) -> Option<diff::Source> {
    watch::read(path)
}

/// Takes in what changed on disk since the last look: the diff `waiting`
/// from the watcher, and the file open in the file view if it's the
/// working tree's. Anything that did change lights up the title bar.
/// Loads the diff again for the review's sake (`I` switched, or the
/// originals reset) on a thread of its own, as it takes a moment, with the
/// status line saying so meanwhile. Switching to the change sets since the
/// originals when there are none brings the stack instead.
fn start_review_load(app: &mut App, source: &GitSource, done: Sender<ReviewLoad>) {
    let review = JjReview {
        originals: app.review.originals(),
        interdiff: app.interdiff,
        stack_order: app.stack_order,
        generation: app.source_generation,
    };
    // Shared with the watcher's handle too, so its loads follow along.
    source.set_jj_review(review.clone());
    let loader = match source.reopen() {
        Ok(loader) => loader,
        Err(e) => {
            app.message = Some(format!("error: {e:#}"));
            return;
        }
    };
    app.switching = Some(Instant::now());
    thread::spawn(move || {
        let load = || -> Result<(diff::Diff, String, bool)> {
            let mut diff = loader.load()?;
            let fell_back = review.interdiff && diff.files.is_empty();
            if fell_back {
                loader.set_jj_review(JjReview {
                    interdiff: false,
                    ..review.clone()
                });
                diff = loader.load()?;
            }
            Ok((diff, loader.describe(), fell_back))
        };
        // Nobody listening means rrrev quit meanwhile.
        let _ = done.send((review.generation, load()));
    });
}

fn follow_edits(
    app: &mut App,
    waiting: &mut Option<diff::Diff>,
    file_watch: &mut watch::FileWatch,
    source: &GitSource,
    highlighter: &mut Highlighter,
    lsp: &mut lsp::Lsp,
) {
    // Whether anything changed, and the files whose text did, for the
    // language servers.
    let mut any = false;
    let mut edited = Vec::new();
    // Per file of the diff, its index before, for what's kept of it.
    let mut kept: Vec<Option<usize>> = (0..app.diff.files.len()).map(Some).collect();
    if let Some(mut diff) = waiting.take() {
        let before = hunks_by_path(&app.diff);
        let after = hunks_by_path(&diff);
        let carried = diff.carry_over(&app.diff);
        if app.reload_diff(diff) {
            any = true;
            kept = carried;
            edited.extend(
                after
                    .into_iter()
                    .filter(|(path, ids)| before.get(path) != Some(ids))
                    .map(|(path, _)| path),
            );
        }
    }
    let shown = app
        .file_view
        .as_ref()
        .filter(|v| v.side == diff::Side::New)
        .map(|v| (v.path.clone(), v.lines.clone()));
    let seen = file_watch.check(
        source.workdir(),
        shown.as_ref().map(|(p, l)| (p.as_str(), l)),
        Instant::now(),
    );
    if let (Some(change), Some((path, _))) = (seen, shown) {
        let text = match change {
            watch::FileChange::Edited(text) => Some(text),
            watch::FileChange::Gone => None,
        };
        if app.reload_file(text) {
            any = true;
            edited.push(path);
        }
    }
    if !any {
        return;
    }
    edited.sort();
    edited.dedup();
    // Only what changed is highlighted and parsed again.
    highlighter.keep_files(&kept, &app.diff, &edited);
    for path in &edited {
        lsp.changed(path);
    }
    start_servers(lsp, app);
    app.updated = Some(Instant::now());
}

/// Each file's hunk ids, by path.
fn hunks_by_path(diff: &diff::Diff) -> HashMap<String, Vec<diff::HunkId>> {
    diff.files
        .iter()
        .map(|f| {
            (
                f.path().to_string(),
                f.hunks.iter().map(|h| h.id.clone()).collect(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_land_next_to_the_state_file() {
        let path = default_export_path(
            Path::new("/repo/.git/rrrev/worktree.json"),
            Format::Markdown,
        );
        assert_eq!(path, Path::new("/repo/.git/rrrev/worktree-comments.md"));
    }
}
