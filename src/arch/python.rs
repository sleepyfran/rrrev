//! Python: which files a file imports. A file's module name comes from the
//! packages (folders with `__init__.py`) it's in; `import a.b` and
//! `from a.b import c`, relative ones too, point at the file that is it.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::lex::{self, Syntax, Token};

pub(super) const SYNTAX: Syntax = Syntax {
    line_comments: &["#"],
    block_comments: &[],
    nested: false,
    strings: &["\"\"\"", "'''", "\"", "'"],
    char_literals: false,
    raw_strings: false,
    multiline_strings: false,
    swift_strings: false,
};

pub const EXTENSIONS: &[&str] = &["py", "pyi"];

/// `pkg/sub/mod.py` as `["pkg", "sub", "mod"]`, from the topmost folder
/// that's a package; an `__init__.py` is its package.
fn module_name(path: &str, all: &BTreeSet<String>) -> Vec<String> {
    let parts: Vec<&str> = path.split('/').collect();
    let file = parts[parts.len() - 1];
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let mut start = parts.len() - 1;
    while start > 0 {
        let dir = parts[..start].join("/");
        if !all.contains(&format!("{dir}/__init__.py")) {
            break;
        }
        start -= 1;
    }
    let mut name: Vec<String> = parts[start..parts.len() - 1]
        .iter()
        .map(|s| s.to_string())
        .collect();
    if stem != "__init__" {
        name.push(stem.to_string());
    }
    name
}

/// An import: how many dots lead it (0 for absolute), the dotted module,
/// and the names taken from it with `from … import`.
#[derive(Debug, PartialEq, Eq)]
struct Import {
    dots: usize,
    module: Vec<String>,
    names: Vec<String>,
}

fn imports(text: &str) -> Vec<Import> {
    let code = lex::strip(text, &SYNTAX, false);
    let mut out = Vec::new();
    for line in code.lines() {
        let tokens = lex::tokens(line, b"");
        match tokens.first() {
            Some(Token::Ident("import")) => {
                for part in tokens[1..].split(|t| *t == Token::Punct(',')) {
                    let (module, _) = dotted(part);
                    if !module.is_empty() {
                        out.push(Import {
                            dots: 0,
                            module,
                            names: Vec::new(),
                        });
                    }
                }
            }
            Some(Token::Ident("from")) => {
                let dots = tokens[1..]
                    .iter()
                    .take_while(|t| **t == Token::Punct('.'))
                    .count();
                // `from . import x` names no module after the dots.
                let (module, used) = match tokens.get(1 + dots) {
                    Some(Token::Ident("import")) => (Vec::new(), 0),
                    _ => dotted(&tokens[1 + dots..]),
                };
                let rest = &tokens[1 + dots + used..];
                if rest.first() != Some(&Token::Ident("import")) {
                    continue;
                }
                let names = rest[1..]
                    .split(|t| *t == Token::Punct(','))
                    .filter_map(|part| {
                        match part.iter().find(|t| !matches!(t, Token::Punct('('))) {
                            Some(Token::Ident(name)) => Some(name.to_string()),
                            _ => None,
                        }
                    })
                    .collect();
                out.push(Import {
                    dots,
                    module,
                    names,
                });
            }
            _ => {}
        }
    }
    out
}

/// `a.b.c` at the start of `tokens`, and how many tokens it took.
fn dotted(tokens: &[Token]) -> (Vec<String>, usize) {
    let mut names = Vec::new();
    let mut i = 0;
    while let Some(Token::Ident(name)) = tokens.get(i) {
        names.push(name.to_string());
        if tokens.get(i + 1) != Some(&Token::Punct('.')) {
            return (names, i + 1);
        }
        i += 2;
    }
    (names, i)
}

/// For each file, the other files it uses.
pub fn uses(files: &BTreeMap<&str, &str>, all: &BTreeSet<String>) -> BTreeSet<(String, String)> {
    let names: HashMap<Vec<String>, &str> =
        files.keys().map(|&p| (module_name(p, all), p)).collect();
    let mut edges = BTreeSet::new();
    for (&path, &text) in files {
        let own = module_name(path, all);
        let package: Vec<String> = if path.ends_with("__init__.py") {
            own.clone()
        } else {
            own[..own.len().saturating_sub(1)].to_vec()
        };
        for import in imports(text) {
            let base = if import.dots == 0 {
                import.module.clone()
            } else {
                let mut base = package.clone();
                base.truncate(base.len().saturating_sub(import.dots - 1));
                base.extend(import.module.iter().cloned());
                base
            };
            let mut targets = Vec::new();
            for name in &import.names {
                let mut sub = base.clone();
                sub.push(name.clone());
                if let Some(&t) = names.get(&sub) {
                    targets.push(t);
                }
            }
            if targets.is_empty() {
                targets.extend(
                    (1..=base.len())
                        .rev()
                        .find_map(|n| names.get(&base[..n]).copied()),
                );
            }
            for target in targets {
                if target != path {
                    edges.insert((path.to_string(), target.to_string()));
                }
            }
        }
    }
    edges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_absolute_and_relative_imports() {
        let all: BTreeSet<String> = [
            "server/app/__init__.py",
            "server/app/api.py",
            "server/app/graph.py",
            "server/app/model/__init__.py",
            "server/app/model/unit.py",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let files = BTreeMap::from([
            (
                "server/app/api.py",
                "import os\nfrom app.graph import build  # from x import y\nfrom .model import unit\n",
            ),
            (
                "server/app/graph.py",
                "from . import model\nimport app.model.unit as u\n",
            ),
            ("server/app/model/__init__.py", ""),
            (
                "server/app/model/unit.py",
                "from ..graph import (\n  build,\n)\n",
            ),
        ]);
        assert_eq!(
            module_name("server/app/model/unit.py", &all),
            ["app", "model", "unit"]
        );
        let edges = uses(&files, &all);
        let pairs: Vec<(&str, &str)> = edges
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("server/app/api.py", "server/app/graph.py"),
                ("server/app/api.py", "server/app/model/unit.py"),
                ("server/app/graph.py", "server/app/model/__init__.py"),
                ("server/app/graph.py", "server/app/model/unit.py"),
                ("server/app/model/unit.py", "server/app/graph.py"),
            ]
        );
    }
}
