//! Swift: which files a file uses, by type name. Files of a target see each
//! other without importing anything, so a file uses another when it names a
//! type declared there, or extends one. Free functions and the members an
//! extension adds aren't followed: their names are too common to tell apart
//! without a compiler.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::lex::{self, Syntax, Token};

pub(super) const SYNTAX: Syntax = Syntax {
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    nested: true,
    strings: &[],
    char_literals: false,
    raw_strings: false,
    multiline_strings: false,
    swift_strings: true,
};

pub const EXTENSIONS: &[&str] = &["swift"];

/// Whether `keyword`, with `next` after it, starts a type or an extension:
/// `class Mail`, but not `class func make()` or `let actor = 1`.
pub(super) fn starts_type(keyword: &str, next: Option<&str>) -> bool {
    match keyword {
        "class" => next.is_some_and(|n| {
            !matches!(
                n,
                "func" | "var" | "let" | "subscript" | "override" | "final" | "private" | "public"
            )
        }),
        "actor" => next.is_some_and(|n| n != "in"),
        "struct" | "enum" | "protocol" | "extension" => next.is_some(),
        _ => false,
    }
}

/// What one file declares and names.
#[derive(Debug, Default, PartialEq, Eq)]
struct Facts {
    /// The types other files can name, like `Vault.Item`.
    declares: BTreeSet<String>,
    /// The ones only this file can: private types, types inside functions
    /// and generic parameters.
    local: BTreeSet<String>,
    /// The types its code is in, whose nested types it names directly.
    scopes: BTreeSet<String>,
    /// Dotted names it uses, like `Vault.Item`.
    names: BTreeSet<Vec<String>>,
}

/// What a `{` opened.
#[derive(Debug, Clone)]
enum Block {
    /// A type or extension: its full name, and whether it's private.
    Type(String, bool),
    /// A function's body, a closure, an `if`.
    Code,
}

fn facts(text: &str) -> Facts {
    let code = lex::strip(text, &SYNTAX, false);
    let tokens = lex::tokens(&code, b"");
    let ident = |i: usize| match tokens.get(i) {
        Some(Token::Ident(name)) => Some(*name),
        _ => None,
    };
    let is = |i: usize, c: char| tokens.get(i) == Some(&Token::Punct(c));
    let mut facts = Facts::default();
    let mut blocks: Vec<Block> = Vec::new();
    // The type whose `{` is coming up.
    let mut pending: Option<Block> = None;
    // Whether the declaration coming up is private to the file.
    let mut private = false;
    let mut i = 0;
    while i < tokens.len() {
        if is(i, '{') {
            blocks.push(pending.take().unwrap_or(Block::Code));
            private = false;
        } else if is(i, '}') {
            blocks.pop();
            private = false;
        }
        let Some(word) = ident(i) else {
            i += 1;
            continue;
        };
        // `.member`, of whatever comes before it.
        if i > 0 && is(i - 1, '.') {
            i += 1;
            continue;
        }
        let next = ident(i + 1);
        match word {
            "private" | "fileprivate" => private = true,
            "func" | "init" | "subscript" | "var" | "let" => {
                private = false;
                if word != "var" && word != "let" {
                    let at = if word == "init" { i + 1 } else { i + 2 };
                    facts.local.extend(generics(&tokens, at));
                }
            }
            "associatedtype" => facts.local.extend(next.map(str::to_string)),
            "extension" if starts_type(word, next) => {
                // What it extends is a use, read as any other name.
                let name = dotted(&tokens[i + 1..]).join(".");
                facts.scopes.insert(name.clone());
                pending = Some(Block::Type(name, false));
                private = false;
            }
            _ if word == "typealias" && next.is_some() || starts_type(word, next) => {
                let name = next.unwrap_or_default();
                let (full, hidden) = match blocks.last() {
                    None => (name.to_string(), private),
                    Some(Block::Type(outer, hidden)) => {
                        (format!("{outer}.{name}"), private || *hidden)
                    }
                    Some(Block::Code) => (name.to_string(), true),
                };
                if hidden {
                    facts.local.insert(full.clone());
                } else {
                    facts.declares.insert(full.clone());
                }
                facts.local.extend(generics(&tokens, i + 2));
                if word != "typealias" {
                    facts.scopes.insert(full.clone());
                    pending = Some(Block::Type(full, hidden));
                }
                private = false;
                i += 2;
                continue;
            }
            _ => {
                let name = dotted(&tokens[i..]);
                i += name.len() * 2 - 1;
                facts
                    .names
                    .insert(name.into_iter().map(str::to_string).collect());
                continue;
            }
        }
        i += 1;
    }
    facts
}

/// The names in the `<…>` at `at`, if there's one: `Key` and `Value` in
/// `<Key: Hashable, Value>`.
fn generics(tokens: &[Token], at: usize) -> Vec<String> {
    let mut names = Vec::new();
    if tokens.get(at) != Some(&Token::Punct('<')) {
        return names;
    }
    let mut depth = 0;
    for (i, token) in tokens.iter().enumerate().skip(at) {
        match token {
            Token::Punct('<') => depth += 1,
            Token::Punct('>') => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            Token::Punct('{' | '}') => break,
            Token::Ident(name)
                if depth == 1
                    && matches!(
                        tokens[i - 1],
                        Token::Punct('<' | ',') | Token::Ident("each")
                    )
                    && *name != "each" =>
            {
                names.push(name.to_string())
            }
            _ => {}
        }
    }
    names
}

/// The identifiers of `A.B.c` at the start of `tokens`.
fn dotted<'a>(tokens: &[Token<'a>]) -> Vec<&'a str> {
    let mut names = Vec::new();
    let mut i = 0;
    while let Some(Token::Ident(name)) = tokens.get(i) {
        names.push(*name);
        if tokens.get(i + 1) != Some(&Token::Punct('.')) {
            break;
        }
        i += 2;
    }
    names
}

/// For each file, the other files it uses.
pub fn uses(files: &BTreeMap<&str, &str>) -> BTreeSet<(String, String)> {
    let facts: Vec<(&str, Facts)> = files.iter().map(|(&p, &t)| (p, facts(t))).collect();
    let mut declared: HashMap<&str, Vec<&str>> = HashMap::new();
    for (path, f) in &facts {
        for name in &f.declares {
            declared.entry(name).or_default().push(path);
        }
    }
    let mut edges = BTreeSet::new();
    for (path, f) in &facts {
        for name in &f.names {
            for target in resolve(path, f, name, &declared) {
                edges.insert((path.to_string(), target.to_string()));
            }
        }
    }
    edges
}

/// The other files declaring what `name` is in `path`; none when it's the
/// file's own. Looked up in the types the file is in, then on its own.
fn resolve<'a>(
    path: &str,
    f: &Facts,
    name: &[String],
    declared: &HashMap<&str, Vec<&'a str>>,
) -> Vec<&'a str> {
    // `Item` in `Vault.Entry` can be `Vault.Entry.Item` or `Vault.Item`.
    let mut prefixes: BTreeSet<&str> = BTreeSet::new();
    for scope in &f.scopes {
        prefixes.insert(scope);
        prefixes.extend(scope.match_indices('.').map(|(at, _)| &scope[..at]));
    }
    let scoped = prefixes.iter().rev().map(|p| format!("{p}."));
    for prefix in scoped.chain([String::new()]) {
        for n in (1..=name.len()).rev() {
            let full = format!("{prefix}{}", name[..n].join("."));
            if f.local.contains(&full) || f.declares.contains(&full) {
                return Vec::new();
            }
            if let Some(files) = declared.get(full.as_str()) {
                return nearest(path, files);
            }
        }
    }
    Vec::new()
}

/// Of several files declaring the same name, the ones sharing the most
/// folders with `path`: two apps in a repository can each have a `Config`.
fn nearest<'a>(path: &str, files: &[&'a str]) -> Vec<&'a str> {
    let shared = |other: &str| {
        let folders = |p: &str| p.matches('/').count();
        path.split('/')
            .zip(other.split('/'))
            .take_while(|(a, b)| a == b)
            .count()
            .min(folders(path))
            .min(folders(other))
    };
    let most = files.iter().map(|f| shared(f)).max().unwrap_or(0);
    files
        .iter()
        .copied()
        .filter(|f| shared(f) == most)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_a_file_declares() {
        let f = facts(
            r#"
import SwiftUI
nonisolated final class Vault<Entry: Hashable>: Sendable {
    enum Kind { case a }
    private struct Secret { struct Inner {} }
    class func make() -> Vault { struct Hidden {} }
    private(set) var item: Item?
    struct Shown {}
}
fileprivate actor Worker {}
private extension Data { struct Chunk {} }
typealias Handler = (Request) -> Void
"#,
        );
        let declares: Vec<_> = f.declares.iter().map(String::as_str).collect();
        assert_eq!(
            declares,
            [
                "Data.Chunk",
                "Handler",
                "Vault",
                "Vault.Kind",
                "Vault.Shown"
            ]
        );
        let local: Vec<_> = f.local.iter().map(String::as_str).collect();
        assert_eq!(
            local,
            [
                "Entry",
                "Hidden",
                "Vault.Secret",
                "Vault.Secret.Inner",
                "Worker"
            ]
        );
        assert!(f.names.contains(&vec!["Request".to_string()]));
    }

    #[test]
    fn finds_what_each_file_uses() {
        let files = BTreeMap::from([
            (
                "App/Delegate.swift",
                "final class Delegate {\n    private var server: Server?\n    // Row\n    let s = \"Row \\(Format.short(\"Field\"))\"\n}\n",
            ),
            (
                "App/Server.swift",
                "final class Server { let model: Model }\n",
            ),
            (
                "App/Model.swift",
                "final class Model { struct Row {}\n func go() { x.Server; .Server } }\n",
            ),
            (
                "App/Format.swift",
                "enum Format {}\nprivate struct Field {}\n",
            ),
            // Its own `Row`, not the model's; and a generic `Server`.
            (
                "App/List.swift",
                "struct Row {}\nstruct List<Server> { let r: Row; let s: Server }\n",
            ),
            // Inside an extension, the type's nested types go by their name.
            (
                "App/Model+Rows.swift",
                "extension Model { var row: Row { Row() } }\n",
            ),
            ("App/Field.swift", "struct Field {}\n"),
            ("App/Form.swift", "struct Form { let field: Field }\n"),
        ]);
        let edges = uses(&files);
        let pairs: Vec<(&str, &str)> = edges
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("App/Delegate.swift", "App/Format.swift"),
                ("App/Delegate.swift", "App/Server.swift"),
                ("App/Form.swift", "App/Field.swift"),
                ("App/Model+Rows.swift", "App/Model.swift"),
                ("App/Server.swift", "App/Model.swift"),
            ]
        );
    }

    #[test]
    fn the_nearest_of_two_types_wins() {
        let files = BTreeMap::from([
            ("One/Config.swift", "struct Config {}"),
            ("One/Main.swift", "let c = Config()"),
            ("Two/Config.swift", "struct Config {}"),
            ("Two/Main.swift", "let c = Config()"),
        ]);
        let edges = uses(&files);
        assert_eq!(edges.len(), 2);
        assert!(edges.iter().all(|(a, b)| a[..3] == b[..3]));
    }

    #[test]
    fn odd_input_is_fine() {
        for text in [
            "",
            "}",
            "struct",
            "extension {",
            "\"\\(",
            "class A<",
            "#\"",
            "func",
        ] {
            facts(text);
        }
    }
}
