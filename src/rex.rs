//! Rex integration: when rrrev runs inside a Rex pane, Neovim opens in a
//! floating window over it instead of taking over the pane.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};

/// Where the floating window sits, as fractions of the Rex window.
const BOUNDS: [f64; 4] = [0.05, 0.05, 0.9, 0.9];

/// The pane rrrev runs in, if Rex started it and `rex` is on the PATH.
pub fn pane() -> Option<String> {
    let block = std::env::var("REX_BLOCK").ok().filter(|b| !b.is_empty())?;
    Command::new("rex")
        .arg("--help")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    Some(block)
}

/// Opens Neovim at `line` and `column` in a floating window over `pane`,
/// and returns once it's closed.
pub fn open_in_neovim(
    pane: &str,
    workdir: &Path,
    file: &Path,
    line: u32,
    column: usize,
) -> Result<()> {
    let request = layer_request(workdir, file, line, column);
    let reply = rex(
        &["api", "call", "-s", pane, "session.new_layer", "-"],
        Some(&request),
    )
    .context("cannot open a floating window in Rex")?;
    let block = block_id(&reply)?;
    // The window closes with Neovim, so waiting for the block is waiting
    // for the edit to end. A block that's already gone is just as done.
    let _ = rex(&["wait", "-s", pane, &block], None);
    Ok(())
}

/// The `session.new_layer` arguments for a floating Neovim.
fn layer_request(workdir: &Path, file: &Path, line: u32, column: usize) -> String {
    json!({
        "bounds": BOUNDS,
        "focus": true,
        "layout": {
            "block": {
                "flavor": "com.superlogical.terminal.shell",
                "label": "nvim",
                "options": {
                    "cwd": workdir,
                    "command": [
                        "nvim",
                        format!("+call cursor({line}, {column})"),
                        "--",
                        file,
                    ],
                },
            },
        },
    })
    .to_string()
}

/// The first new block's id in a `session.new_layer` reply.
fn block_id(reply: &str) -> Result<String> {
    let reply: Value = serde_json::from_str(reply).context("Rex sent back something unreadable")?;
    reply["block_ids"][0]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("Rex didn't say which window it opened"))
}

/// Runs `rex` with `args`, feeding it `input`, and returns what it printed.
fn rex(args: &[&str], input: Option<&str>) -> Result<String> {
    let mut child = Command::new("rex")
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("cannot run `rex`")?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin.write_all(input.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(anyhow!("{}", err.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_runs_nvim_at_the_cursor_in_the_workdir() {
        let request = layer_request(Path::new("/repo"), Path::new("/repo/a b.rs"), 12, 3);
        let v: Value = serde_json::from_str(&request).unwrap();
        let block = &v["layout"]["block"];
        assert_eq!(block["options"]["cwd"], "/repo");
        assert_eq!(
            block["options"]["command"],
            json!(["nvim", "+call cursor(12, 3)", "--", "/repo/a b.rs"])
        );
        assert_eq!(v["focus"], true);
    }

    #[test]
    fn reads_the_block_from_the_reply() {
        let reply = r#"{"layer_id":"layer:1","block_ids":["block:2"],"revision":4}"#;
        assert_eq!(block_id(reply).unwrap(), "block:2");
        assert!(block_id(r#"{"block_ids":[]}"#).is_err());
        assert!(block_id("nope").is_err());
    }
}
