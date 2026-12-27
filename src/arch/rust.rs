//! Rust: which files a file uses, through module paths. A file is a module
//! of its crate (`src/app/mod.rs` is `crate::app`); another uses it when a
//! `use` or a path like `diff::git::GitSource` lands in it. `mod x;` alone
//! doesn't count: it's how the tree is built, not a use.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::lex::{self, Syntax, Token};

pub(super) const SYNTAX: Syntax = Syntax {
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    nested: true,
    strings: &["\""],
    char_literals: true,
    raw_strings: true,
    multiline_strings: true,
    swift_strings: false,
};

pub const EXTENSIONS: &[&str] = &["rs"];

/// A file's place: its crate (the folder holding `Cargo.toml`, or the file
/// itself for a binary, test or example of its own) and module path.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Place {
    krate: String,
    module: Vec<String>,
}

fn place(path: &str, all: &BTreeSet<String>) -> Place {
    let mut dir = path;
    let root = loop {
        match dir.rfind('/') {
            Some(at) => {
                dir = &dir[..at];
                if all.contains(&format!("{dir}/Cargo.toml")) {
                    break Some(dir);
                }
            }
            None => break all.contains("Cargo.toml").then_some(""),
        }
    };
    let rel = match root {
        Some("") => path,
        Some(root) => &path[root.len() + 1..],
        None => path,
    };
    let own = || Place {
        krate: path.to_string(),
        module: Vec::new(),
    };
    let Some(in_src) = rel.strip_prefix("src/") else {
        return own();
    };
    if in_src.starts_with("bin/") {
        return own();
    }
    if in_src == "main.rs" || in_src == "lib.rs" {
        return Place {
            krate: root.unwrap_or("").to_string(),
            module: Vec::new(),
        };
    }
    let mut module: Vec<String> = in_src
        .trim_end_matches(".rs")
        .split('/')
        .map(str::to_string)
        .collect();
    if module.last().is_some_and(|m| m == "mod") {
        module.pop();
    }
    Place {
        krate: root.unwrap_or("").to_string(),
        module,
    }
}

/// The paths a file names: every `use`, expanded, and every path with a
/// `::` in it elsewhere.
/// Each with how many inline modules (`mod tests { … }`) it's inside,
/// which `super` climbs out of before it leaves the file.
fn paths(text: &str) -> Vec<(Vec<String>, usize)> {
    let code = lex::strip(text, &SYNTAX, false);
    let tokens = lex::tokens(&code, b"");
    let mut out = Vec::new();
    // Brace depth, and the depths at which inline modules opened.
    let mut depth = 0;
    let mut inline: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        match tokens[i] {
            Token::Ident("use") => {
                let mut found = Vec::new();
                i = use_tree(&tokens, i + 1, &mut Vec::new(), &mut found);
                out.extend(found.into_iter().map(|p| (p, inline.len())));
                continue;
            }
            Token::Ident("mod")
                if matches!(tokens.get(i + 1), Some(Token::Ident(_)))
                    && tokens.get(i + 2) == Some(&Token::Punct('{')) =>
            {
                depth += 1;
                inline.push(depth);
                i += 3;
                continue;
            }
            Token::Ident(_) => {
                let (path, end) = path_at(&tokens, i);
                if path.len() > 1 {
                    out.push((path, inline.len()));
                }
                i = end;
                continue;
            }
            Token::Punct('{') => depth += 1,
            Token::Punct('}') => {
                if inline.last() == Some(&depth) {
                    inline.pop();
                }
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// `a::b::c` at `i`, and where it ends.
fn path_at(tokens: &[Token], mut i: usize) -> (Vec<String>, usize) {
    let mut path = Vec::new();
    while let Some(Token::Ident(name)) = tokens.get(i) {
        path.push(name.to_string());
        if is_colons(tokens, i + 1) && matches!(tokens.get(i + 3), Some(Token::Ident(_))) {
            i += 3;
        } else {
            return (path, i + 1);
        }
    }
    (path, i)
}

fn is_colons(tokens: &[Token], i: usize) -> bool {
    tokens.get(i) == Some(&Token::Punct(':')) && tokens.get(i + 1) == Some(&Token::Punct(':'))
}

/// A `use` tree from `i`, each path in it pushed with `prefix` in front.
/// Returns where it ends.
fn use_tree(
    tokens: &[Token],
    mut i: usize,
    prefix: &mut Vec<String>,
    out: &mut Vec<Vec<String>>,
) -> usize {
    let depth = prefix.len();
    if is_colons(tokens, i) {
        i += 2;
    }
    loop {
        match tokens.get(i) {
            Some(Token::Ident(name)) => {
                prefix.push(name.to_string());
                i += 1;
                if is_colons(tokens, i) {
                    i += 2;
                    continue;
                }
                if tokens.get(i) == Some(&Token::Ident("as")) {
                    i += 2;
                }
                out.push(prefix.clone());
                break;
            }
            Some(Token::Punct('{')) => {
                i += 1;
                loop {
                    match tokens.get(i) {
                        Some(Token::Punct('}')) => {
                            i += 1;
                            break;
                        }
                        Some(Token::Punct(',')) => i += 1,
                        None | Some(Token::Punct(';')) => break,
                        Some(_) => {
                            let before = i;
                            i = use_tree(tokens, i, prefix, out);
                            if i == before {
                                i += 1;
                            }
                        }
                    }
                }
                break;
            }
            Some(Token::Punct('*')) => {
                out.push(prefix.clone());
                i += 1;
                break;
            }
            _ => break,
        }
    }
    prefix.truncate(depth);
    i
}

/// For each file, the other files it uses.
pub fn uses(files: &BTreeMap<&str, &str>, all: &BTreeSet<String>) -> BTreeSet<(String, String)> {
    let places: Vec<(&str, Place)> = files.keys().map(|&p| (p, place(p, all))).collect();
    let by_place: HashMap<&Place, &str> = places.iter().map(|(p, place)| (place, *p)).collect();
    let mut edges = BTreeSet::new();
    for (path, here) in &places {
        for (named, inline) in paths(files[path]) {
            if let Some(target) = resolve(&named, inline, here, &by_place)
                && target != *path
            {
                edges.insert((path.to_string(), target.to_string()));
            }
        }
    }
    edges
}

fn resolve<'a>(
    named: &[String],
    inline: usize,
    here: &Place,
    by_place: &HashMap<&Place, &'a str>,
) -> Option<&'a str> {
    // Each way to read the path, with how much of it has to match a module:
    // a plain path has to land in a child of this module or of the crate,
    // or every `Foo::bar` would point at this module's parents.
    let tries: Vec<(Vec<String>, usize)> = match named.first().map(String::as_str) {
        Some("crate") => vec![(named[1..].to_vec(), 0)],
        Some("self") => vec![([here.module.clone(), named[1..].to_vec()].concat(), 0)],
        Some("super") => {
            let ups = named.iter().take_while(|n| *n == "super").count();
            let mut base = here.module.clone();
            // Out of the inline modules first, which stay in this file.
            base.truncate(base.len().saturating_sub(ups.saturating_sub(inline)));
            vec![([base, named[ups..].to_vec()].concat(), 0)]
        }
        _ => vec![
            (
                [here.module.clone(), named.to_vec()].concat(),
                here.module.len() + 1,
            ),
            (named.to_vec(), 1),
        ],
    };
    for (candidate, shortest) in tries {
        for n in (shortest..=candidate.len()).rev() {
            let place = Place {
                krate: here.krate.clone(),
                module: candidate[..n].to_vec(),
            };
            if let Some(&target) = by_place.get(&place) {
                return Some(target);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(paths: &[&str]) -> BTreeSet<String> {
        paths.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn files_are_modules_of_their_crate() {
        let all = all(&[
            "Cargo.toml",
            "src/main.rs",
            "src/app/mod.rs",
            "src/app/view.rs",
        ]);
        assert_eq!(place("src/main.rs", &all).module, Vec::<String>::new());
        assert_eq!(place("src/app/mod.rs", &all).module, ["app"]);
        assert_eq!(place("src/app/view.rs", &all).module, ["app", "view"]);
        assert_eq!(place("src/app/view.rs", &all).krate, "");
    }

    #[test]
    fn use_trees_expand() {
        let found = paths(
            "use crate::{app::{App, Effect}, diff::*};\nuse super::Row as R;\nfn f() { let x = a::b(); } // c::d\n",
        );
        let found: Vec<String> = found.iter().map(|(p, _)| p.join("::")).collect();
        assert_eq!(
            found,
            [
                "crate::app::App",
                "crate::app::Effect",
                "crate::diff",
                "super::Row",
                "a::b"
            ]
        );
    }

    #[test]
    fn finds_what_each_file_uses() {
        let all = all(&[
            "Cargo.toml",
            "src/main.rs",
            "src/app/mod.rs",
            "src/app/view.rs",
            "src/diff/mod.rs",
            "src/diff/git.rs",
        ]);
        let files = BTreeMap::from([
            (
                "src/main.rs",
                "mod app;\nmod diff;\nuse diff::git::GitSource;\nfn main() { app::App::new(); }\n",
            ),
            (
                "src/app/mod.rs",
                "mod view;\npub use view::Row;\nuse crate::diff::Diff;\n",
            ),
            (
                "src/app/view.rs",
                "use super::App;\nfn f() { Row::File; }\n",
            ),
            ("src/diff/mod.rs", "pub mod git;\n"),
            (
                "src/diff/git.rs",
                "use super::{Diff, FileDiff};\nfn run() { crate::main(); }\n",
            ),
        ]);
        let edges = uses(&files, &all);
        let pairs: Vec<(&str, &str)> = edges
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("src/app/mod.rs", "src/app/view.rs"),
                ("src/app/mod.rs", "src/diff/mod.rs"),
                ("src/app/view.rs", "src/app/mod.rs"),
                ("src/diff/git.rs", "src/diff/mod.rs"),
                ("src/diff/git.rs", "src/main.rs"),
                ("src/main.rs", "src/app/mod.rs"),
                ("src/main.rs", "src/diff/git.rs"),
            ]
        );
    }

    #[test]
    fn super_in_an_inline_module_stays_in_the_file_first() {
        let all = all(&[
            "Cargo.toml",
            "src/main.rs",
            "src/app/mod.rs",
            "src/app/view.rs",
            "src/app/test_support.rs",
        ]);
        let files = BTreeMap::from([
            ("src/main.rs", ""),
            ("src/app/mod.rs", ""),
            ("src/app/test_support.rs", ""),
            (
                "src/app/view.rs",
                "fn f() {}\n#[cfg(test)]\nmod tests {\n    use super::*;\n    use super::super::test_support::*;\n}\nuse super::App;\n",
            ),
        ]);
        let edges = uses(&files, &all);
        let pairs: Vec<(&str, &str)> = edges
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("src/app/view.rs", "src/app/mod.rs"),
                ("src/app/view.rs", "src/app/test_support.rs"),
            ]
        );
    }
}
