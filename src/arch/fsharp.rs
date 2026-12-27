//! F#: which files a file uses, by name. Each file declares namespaces,
//! modules and types; another uses it when it names one of them, through
//! the namespaces it's in and the ones it opens. Project references and
//! compile order aren't read: names are enough to tell the layers apart.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::lex::{self, Syntax, Token};

pub(super) const SYNTAX: Syntax = Syntax {
    line_comments: &["//"],
    block_comments: &[("(*", "*)")],
    nested: true,
    strings: &["\"\"\"", "\""],
    char_literals: true,
    raw_strings: false,
    multiline_strings: true,
    swift_strings: false,
};

pub const EXTENSIONS: &[&str] = &["fs", "fsi", "fsx"];

/// What one file declares and names.
#[derive(Debug, Default, PartialEq, Eq)]
struct Facts {
    /// Full names of the modules and types it declares.
    declares: Vec<String>,
    /// The scopes its code is in, innermost last: namespaces and modules.
    scopes: Vec<String>,
    opens: Vec<String>,
    /// Dotted names it uses, like `Mail.sanitizeSubject`.
    names: BTreeSet<Vec<String>>,
}

fn facts(text: &str) -> Facts {
    let code = lex::strip(text, &SYNTAX, false);
    let mut facts = Facts::default();
    let mut namespace = String::new();
    // Nested modules, by indentation.
    let mut modules: Vec<(usize, String)> = Vec::new();
    let qualified = |namespace: &str, modules: &[(usize, String)], name: &str| {
        let mut parts: Vec<&str> = Vec::new();
        if !namespace.is_empty() {
            parts.push(namespace);
        }
        parts.extend(modules.iter().map(|(_, m)| m.as_str()));
        parts.push(name);
        parts.join(".")
    };
    for line in code.lines() {
        let indent = line.len() - line.trim_start().len();
        let tokens = lex::tokens(line, b"");
        let tokens = skip_attributes(&tokens);
        let Some(Token::Ident(first)) = tokens.first() else {
            continue;
        };
        while modules.last().is_some_and(|(i, _)| *i >= indent) {
            modules.pop();
        }
        let after = skip_modifiers(&tokens[1..]);
        match *first {
            "namespace" => {
                namespace = dotted(after).join(".");
                modules.clear();
                facts.scopes.push(namespace.clone());
            }
            "module" => {
                let name = dotted(after).join(".");
                if name.is_empty() {
                    continue;
                }
                let nested = tokens.contains(&Token::Punct('='));
                if nested {
                    let full = qualified(&namespace, &modules, &name);
                    facts.declares.push(full.clone());
                    facts.scopes.push(full);
                    modules.push((indent, name));
                } else {
                    // `module A.B` at the top makes the whole file that module.
                    namespace = name.clone();
                    modules.clear();
                    facts.declares.push(name.clone());
                    facts.scopes.push(name);
                }
            }
            "type" | "and" | "exception" => {
                if let Some(Token::Ident(name)) = after.first() {
                    facts.declares.push(qualified(&namespace, &modules, name));
                }
            }
            "open" => {
                let after = match after.first() {
                    Some(Token::Ident("type")) => &after[1..],
                    _ => after,
                };
                let name = dotted(after).join(".");
                if !name.is_empty() {
                    facts.opens.push(name);
                }
            }
            _ => {}
        }
    }
    let tokens = lex::tokens(&code, b"");
    let mut i = 0;
    while i < tokens.len() {
        let Token::Ident(_) = tokens[i] else {
            i += 1;
            continue;
        };
        let name = dotted(&tokens[i..]);
        i += name.len() * 2 - 1;
        // A lone name before `:` or `=` is a label: a record field, a
        // named argument, a binding. `Mail: MailDelivery` isn't the `Mail`
        // module.
        let next = (tokens.get(i), tokens.get(i + 1));
        let label = matches!(
            next,
            (Some(Token::Punct(':')), after) if after != Some(&Token::Punct(':'))
        ) || matches!(
            next,
            (Some(Token::Punct('=')), after)
                if !matches!(after, Some(Token::Punct('=' | '>')))
        );
        if name.len() == 1 && label {
            continue;
        }
        facts
            .names
            .insert(name.into_iter().map(str::to_string).collect());
    }
    facts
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

/// Past `[<Attribute>]`s at the start of a line.
fn skip_attributes<'a, 'b>(mut tokens: &'b [Token<'a>]) -> &'b [Token<'a>] {
    while tokens.starts_with(&[Token::Punct('['), Token::Punct('<')]) {
        let close = tokens
            .windows(2)
            .position(|w| w == [Token::Punct('>'), Token::Punct(']')]);
        match close {
            Some(at) => tokens = &tokens[at + 2..],
            None => return &[],
        }
    }
    tokens
}

fn skip_modifiers<'a, 'b>(mut tokens: &'b [Token<'a>]) -> &'b [Token<'a>] {
    while let Some(Token::Ident("rec" | "private" | "internal" | "public" | "global")) =
        tokens.first()
    {
        tokens = &tokens[1..];
    }
    tokens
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
        let prefixes = prefixes(f);
        for name in &f.names {
            if let Some(targets) = resolve(name, &prefixes, &declared) {
                for target in targets {
                    if target != path {
                        edges.insert((path.to_string(), target.to_string()));
                    }
                }
            }
        }
    }
    edges
}

/// Where a name is looked up, first match winning: the file's own scopes
/// innermost first, what it opens latest first, the namespaces around it,
/// and last the name as written.
fn prefixes(f: &Facts) -> Vec<String> {
    let mut prefixes: Vec<String> = f.scopes.iter().rev().cloned().collect();
    for open in f.opens.iter().rev() {
        prefixes.push(open.clone());
        // An open can be relative to a namespace the file is in.
        for scope in &f.scopes {
            prefixes.push(format!("{scope}.{open}"));
        }
    }
    for scope in &f.scopes {
        let parts: Vec<&str> = scope.split('.').collect();
        for n in (1..parts.len()).rev() {
            prefixes.push(parts[..n].join("."));
        }
    }
    prefixes.push(String::new());
    let mut seen = BTreeSet::new();
    prefixes.retain(|p| seen.insert(p.clone()));
    prefixes
}

fn resolve<'a>(
    name: &[String],
    prefixes: &[String],
    declared: &'a HashMap<&str, Vec<&str>>,
) -> Option<&'a Vec<&'a str>> {
    for prefix in prefixes {
        for n in (1..=name.len()).rev() {
            let mut full = prefix.clone();
            for part in &name[..n] {
                if !full.is_empty() {
                    full.push('.');
                }
                full.push_str(part);
            }
            if let Some(files) = declared.get(full.as_str()) {
                return Some(files);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_declarations_scopes_and_opens() {
        let f = facts(
            "namespace Knitit.Domain\n\nopen Knitit.Domain.Types\n\n[<RequireQualifiedAccess>]\nmodule Mail =\n    type Message = { To: string }\n    let x = Conceal.reveal y // Not.This\n\ntype Other<'T> = 'T\nand Third = int\n",
        );
        assert_eq!(
            f.declares,
            [
                "Knitit.Domain.Mail",
                "Knitit.Domain.Mail.Message",
                "Knitit.Domain.Other",
                "Knitit.Domain.Third"
            ]
        );
        assert_eq!(f.opens, ["Knitit.Domain.Types"]);
        assert!(
            f.names
                .contains(&vec!["Conceal".to_string(), "reveal".to_string()])
        );
        assert!(!f.names.iter().any(|n| n[0] == "Not"));
    }

    #[test]
    fn finds_what_each_file_uses() {
        let files = BTreeMap::from([
            (
                "Types/Conceal.fs",
                "namespace App.Types\n\ntype Conceal<'T>(value: 'T) =\n    member _.Value = value\n",
            ),
            (
                "Types/Unused.fs",
                "namespace App.Types\n\ntype Unused = { Mail: string }\nlet x = { Mail = \"\" }\n",
            ),
            (
                "Domain/Mail.fs",
                "namespace App.Domain\n\nopen App.Types\n\nmodule Mail =\n    let send (to: Conceal<string>) = ()\n",
            ),
            (
                "Services/Mailer.fs",
                "module App.Services.Mailer\n\nopen App\n\nlet run () = Domain.Mail.send x\n",
            ),
            (
                "Api/Program.fs",
                "namespace App.Api\n\nmodule Program =\n    let main _ = App.Services.Mailer.run ()\n",
            ),
        ]);
        let edges = uses(&files);
        let pairs: Vec<(&str, &str)> = edges
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("Api/Program.fs", "Services/Mailer.fs"),
                ("Domain/Mail.fs", "Types/Conceal.fs"),
                ("Services/Mailer.fs", "Domain/Mail.fs"),
            ]
        );
    }
}
