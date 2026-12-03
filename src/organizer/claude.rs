use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::{Cancel, OrganizeRequest, Organizer, Plan};
use crate::ask::{AskRequest, Assistant};
use crate::walkthrough::{Narrator, Walkthrough};

const SYSTEM_PROMPT: &str = "\
You plan code reviews. You get a diff split into hunks, each introduced by a \
line `=== <id> <path> <hunk header>`. Group the hunks into a short, ordered \
list of review steps so a reviewer can read the change like a story. Always \
go from the entrypoint inward, the way a request or a user action travels: \
start at the layer the outside world touches, then follow the call chain \
into the layers it depends on, ending at the innermost one. Never start at \
the bottom and work up. Find the entrypoint from what the diff touches: \
in a frontend app, begin with the screens and components the user sees, \
then the hooks and state they use, then the data fetching and API clients, \
then the types and schemas underneath; in an API or backend service, begin \
with the routes, handlers or controllers, then the services and business \
logic they call, then the repositories and data access, then models, \
migrations and schemas; in a CLI, begin with argument parsing and commands, \
then the logic they run, then I/O and storage; in a library, begin with the \
public API, then the internals behind it. Mixed changes (say a backend and \
a frontend in one diff) follow the same rule per slice: pick the slice a \
user or caller hits first, and walk it inward before starting the next. \
When the diff has no clear entrypoint, order from the most outward-facing \
code to the most foundational. Tests go after the code they cover, or \
beside it when they cover a single group, then documentation, \
configuration and generated files last. Hunks marked as plumbing \
only change imports or exports: put them with the code that needs them, or \
last when nothing does. Keep hunks that belong \
together in one group even when they are in different files. Aim for 3 to 9 \
groups, fewer for a small diff. Give each group a title of a few words and a \
one-sentence rationale saying what it changes and why it comes at this point. \
Within a group, list hunks in the order they should be read. Use every hunk \
id exactly once, copied exactly. Also add a few notes, only where they earn \
their place: a subtle behaviour change, a risk, an edge case, something a \
reviewer could easily miss. Each note names its hunk id, optionally the \
new-side line number it is about, and says in one or two sentences what to \
check. Most hunks need no note; a small diff may need none at all.";

const SCHEMA: &str = r#"{"type":"object","properties":{"groups":{"type":"array","items":{"type":"object","properties":{"title":{"type":"string"},"rationale":{"type":"string"},"hunks":{"type":"array","items":{"type":"string"}}},"required":["title","rationale","hunks"]}},"notes":{"type":"array","items":{"type":"object","properties":{"hunk":{"type":"string"},"line":{"type":"integer"},"text":{"type":"string"}},"required":["hunk","text"]}}},"required":["groups"]}"#;

const WALKTHROUGH_SYSTEM_PROMPT: &str = "\
You walk a reviewer through a code change, the way the author would present \
it to a colleague on slides. You get a diff split into hunks, each introduced \
by a line `=== <id> <path> <hunk header>`, and each line led by its new-side \
line number (blank for removed lines). You can read any file in the \
repository with your tools: look things up (definitions, callers, tests) \
rather than guess.\n\n\
First sort every hunk into important or plumbing. Plumbing is what a \
reviewer can take on trust: imports and exports, renames carried through \
call sites, formatting, mechanical wiring, boilerplate a new signature \
forces, version bumps, lockfiles and generated files. Hunks marked as \
plumbing in the diff usually are. List the ids of plumbing hunks in \
`plumbing`; they stay out of the slides.\n\n\
Then write slides over the important hunks, in the order that makes the \
change easiest to follow. Always go from the entrypoint inward, the way a \
request or a user action travels: start at the layer the outside world \
touches, then follow the call chain into the layers it depends on, ending at \
the innermost one. Never start at the bottom and work up. In a frontend app, \
begin with the screens and components the user sees, then the hooks and \
state they use, then the data fetching and API clients, then the types and \
schemas underneath; in an API or backend service, begin with the routes, \
handlers or controllers, then the services and business logic they call, \
then the repositories and data access, then models, migrations and schemas; \
in a CLI, begin with argument parsing and commands, then the logic they run, \
then I/O and storage; in a library, begin with the public API, then the \
internals behind it. A diff mixing several slices (a backend and a frontend, \
say) follows the same rule per slice: walk the one a user or caller hits \
first all the way inward before starting the next. With no clear \
entrypoint, go from the most outward-facing code to the most foundational. \
Tests come after the code they cover, then configuration. Since each slide \
connects to the ones before it, introduce what a slide relies on from \
further in as something coming up next, rather than explaining it early. \
Each slide is one idea. Its `title` is a few words. Its \
`body` is Markdown for a narrow terminal pane: what the code on the slide \
does, why, how it connects to the slides before it, and anything to check \
closely (a subtle behaviour change, a risk, an edge case). Keep it to a \
short paragraph or two, a list where it helps; use `inline code` for names; \
no headings, no tables, and no code blocks repeating the code, which is \
shown next to the text. Its `code` lists what the slide is about, in reading \
order: a hunk id, and optionally `from` and `to`, new-side line numbers, to \
show only part of a long hunk. A hunk may be split across slides with line \
ranges, or appear on more than one. Every important hunk belongs on at least \
one slide. A hunk cut short because the diff is too large says so: you may \
read the rest of the file with your tools, but its removed lines are gone, \
so say on the slide when part of a hunk went unseen rather than guess at \
it. Copy hunk ids exactly. Aim for 3 to 12 slides, fewer for a small \
change. Last, `summary`: two to four sentences of Markdown on what the \
change does as a whole and how the walkthrough goes about it.";

const WALKTHROUGH_SCHEMA: &str = r#"{"type":"object","properties":{"summary":{"type":"string"},"plumbing":{"type":"array","items":{"type":"string"}},"slides":{"type":"array","items":{"type":"object","properties":{"title":{"type":"string"},"body":{"type":"string"},"code":{"type":"array","items":{"type":"object","properties":{"hunk":{"type":"string"},"from":{"type":"integer"},"to":{"type":"integer"}},"required":["hunk"]}}},"required":["title","body","code"]}}},"required":["summary","plumbing","slides"]}"#;

const ASK_SYSTEM_PROMPT: &str = "\
You help someone review a code change in their terminal. They point at some \
code in the diff and ask about it. You can read any file in the repository \
with your tools, so look things up (callers, definitions, tests, docs) rather \
than guess, and say when something can't be told from the code. Answer in \
Markdown for a narrow terminal pane: lead with the answer, keep paragraphs \
short, use lists and `inline code` where they help, and fence code blocks \
with their language, only when the code helps. No headings, no tables.";

/// Plans with the `claude` CLI in print mode, with no tools and our own system
/// prompt, so it only reads the diff it's given.
pub struct ClaudeCli {
    pub program: String,
    pub model: Option<String>,
}

impl ClaudeCli {
    /// `$RRREV_CLAUDE` picks the executable (default `claude`) and
    /// `$RRREV_MODEL` the model (default: the CLI's own).
    pub fn from_env() -> Self {
        Self {
            program: std::env::var("RRREV_CLAUDE").unwrap_or_else(|_| "claude".to_string()),
            model: std::env::var("RRREV_MODEL").ok().filter(|m| !m.is_empty()),
        }
    }
}

impl Organizer for ClaudeCli {
    fn organize(&self, request: &OrganizeRequest, cancel: &Cancel) -> Result<Plan> {
        let args = [
            "--tools",
            "",
            "--system-prompt",
            SYSTEM_PROMPT,
            "--json-schema",
            SCHEMA,
        ];
        let (stdout, outcome) = self.run(&args, request.to_prompt(), cancel)?;
        let parsed = parse_response(&stdout);
        self.finish(outcome, &stdout, parsed)
    }
}

impl Narrator for ClaudeCli {
    /// Read-only tools, like the ask panel, so the explanations can draw on
    /// the code around the diff.
    fn walk_through(&self, request: &OrganizeRequest, cancel: &Cancel) -> Result<Walkthrough> {
        let args = [
            "--tools",
            "Read,Grep,Glob",
            "--system-prompt",
            WALKTHROUGH_SYSTEM_PROMPT,
            "--json-schema",
            WALKTHROUGH_SCHEMA,
        ];
        let (stdout, outcome) = self.run(&args, request.to_numbered_prompt(), cancel)?;
        let parsed = parse_structured(&stdout, "a walkthrough");
        self.finish(outcome, &stdout, parsed)
    }
}

impl Assistant for ClaudeCli {
    /// Read-only tools, so it can look around the repository it runs in but
    /// never change it.
    fn ask(&self, request: &AskRequest, cancel: &Cancel) -> Result<String> {
        let args = [
            "--tools",
            "Read,Grep,Glob",
            "--system-prompt",
            ASK_SYSTEM_PROMPT,
        ];
        let (stdout, outcome) = self.run(&args, request.to_prompt(), cancel)?;
        let parsed = parse_text(&stdout);
        self.finish(outcome, &stdout, parsed)
    }
}

/// How a finished `claude` run went: its exit status, what it printed on
/// stderr, and whether the prompt made it onto stdin.
struct Outcome {
    status: std::process::ExitStatus,
    stderr: String,
    written: std::io::Result<()>,
}

impl ClaudeCli {
    /// Runs the CLI in print mode with `args` and `prompt` on stdin, until
    /// it exits or `cancel` fires. Returns what it printed.
    fn run(&self, args: &[&str], prompt: String, cancel: &Cancel) -> Result<(String, Outcome)> {
        let mut command = Command::new(&self.program);
        command
            .args(["-p", "--output-format", "json", "--no-session-persistence"])
            .args(args);
        if let Some(model) = &self.model {
            command.args(["--model", model]);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("cannot run `{}`", self.program))?;

        // Each pipe gets its own thread so neither side can block the other
        // on a full buffer, and this one is free to watch for `cancel`.
        let mut stdin = child.stdin.take().expect("stdin is piped");
        let writer = thread::spawn(move || stdin.write_all(prompt.as_bytes()));
        let stdout = read_in_background(child.stdout.take().expect("stdout is piped"));
        let stderr = read_in_background(child.stderr.take().expect("stderr is piped"));

        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if cancel.is_cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                bail!("cancelled");
            }
            thread::sleep(POLL);
        };
        let stdout = stdout.join().expect("stdout reader panicked")?;
        let stderr = stderr.join().expect("stderr reader panicked")?;
        let written = writer.join().expect("stdin writer panicked");
        Ok((
            stdout,
            Outcome {
                status,
                stderr,
                written,
            },
        ))
    }

    /// The parsed answer of a successful run, or why the run failed.
    fn finish<T>(&self, outcome: Outcome, stdout: &str, parsed: Result<T>) -> Result<T> {
        let Outcome {
            status,
            stderr,
            written,
        } = outcome;
        if status.success() {
            written?;
            return parsed;
        }
        // Failures usually still print a JSON result saying why; otherwise
        // the reason is on stderr.
        let reason = match parsed {
            Err(e) if !stdout.trim().is_empty() => format!("{e:#}"),
            _ => stderr.trim().to_string(),
        };
        bail!("`{}` failed ({status}): {reason}", self.program)
    }
}

/// How often a running organizer checks whether it was cancelled.
const POLL: Duration = Duration::from_millis(50);

fn read_in_background(
    mut pipe: impl Read + Send + 'static,
) -> thread::JoinHandle<std::io::Result<String>> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    })
}

/// Reads the text answer out of the `--output-format json` envelope.
fn parse_text(stdout: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Envelope {
        #[serde(default)]
        is_error: bool,
        result: Option<String>,
    }
    let envelope: Envelope =
        serde_json::from_str(stdout.trim()).context("unexpected output from claude")?;
    match (envelope.is_error, envelope.result) {
        (true, result) => bail!(
            "{}",
            result.unwrap_or_else(|| "claude reported an error".to_string())
        ),
        (false, Some(text)) if !text.trim().is_empty() => Ok(text.trim().to_string()),
        (false, _) => bail!("claude gave no answer"),
    }
}

/// Reads a plan out of the `--output-format json` envelope.
fn parse_response(stdout: &str) -> Result<Plan> {
    parse_structured(stdout, "a plan")
}

/// Reads the `--json-schema` answer, `what` it should be, out of the
/// `--output-format json` envelope.
fn parse_structured<T: DeserializeOwned>(stdout: &str, what: &str) -> Result<T> {
    #[derive(Deserialize)]
    struct Envelope<T> {
        #[serde(default)]
        is_error: bool,
        result: Option<String>,
        structured_output: Option<T>,
    }
    let envelope: Envelope<T> =
        serde_json::from_str(stdout.trim()).context("unexpected output from claude")?;
    if envelope.is_error {
        bail!(
            "{}",
            envelope
                .result
                .unwrap_or_else(|| "claude reported an error".to_string())
        );
    }
    match (envelope.structured_output, envelope.result) {
        (Some(answer), _) => Ok(answer),
        // Older CLIs return the JSON as text only.
        (None, Some(text)) => {
            serde_json::from_str(&text).with_context(|| format!("claude did not return {what}"))
        }
        (None, None) => bail!("claude did not return {what}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::Diff;

    const PLAN_JSON: &str =
        r#"{"groups":[{"title":"Core","rationale":"Types first.","hunks":["abc"]}]}"#;

    #[test]
    fn reads_structured_output() {
        let stdout = format!(
            r#"{{"type":"result","is_error":false,"result":"…","structured_output":{PLAN_JSON}}}"#
        );
        let plan = parse_response(&stdout).unwrap();
        assert_eq!(plan.groups[0].title, "Core");
        assert_eq!(plan.groups[0].hunks[0].as_str(), "abc");
    }

    #[test]
    fn falls_back_to_the_result_text() {
        let stdout = serde_json::json!({ "is_error": false, "result": PLAN_JSON }).to_string();
        assert_eq!(parse_response(&stdout).unwrap().groups.len(), 1);
    }

    #[test]
    fn reads_plain_answers() {
        let stdout = r#"{"is_error":false,"result":"  It rounds down.\n"}"#;
        assert_eq!(parse_text(stdout).unwrap(), "It rounds down.");
        assert!(parse_text(r#"{"is_error":false,"result":""}"#).is_err());
        assert_eq!(
            parse_text(r#"{"is_error":true,"result":"nope"}"#)
                .unwrap_err()
                .to_string(),
            "nope"
        );
    }

    #[test]
    fn reads_plans_with_notes() {
        let stdout = r#"{"is_error":false,"structured_output":{"groups":[],"notes":[{"hunk":"abc","line":12,"text":"Check the bound."}]}}"#;
        let plan = parse_response(stdout).unwrap();
        assert_eq!(plan.notes[0].line, Some(12));
        // Plans saved before notes existed still load.
        assert!(
            parse_response(&format!(r#"{{"structured_output":{PLAN_JSON}}}"#))
                .unwrap()
                .notes
                .is_empty()
        );
    }

    #[test]
    fn reads_walkthroughs() {
        let stdout = r#"{"is_error":false,"structured_output":{"summary":"Adds X.","plumbing":["p"],"slides":[{"title":"Types","body":"The `X` type.","code":[{"hunk":"abc","from":3,"to":9},{"hunk":"def"}]}]}}"#;
        let walkthrough: Walkthrough = parse_structured(stdout, "a walkthrough").unwrap();
        assert_eq!(walkthrough.slides[0].code[0].from, Some(3));
        assert_eq!(walkthrough.slides[0].code[1].to, None);
        assert_eq!(walkthrough.plumbing[0].as_str(), "p");
        let error = parse_structured::<Walkthrough>(r#"{"result":null}"#, "a walkthrough");
        assert_eq!(
            error.unwrap_err().to_string(),
            "claude did not return a walkthrough"
        );
    }

    #[test]
    fn reports_errors() {
        let stdout = r#"{"is_error":true,"result":"Credit balance is too low"}"#;
        assert_eq!(
            parse_response(stdout).unwrap_err().to_string(),
            "Credit balance is too low"
        );
        assert!(parse_response("not json").is_err());
    }

    /// Runs a stand-in for `claude` that checks its arguments and stdin.
    #[cfg(unix)]
    #[test]
    fn runs_the_cli_with_the_prompt_on_stdin() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake-claude");
        let envelope = format!(r#"{{"is_error":false,"structured_output":{PLAN_JSON}}}"#);
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n\
                 case \"$*\" in *--json-schema*) ;; *) echo 'no schema' >&2; exit 1 ;; esac\n\
                 grep -q 'Diff under review: test' || {{ echo 'no prompt' >&2; exit 1; }}\n\
                 echo '{envelope}'\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let cli = ClaudeCli {
            program: script.display().to_string(),
            model: Some("sonnet".into()),
        };
        let request = OrganizeRequest::from_diff("test", &Diff::default());
        assert_eq!(
            cli.organize(&request, &Cancel::default()).unwrap().groups[0].title,
            "Core"
        );

        let missing = ClaudeCli {
            program: dir.path().join("nope").display().to_string(),
            model: None,
        };
        let error = missing.organize(&request, &Cancel::default()).unwrap_err();
        assert!(error.to_string().starts_with("cannot run"));
    }

    #[cfg(unix)]
    #[test]
    fn cancelling_kills_the_cli() {
        use std::os::unix::fs::PermissionsExt;
        use std::time::Instant;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("slow-claude");
        std::fs::write(&script, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let cli = ClaudeCli {
            program: script.display().to_string(),
            model: None,
        };
        let cancel = Cancel::default();
        let canceller = cancel.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            canceller.cancel();
        });
        let started = Instant::now();
        let request = OrganizeRequest::from_diff("test", &Diff::default());
        let error = cli.organize(&request, &cancel).unwrap_err();
        assert_eq!(error.to_string(), "cancelled");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
