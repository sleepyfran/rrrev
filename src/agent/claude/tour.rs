//! What the `claude` CLI is told to give a tour of the project: the big
//! picture (its parts, the ideas everything passes around, where things
//! go, its house rules) or one journey through the code, and what's worth
//! following next.

use crate::walkthrough::{MAX_FILE_LINES, MAX_JOURNEYS, WalkthroughRequest};

const INTRO: &str = "\
You give someone who just joined a project a tour of its code in their \
terminal, the way a senior teammate would on their first day. Be brief and \
concrete. You can read any file in the repository: open the code you talk \
about, look up definitions and callers, and never guess. The message starts \
with hints about the project: its folders, the files changed most lately \
and its docs. Read the docs that look like a guide for contributors first.";

const BIG_PICTURE: &str = "\
This is the big-picture tour. Don't go folder by folder or file by file: a \
newcomer can list files themselves. Teach what they can't see from a file \
list, in this order, each part a few steps:\n\
1. Group \"Map\": what the project is for, then its main parts and which \
uses which, one step. A snippet with a small text diagram of the parts and \
arrows between them helps here.\n\
2. Group \"Where it starts\": the entrypoint (main, the router, the app \
root) and the loop or flow everything else hangs off.\n\
3. Group \"Core ideas\": the two to four types or ideas the rest of the code \
passes around, a step each, showing where each is defined.\n\
4. Group \"Where things go\": the places someone extends (traits, \
registries, plugin points, route tables) and, for a common task like adding \
a command or an endpoint, which files to touch.\n\
5. Group \"House rules\": conventions the docs or the code insist on that a \
newcomer would otherwise break. Skip it when there are none.";

const JOURNEY: &str = "\
This tour follows one thing through the code, described in their words at \
the top of the message. Find where it enters (a key press, a request, a \
command, an event, a call into the library) and follow the calls inward to \
where it ends (storage, output, the screen, the reply). One step per hop \
that matters; skip trivial wrappers and say so in a few words. Show the \
real code, highlight the lines that hand off to the next step, and say in \
the body what's passed along. If it can't be found in the code, say so in \
`summary` and return no steps.";

const STEPS: &str = "\
Each step is one idea. The `title` is a few words. The `body` is Markdown \
for a narrow terminal pane: one to four short sentences on what the code \
does and why it's built that way, plus anything surprising a newcomer \
should watch for. Don't narrate what the code already shows. Use `inline \
code` for names; no headings, tables or code blocks: code goes in `show`.";

/// What `show` takes; `{max}` is the most lines a file piece shows.
const PIECES: &str = "\
`show` is what goes on screen next to the body, in one column the reader \
scrolls: one piece, several when the idea spans them, or none. The pieces:\n\
- `{\"kind\":\"file\",\"path\":\"<path>\",\"from\":<n>,\"to\":<n>}`: lines \
of a file as it is now. Paths are from the repository root. Keep ranges \
tight, a type or a function rather than a file; at most {max} lines are \
shown. Check the line numbers by reading the file.\n\
- `{\"kind\":\"snippet\",\"code\":\"…\",\"language\":\"<tag>\"}`: something \
you write yourself, like a diagram of the parts, the shape of the data \
passed along or an example call. Only when it's clearer than the real \
code.\n\
Any piece takes a `caption`, a few words on what it is (\"the entrypoint\", \
\"who calls it\"). File pieces take `highlight`, a list of \
`{\"from\":<n>,\"to\":<n>}` line ranges marking the lines the body talks \
about; the rest is dimmed.";

const LAYERS: &str = "\
The project names its architecture layers, outermost first: {layers}. The \
hints list the files in each. Use them for the map, and on a journey set \
each step's `group` to the layer its code is in, spelled as listed.";

const END: &str = "\
Use 5 to 12 steps. Then `summary`: two or three sentences of Markdown, the \
opening slide: what the project (or the journey) is in a nutshell. Last, \
`journeys`: up to {journeys} things worth following through the code next, \
the flows a newcomer will meet first, each with a `title` of a few words \
(\"What happens on a key press\") and `about`, one sentence saying what to \
follow and where it starts. Don't suggest the one just taken.";

pub const SCHEMA: &str = r#"{"type":"object","properties":{"summary":{"type":"string"},"steps":{"type":"array","items":{"type":"object","properties":{"title":{"type":"string"},"group":{"type":"string"},"body":{"type":"string"},"show":{"type":"array","items":{"type":"object","properties":{"kind":{"type":"string","enum":["file","snippet"]},"path":{"type":"string"},"from":{"type":"integer"},"to":{"type":"integer"},"highlight":{"type":"array","items":{"type":"object","properties":{"from":{"type":"integer"},"to":{"type":"integer"}},"required":["from","to"]}},"code":{"type":"string"},"language":{"type":"string"},"caption":{"type":"string"}},"required":["kind"]}}},"required":["title","body","show"]}},"journeys":{"type":"array","items":{"type":"object","properties":{"title":{"type":"string"},"about":{"type":"string"}},"required":["title","about"]}}},"required":["summary","steps","journeys"]}"#;

/// The system prompt for a tour: the big picture, or the journey in
/// `request.focus`.
pub fn system_prompt(request: &WalkthroughRequest) -> String {
    let mut parts = vec![INTRO.to_string()];
    parts.push(match request.focus {
        Some(_) => JOURNEY.to_string(),
        None => BIG_PICTURE.to_string(),
    });
    if !request.layers.is_empty() {
        let layers: Vec<String> = request
            .layers
            .iter()
            .enumerate()
            .map(|(i, name)| format!("{}. {name}", i + 1))
            .collect();
        parts.push(LAYERS.replace("{layers}", &layers.join(", ")));
    }
    parts.push(STEPS.to_string());
    parts.push(PIECES.replace("{max}", &MAX_FILE_LINES.to_string()));
    parts.push(END.replace("{journeys}", &MAX_JOURNEYS.to_string()));
    parts.join("\n\n")
}

/// The message: what to follow, if anything, then the hints.
pub fn prompt(request: &WalkthroughRequest) -> String {
    let hints = request.hints.trim();
    match &request.focus {
        Some(focus) => format!("Follow this through the code: {}\n\n{hints}", focus.trim()),
        None => format!("Give me the big picture of this project.\n\n{hints}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::DiffRequest;
    use crate::diff::Diff;

    fn request(focus: Option<&str>, layers: &[&str]) -> WalkthroughRequest {
        WalkthroughRequest {
            diff: DiffRequest::from_diff("", &Diff::default()),
            focus: focus.map(str::to_string),
            layers: layers.iter().map(|l| l.to_string()).collect(),
            tour: true,
            hints: "Folders:\n- src (12 files)\n".into(),
        }
    }

    #[test]
    fn the_big_picture_or_a_journey() {
        let big = request(None, &[]);
        assert!(system_prompt(&big).contains("big-picture tour"));
        assert!(!system_prompt(&big).contains("architecture layers"));
        assert!(prompt(&big).starts_with("Give me the big picture"));
        assert!(prompt(&big).contains("- src (12 files)"));

        let journey = request(Some(" a key press "), &["UI", "Core"]);
        let system = system_prompt(&journey);
        assert!(system.contains("follows one thing"));
        assert!(system.contains("outermost first: 1. UI, 2. Core."));
        assert!(prompt(&journey).starts_with("Follow this through the code: a key press\n\n"));
    }

    #[test]
    fn the_schema_is_json() {
        let schema: serde_json::Value = serde_json::from_str(SCHEMA).unwrap();
        assert!(schema["properties"]["journeys"].is_object());
    }
}
