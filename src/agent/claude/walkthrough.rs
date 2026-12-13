//! What the `claude` CLI is told to write a walkthrough: the pieces a step
//! can show, the order to go in (by the project's layers when it has
//! them), and the part of the change to stick to when the reviewer asks.

use crate::walkthrough::{MAX_FILE_LINES, WalkthroughRequest};

const INTRO: &str = "\
You walk a reviewer through a code change in their terminal, the way the \
author would present it to a colleague. Be brief. The diff comes as hunks, \
each introduced by `=== <id> <path> <hunk header>`, with each line led by \
its new-side line number (blank for removed lines). You can read any file \
in the repository: look up definitions, callers and tests instead of \
guessing.";

const PLUMBING: &str = "\
First sort every hunk into important or plumbing. Plumbing is what a \
reviewer can take on trust: imports and exports, renames carried through \
call sites, formatting, mechanical wiring, boilerplate a new signature \
forces, version bumps, lockfiles and generated files. Hunks marked as \
plumbing in the diff usually are. List their ids in `plumbing`; they stay \
out of the steps.";

const FOCUS: &str = "\
The reviewer asked to be walked through one part of the change only, \
described in their own words at the top of the message. Cover just that: \
the hunks that make it up and those it depends on, plus code from outside \
the diff where it helps. Leave every other hunk out, including from \
`plumbing`, which only lists plumbing hunks of that part. If nothing in the \
diff is about it, say so in `summary` and return no steps.";

const ORDER: &str = "\
Then write steps over the important hunks, going from the entrypoint \
inward, the way a request or user action travels: start at the layer the \
outside world touches, follow the calls into the layers it depends on, end \
at the innermost. Never start at the bottom. In a frontend app: screens and \
components, then hooks and state, then data fetching, then types and \
schemas. In a backend: routes and handlers, then services, then data \
access, then models and migrations. In a CLI: argument parsing and \
commands, then the logic they run, then I/O and storage. In a library: the \
public API, then the internals. With no clear entrypoint, go from the most \
outward-facing code to the most foundational. When the steps fall into \
parts (a frontend and a backend, say), give each step a short `group` \
naming its part.";

const SLICES: &str = "\
When the diff mixes several slices, follow the same rule per slice: finish \
the one a user or caller hits first before starting the next. Tests come \
after the code they cover, then configuration. If a step relies on \
something further in, mention it as coming up instead of explaining it \
early.";

const STEPS: &str = "\
Each step is one idea. The `title` is a few words. The `body` is Markdown \
for a narrow terminal pane: one to three short sentences on what the code \
does and why, plus a note on anything to check closely (a subtle behaviour \
change, a risk, an edge case). Don't narrate what the code already shows or \
repeat earlier steps. Use `inline code` for names; no headings, tables or \
code blocks: code goes in `show`.";

/// What `show` takes; `{max}` is the most lines a file piece shows.
const PIECES: &str = "\
`show` is what goes on screen next to the body, in one column the reviewer \
scrolls. Put on it only what the step needs: one piece, several side by \
side when the idea spans them, or none. The pieces:\n\
- `{\"kind\":\"hunk\",\"hunk\":\"<id>\"}`: a hunk of the diff. `from` and \
`to` (new-side line numbers) show part of a long one. A hunk may be split \
across steps or appear on more than one. Every important hunk belongs on at \
least one step. Copy ids exactly.\n\
- `{\"kind\":\"file\",\"path\":\"<path>\",\"from\":<n>,\"to\":<n>}`: lines \
of a file as it is after the change (add `\"side\":\"old\"` for before), \
changed or not. Use it for code the diff doesn't show: a caller, a \
definition a hunk uses, the code a new branch skips. Paths are from the \
repository root. Keep ranges tight, a function rather than a file; at most \
{max} lines are shown.\n\
- `{\"kind\":\"snippet\",\"code\":\"…\",\"language\":\"<tag>\"}`: code you \
write yourself, shown as illustrative, such as the shape of data passed \
between steps or an example call. Only when it is clearer than the real \
code, and never to repeat code already on screen.\n\
Any piece takes a `caption`, a few words on what it is (\"the caller\", \
\"before the change\"). Hunk and file pieces take `highlight`, a list of \
`{\"from\":<n>,\"to\":<n>}` ranges numbered like `from` and `to`, marking \
the lines the body talks about; the rest is dimmed. Use it when a piece is \
longer than the point it makes.";

const END: &str = "\
Use 3 to 12 steps, fewer for a small change or a narrow part of one. A hunk \
cut short because the diff is too large says so: you may read the rest of \
the file, but its removed lines are gone, so say on the step when part of a \
hunk went unseen. Last, `summary`: one or two sentences of Markdown on what \
the change (or the part asked about) does overall.";

pub const SCHEMA: &str = r#"{"type":"object","properties":{"summary":{"type":"string"},"plumbing":{"type":"array","items":{"type":"string"}},"steps":{"type":"array","items":{"type":"object","properties":{"title":{"type":"string"},"group":{"type":"string"},"body":{"type":"string"},"show":{"type":"array","items":{"type":"object","properties":{"kind":{"type":"string","enum":["hunk","file","snippet"]},"hunk":{"type":"string"},"path":{"type":"string"},"side":{"type":"string","enum":["new","old"]},"from":{"type":"integer"},"to":{"type":"integer"},"highlight":{"type":"array","items":{"type":"object","properties":{"from":{"type":"integer"},"to":{"type":"integer"}},"required":["from","to"]}},"code":{"type":"string"},"language":{"type":"string"},"caption":{"type":"string"}},"required":["kind"]}}},"required":["title","body","show"]}}},"required":["summary","plumbing","steps"]}"#;

/// The system prompt for `request`: the order goes by the project's layers
/// when it has them, and a focus limits what's covered.
pub fn system_prompt(request: &WalkthroughRequest) -> String {
    let mut parts = vec![INTRO.to_string(), PLUMBING.to_string()];
    if request.focus.is_some() {
        parts.push(FOCUS.to_string());
    }
    if request.layers.is_empty() {
        parts.push(format!("{ORDER} {SLICES}"));
    } else {
        let layers: Vec<String> = request
            .layers
            .iter()
            .enumerate()
            .map(|(i, name)| format!("{}. {name}", i + 1))
            .collect();
        parts.push(format!(
            "Then write steps over the important hunks. The project names its \
             architecture layers, outermost first: {}. Each hunk in a layer \
             says which in a `(layer: …)` line. Start in the outermost layer \
             the change touches and work inward along the calls, one layer \
             after the next, the way a request travels; never start at the \
             bottom. Set each step's `group` to its layer, spelled as listed; \
             a step about code outside the layers gets a short group of your \
             own. {SLICES}",
            layers.join(", ")
        ));
    }
    parts.push(STEPS.to_string());
    parts.push(PIECES.replace("{max}", &MAX_FILE_LINES.to_string()));
    parts.push(END.to_string());
    parts.join("\n\n")
}

/// The message: the part asked about, if any, then the diff.
pub fn prompt(request: &WalkthroughRequest) -> String {
    let diff = request.diff.to_prompt();
    match &request.focus {
        Some(focus) => format!(
            "Walk me through only this part of the change: {}\n\n{diff}",
            focus.trim()
        ),
        None => diff,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::DiffRequest;
    use crate::diff::Diff;

    fn request(focus: Option<&str>, layers: &[&str]) -> WalkthroughRequest {
        WalkthroughRequest {
            diff: DiffRequest::from_diff("main..feat", &Diff::default()),
            focus: focus.map(str::to_string),
            layers: layers.iter().map(|l| l.to_string()).collect(),
            tour: false,
            hints: String::new(),
        }
    }

    #[test]
    fn the_order_follows_the_layers_when_there_are_some() {
        let plain = system_prompt(&request(None, &[]));
        assert!(plain.contains("In a frontend app"));
        assert!(!plain.contains("architecture layers"));
        assert!(!plain.contains("one part of the change only"));
        assert!(plain.contains(&format!("at most {MAX_FILE_LINES} lines")));

        let layered = system_prompt(&request(None, &["Screens", "Data"]));
        assert!(layered.contains("outermost first: 1. Screens, 2. Data."));
        assert!(!layered.contains("In a frontend app"));
    }

    #[test]
    fn a_focus_leads_the_message_and_narrows_the_prompt() {
        let request = request(Some(" how errors reach the UI "), &[]);
        assert!(system_prompt(&request).contains("one part of the change only"));
        assert!(prompt(&request).starts_with(
            "Walk me through only this part of the change: how errors reach the UI\n\n\
             Diff under review: main..feat\n"
        ));
    }

    #[test]
    fn the_schema_is_json() {
        let schema: serde_json::Value = serde_json::from_str(SCHEMA).unwrap();
        assert!(schema["properties"]["steps"].is_object());
    }
}
