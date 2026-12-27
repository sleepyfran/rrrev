//! Lua: which files a file loads, by the names in its `require`, `dofile`
//! and `loadfile` calls (and the Playdate SDK's `import`), and the functions
//! it defines. A module's name is its path from some root that only the
//! running program knows, so roots are guessed: `lua/` in Neovim plugins,
//! `src/`, and the folders around the file asking.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::functions::{Code, Def};
use super::lex::{self, Syntax};

/// Long comments and strings are told apart by how many `=` they have, and
/// each is listed as a block comment, the only kind that closes with
/// something other than what opened it. Line comments come after them, as
/// `--[[` starts with `--`.
pub(super) const SYNTAX: Syntax = Syntax {
    line_comments: &[],
    block_comments: &[
        ("--[[", "]]"),
        ("--[=[", "]=]"),
        ("--[==[", "]==]"),
        ("--[===[", "]===]"),
        ("--[====[", "]====]"),
        ("--", "\n"),
        ("[[", "]]"),
        ("[=[", "]=]"),
        ("[==[", "]==]"),
        ("[===[", "]===]"),
        ("[====[", "]====]"),
    ],
    nested: false,
    strings: &["\"", "'"],
    char_literals: false,
    raw_strings: false,
    multiline_strings: false,
    swift_strings: false,
};

pub const EXTENSIONS: &[&str] = &["lua"];

/// What a file asks to load.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Load {
    /// `require "a.b"`, as `a/b`.
    Module(String),
    /// `dofile "a/b.lua"`: a file's path.
    File(String),
}

/// The string literal at the start of `text`, without its quotes, and what
/// comes after it. `None` for one with escapes, which no path needs.
fn literal(text: &str) -> Option<(&str, &str)> {
    let quote = text.chars().next()?;
    if quote == '"' || quote == '\'' {
        let (inner, rest) = text[1..].split_once(quote)?;
        return (!inner.contains(['\\', '\n'])).then_some((inner, rest));
    }
    let level = text.strip_prefix('[')?;
    let equals = level.len() - level.trim_start_matches('=').len();
    let body = level[equals..].strip_prefix('[')?;
    body.split_once(&format!("]{}]", "=".repeat(equals)))
}

/// The files `text` loads by a name written out in the call.
fn loads(text: &str) -> Vec<Load> {
    // Calls are found with strings blanked, so one inside a string doesn't
    // count; the name is then read from the text, at the same place.
    let code = lex::strip(text, &SYNTAX, false);
    let c = Code::new(&code);
    let mut out = Vec::new();
    for i in 0..c.toks.len() {
        let Some(word @ ("require" | "dofile" | "loadfile" | "import")) = c.ident(i) else {
            continue;
        };
        // `lazy.require "a"`, a common wrapper, still loads `a`; `x:require`
        // and `x.import` are something else.
        if i > 0 && (c.is(i - 1, ':') || c.is(i - 1, '.') && word != "require") {
            continue;
        }
        // `require "a"`, `require("a")` or `pcall(require, "a")`.
        let bracketed = c.is(i + 1, '(') || c.is(i + 1, ',');
        let from = c.toks[i + usize::from(bracketed)].end;
        let Some((name, rest)) = text.get(from..).and_then(|t| literal(t.trim_start())) else {
            continue;
        };
        // `require("a." .. name)` isn't a name yet.
        if bracketed && !rest.trim_start().starts_with([')', ',']) {
            continue;
        }
        let relative = name.starts_with("./") || name.starts_with("../");
        out.push(if word == "require" && !relative {
            Load::Module(name.replace('.', "/"))
        } else if word == "dofile" || word == "loadfile" || name.ends_with(".lua") {
            Load::File(name.to_string())
        } else {
            Load::File(format!("{name}.lua"))
        });
    }
    out
}

/// The folders `path` is in.
fn folders(path: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    parts
}

/// How many folders two paths share from the start.
fn shared(a: &[&str], b: &[&str]) -> usize {
    a.iter().zip(b).take_while(|(a, b)| a == b).count()
}

/// Every Lua file by the last part of the names it can go by: `a/b.lua` by
/// `b`, `a/b/init.lua` by `b` and `init`.
fn index(all: &BTreeSet<String>) -> HashMap<&str, Vec<&str>> {
    let mut by_name: HashMap<&str, Vec<&str>> = HashMap::new();
    for path in all {
        let Some(module) = path.strip_suffix(".lua") else {
            continue;
        };
        for name in [Some(module), module.strip_suffix("/init")] {
            if let Some(name) = name.and_then(|n| n.rsplit('/').next()) {
                by_name.entry(name).or_default().push(path);
            }
        }
    }
    by_name
}

/// How likely modules are named from `root` in a file inside `from`, higher
/// first; `None` when they aren't.
fn root_rank(root: &[&str], from: &[&str], dotted: bool) -> Option<(u8, usize, bool)> {
    // Neovim runs these folders' files by itself. `after/plugin/cmp.lua`
    // sets up the plugin `cmp`, and isn't what `require "cmp"` loads.
    const RUN_BY_NEOVIM: &[&str] = &["after", "plugin", "ftplugin", "lsp", "colors"];
    if root.iter().any(|f| RUN_BY_NEOVIM.contains(f)) {
        return None;
    }
    // `share/lua/5.1` is where LuaRocks installs.
    let base = match root {
        [rest @ .., version] if version.starts_with("5.") => rest,
        _ => root,
    };
    // Under `lua/`, names start there: `require "telescope"` isn't
    // `lua/plugins/telescope.lua`.
    let in_lua = base.last() == Some(&"lua");
    if root.contains(&"lua") && !in_lua {
        return None;
    }
    let named = in_lua || matches!(root.last(), Some(&("src" | "lib")));
    let common = shared(root, from);
    let around = common == root.len();
    let tier = if named && common + 1 >= base.len() {
        3
    } else if around {
        2
    } else if named {
        1
    } else if dotted {
        0
    } else {
        // `require "socket"` isn't any `socket.lua` in the repository.
        return None;
    };
    Some((tier, common, around))
}

/// The file that `require` finds for `module`, asked for in `path`. `None`
/// for one from outside, or when two roots are as likely.
fn resolve_module<'a>(
    path: &str,
    module: &str,
    by_name: &HashMap<&str, Vec<&'a str>>,
) -> Option<&'a str> {
    let from = folders(path);
    let mut best = None;
    let mut tied = false;
    for &file in by_name.get(module.rsplit('/').next()?)? {
        let stem = file.strip_suffix(".lua").unwrap_or(file);
        // `a/b.lua` comes before `a/b/init.lua`.
        let found = [(Some(stem), true), (stem.strip_suffix("/init"), false)]
            .into_iter()
            .find_map(|(name, plain)| {
                let root = name?.strip_suffix(module)?;
                (root.is_empty() || root.ends_with('/')).then_some((root, plain))
            });
        let Some((root, plain)) = found.filter(|_| file != path) else {
            continue;
        };
        let Some(rank) = root_rank(&folders(root), &from, module.contains('/')) else {
            continue;
        };
        let rank = (rank, plain);
        if best.is_none_or(|(most, _)| rank > most) {
            best = Some((rank, file));
            tied = false;
        } else if best.is_some_and(|(most, _)| rank == most) {
            tied = true;
        }
    }
    best.filter(|_| !tied).map(|(_, file)| file)
}

/// The file at `target`, written in `path`: from its folder, or from one
/// around it, as the program may run from any of them.
fn resolve_file(path: &str, target: &str, all: &BTreeSet<String>) -> Option<String> {
    if target.starts_with('/') {
        return None;
    }
    let from = folders(path);
    let climbs = target.split('/').any(|p| p == "..");
    for depth in (0..=from.len()).rev() {
        let mut parts = from[..depth].to_vec();
        for part in target.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    // Out of the repository.
                    parts.pop()?;
                }
                part => parts.push(part),
            }
        }
        let file = parts.join("/");
        if file != path && all.contains(&file) {
            return Some(file);
        }
        // `../a.lua` from any other folder would be a guess.
        if climbs {
            return None;
        }
    }
    None
}

/// For each file, the other files it uses.
pub fn uses(files: &BTreeMap<&str, &str>, all: &BTreeSet<String>) -> BTreeSet<(String, String)> {
    let by_name = index(all);
    let mut edges = BTreeSet::new();
    for (&path, &text) in files {
        for load in loads(text) {
            let target = match load {
                Load::Module(name) => resolve_module(path, &name, &by_name).map(str::to_string),
                Load::File(name) => resolve_file(path, &name, all),
            };
            if let Some(target) = target
                && files.contains_key(target.as_str())
            {
                edges.insert((path.to_string(), target));
            }
        }
    }
    edges
}

/// The name a value is given: `M.open` in `M.open = function`.
struct Target {
    /// The first token of the statement or field, `local` included.
    start: usize,
    /// The name's last token.
    name: usize,
    /// As written, without spaces.
    full: String,
}

/// The dotted name ending at token `last`, and where it starts.
fn name_ending(c: &Code, last: usize) -> Option<(usize, String)> {
    let mut full = c.ident(last)?.to_string();
    let mut start = last;
    while start >= 2
        && c.is(start - 1, '.')
        && let Some(owner) = c.ident(start - 2)
    {
        full = format!("{owner}.{full}");
        start -= 2;
    }
    // `list[1].open` and `make().open` have no name to go by.
    let partial = start > 0 && c.is(start - 1, '.');
    (!partial).then_some((start, full))
}

/// What the value at token `value` is assigned to. `table` is the table
/// it's a field of, if it's in one: its name, empty when it's returned.
fn target(c: &Code, value: usize, table: Option<&str>) -> Option<Target> {
    let equals = value.checked_sub(1).filter(|&e| c.is(e, '='))?;
    let mut name = equals.checked_sub(1)?;
    if let Some(table) = table {
        let key = c.ident(name)?;
        let before = name.checked_sub(1)?;
        if !['{', ',', ';'].iter().any(|&p| c.is(before, p)) {
            return None;
        }
        let full = if table.is_empty() {
            key.to_string()
        } else {
            format!("{table}.{key}")
        };
        return Some(Target {
            start: name,
            name,
            full,
        });
    }
    // `local x <const> = …`
    if name >= 3 && c.is(name, '>') && c.is(name - 2, '<') {
        name -= 3;
    }
    let (mut start, full) = name_ending(c, name)?;
    // In `a, b = …` the first value is `a`'s.
    if start > 0 && c.is(start - 1, ',') {
        return None;
    }
    if start > 0 && c.ident(start - 1) == Some("local") {
        start -= 1;
    }
    Some(Target { start, name, full })
}

/// The `end` of the function at `i`, or the last token when it's cut off.
fn function_end(c: &Code, i: usize) -> usize {
    let mut depth = 0;
    for j in i..c.toks.len() {
        match c.ident(j) {
            // `for` and `while` have their `do`.
            Some("function" | "if" | "do" | "repeat") => depth += 1,
            Some("end" | "until") => {
                depth -= 1;
                if depth == 0 {
                    return j;
                }
            }
            _ => {}
        }
    }
    c.toks.len() - 1
}

/// The functions with a name: declared, assigned to one, or fields of a
/// table that has one or that the file returns.
pub(super) fn definitions(text: &str) -> Vec<Def> {
    let code = lex::strip(text, &SYNTAX, false);
    let c = Code::new(&code);
    let mut defs = Vec::new();
    // The tables around, with the name of each; `None` for one without,
    // like a call's argument.
    let mut tables: Vec<Option<String>> = Vec::new();
    let mut i = 0;
    while i < c.toks.len() {
        // `None` when it's in a table without a name.
        let named = |value: usize| match tables.last() {
            Some(None) => None,
            Some(Some(table)) => target(&c, value, Some(table)),
            None => target(&c, value, None),
        };
        if c.is(i, '{') {
            let returned = tables.is_empty() && i > 0 && c.ident(i - 1) == Some("return");
            let name = if returned {
                Some(String::new())
            } else {
                named(i).map(|t| t.full)
            };
            tables.push(name);
        } else if c.is(i, '}') {
            tables.pop();
        } else if c.ident(i) == Some("function") {
            let (found, open) = if c.is(i + 1, '(') {
                (named(i), i + 1)
            } else {
                match declared(&c, i) {
                    Some((t, open)) => (Some(t), open),
                    None => (None, i),
                }
            };
            // Past the body, so what's nested in it is left out.
            let end = function_end(&c, i);
            if let Some(t) = found
                && let Some(close) = c.matching(open)
            {
                let start = c.toks[t.start].start;
                defs.push(Def {
                    name: c.ident(t.name).unwrap_or_default().to_string(),
                    signature: format!("{}({})", t.full, c.between(open, close)),
                    qualified: t.full,
                    text: text[start..c.toks[end].end].to_string(),
                    name_at: c.toks[t.name].start,
                    start,
                });
            }
            i = end;
        }
        i += 1;
    }
    defs
}

/// The name in `function a.b:c(` at `i`, and its `(`.
fn declared(c: &Code, i: usize) -> Option<(Target, usize)> {
    let mut name = i + 1;
    let mut full = c.ident(name)?.to_string();
    while let Some(mark) = ['.', ':'].into_iter().find(|&m| c.is(name + 1, m)) {
        name += 2;
        full = format!("{full}{mark}{}", c.ident(name)?);
    }
    let local = i > 0 && c.ident(i - 1) == Some("local");
    let start = i - usize::from(local);
    c.is(name + 1, '(')
        .then_some((Target { start, name, full }, name + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edges(files: &[(&str, &str)]) -> Vec<String> {
        let all = files.iter().map(|(p, _)| p.to_string()).collect();
        uses(&files.iter().copied().collect(), &all)
            .into_iter()
            .map(|(a, b)| format!("{a} > {b}"))
            .collect()
    }

    fn signatures(text: &str) -> Vec<String> {
        definitions(text).into_iter().map(|d| d.signature).collect()
    }

    #[test]
    fn finds_what_a_file_loads() {
        let found = loads(
            r#"
local a = require "a.one"
local b = require("a.two").setup({})
local c = require'a/three'
local ok, d = pcall(require, "a.four")
local e = require [[a.five]]
local f = lazy.require( 'a.six' )
dofile("a/seven.lua")
import "CoreLibs/eight"
require("./nine")
-- require "no.comment"
--[==[ require "no.long" ]] require "no.long" ]==]
---[[ only this line is a comment
local s = "require 'no.string'"
local t = [=[ ]] require "no.long.string" ]=]
require("no." .. name)
require(name)
x:require("no.method")
x.import("no.member")
local u = 'don\'t' require "ten"
"#,
        );
        let module = |s: &str| Load::Module(s.to_string());
        let file = |s: &str| Load::File(s.to_string());
        assert_eq!(
            found,
            [
                module("a/one"),
                module("a/two"),
                module("a/three"),
                module("a/four"),
                module("a/five"),
                module("a/six"),
                file("a/seven.lua"),
                file("CoreLibs/eight.lua"),
                file("./nine.lua"),
                module("ten"),
            ]
        );
    }

    #[test]
    fn follows_modules_in_a_neovim_plugin() {
        let found = edges(&[
            (
                "lua/finder/init.lua",
                "require('finder.config') require('finder.ui') require('plenary.path') require('cmp')",
            ),
            ("lua/finder/config.lua", ""),
            ("lua/finder/ui.lua", ""),
            ("lua/finder/ui/init.lua", ""),
            // Sets the plugins up; it isn't them.
            ("lua/finder/plugins/cmp.lua", "require('cmp')"),
            ("lua/finder/plugins/telescope.lua", ""),
            ("after/plugin/cmp.lua", "require('cmp')"),
            (
                "after/plugin/lsp.lua",
                "require('cmp') require('telescope')",
            ),
            ("plugin/finder.lua", "require('finder').setup()"),
            ("tests/finder.lua", ""),
            (
                "tests/finder_spec.lua",
                "require('finder') require('tests.helper')",
            ),
            ("tests/helper.lua", ""),
        ]);
        assert_eq!(
            found,
            [
                "lua/finder/init.lua > lua/finder/config.lua",
                "lua/finder/init.lua > lua/finder/ui.lua",
                "plugin/finder.lua > lua/finder/init.lua",
                "tests/finder_spec.lua > lua/finder/init.lua",
                "tests/finder_spec.lua > tests/helper.lua",
            ]
        );
    }

    #[test]
    fn follows_modules_from_other_roots() {
        let found = edges(&[
            (
                "game/main.lua",
                "require 'player' require 'util.math' require 'socket'",
            ),
            (
                "game/player.lua",
                "dofile('data/level.lua') dofile('../setup.lua')",
            ),
            ("game/util/math.lua", "require 'player'"),
            ("game/net/socket.lua", ""),
            (
                "game/data/level.lua",
                "dofile('/setup.lua') dofile('../../../setup.lua')",
            ),
            ("setup.lua", ""),
            ("tool/player.lua", ""),
            ("tool/src/app/run.lua", "require 'player' require 'app.log'"),
            ("tool/src/app/player.lua", ""),
            ("tool/src/player.lua", ""),
            ("tool/src/app/log.lua", ""),
            // Two copies, neither nearer.
            ("one/src/dup.lua", ""),
            ("two/src/dup.lua", ""),
            ("three/src/x.lua", "require 'dup'"),
        ]);
        assert_eq!(
            found,
            [
                "game/main.lua > game/player.lua",
                "game/main.lua > game/util/math.lua",
                "game/player.lua > game/data/level.lua",
                "game/player.lua > setup.lua",
                "game/util/math.lua > game/player.lua",
                "tool/src/app/run.lua > tool/src/app/log.lua",
                "tool/src/app/run.lua > tool/src/player.lua",
            ]
        );
    }

    #[test]
    fn leaves_out_files_outside_the_layers() {
        let files = BTreeMap::from([("src/a.lua", "require 'b'"), ("b.lua", "")]);
        let all = ["src/a.lua", "src/b.lua", "b.lua"].map(String::from).into();
        assert!(uses(&files, &all).is_empty(), "it's src/b.lua");
    }

    #[test]
    fn reads_functions_with_their_tables() {
        let text = r#"
local M = { size = 1, open = function(path) return path end }
local function helper(a, -- the first
  b)
  for i = 1, 10 do while true do if a then break elseif b then end end end
  repeat local x = function() end until x
  local function inner() end
  M.inner = function() end
end
function M.setup(opts, ...)
  print("end", [[ end ]]) -- end
end
function M.view:draw() end
M.close = function() end
local quick <const> = function(é) end
if vim then function global() end end
M.list[1].no = function() end
M["no"] = function() end
local a, no = function() end, function() end
call(function() M.no = function() end end)
call({ no = function() end })
M.handlers = { save = function(e) end; deep = { undo = function() end }, { no = function() end } }
return { setup = M.setup, run = function() end }
"#;
        assert_eq!(
            signatures(text),
            [
                "M.open(path)",
                "helper(a, b)",
                "M.setup(opts, ...)",
                "M.view:draw()",
                "M.close()",
                "quick(é)",
                "global()",
                "M.handlers.save(e)",
                "M.handlers.deep.undo()",
                "run()",
            ]
        );
        let defs = definitions(text);
        assert!(defs[1].text.starts_with("local function helper(a, -- the"));
        assert!(defs[1].text.ends_with("M.inner = function() end\nend"));
        assert_eq!(defs[3].name, "draw");
        for d in &defs {
            assert!(text[d.name_at..].starts_with(&d.name));
            assert!(text[d.start..].starts_with(&d.text));
        }
    }

    #[test]
    fn odd_input_is_fine() {
        let whole = "local é = require(\"ü.a\")\nfunction M.a:b(x, ...) if x then [==[ñ]==] end end --[[ ü ]]\nlocal t <const> = { a = function() end }\npcall(require, 'x\\é')";
        for (at, _) in whole.char_indices() {
            for text in [&whole[..at], &whole[at..]] {
                loads(text);
                definitions(text);
                assert_eq!(lex::strip(text, &SYNTAX, false).len(), text.len());
            }
        }
        for text in [
            "= function",
            "= {",
            "}",
            "end",
            ". = function() end",
            "> = function()",
            "function a.",
            "function a:(",
            "require(",
            "require,",
            "require ''",
            "dofile '..'",
            "[[",
        ] {
            edges(&[("a.lua", text), ("b/init.lua", text)]);
            definitions(text);
        }
    }
}
