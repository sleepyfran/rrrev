//! JavaScript and TypeScript: which files a file imports, by the paths in
//! its `import`, `export … from` and `require` statements. Relative paths
//! and the config's aliases are followed; packages are left out.

use std::collections::{BTreeMap, BTreeSet};

use super::lex::{self, Syntax, Token};

pub(super) const SYNTAX: Syntax = Syntax {
    line_comments: &["//"],
    block_comments: &[("/*", "*/")],
    nested: false,
    strings: &["\"", "'", "`"],
    char_literals: false,
    raw_strings: false,
    multiline_strings: false,
    swift_strings: false,
};

pub const EXTENSIONS: &[&str] = &["js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx"];

/// What an import without an extension may name, in order.
const PROBES: &[&str] = &[
    ".ts", ".tsx", ".d.ts", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts",
];

/// The paths a file imports from, as written.
fn specifiers(text: &str) -> Vec<String> {
    let code = lex::strip(text, &SYNTAX, true);
    let tokens = lex::tokens(&code, b"\"'`");
    let mut out = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        let next = tokens.get(i + 1);
        let literal = match (token, next) {
            (Token::Ident("from" | "import"), Some(Token::Str(s))) => Some(*s),
            (Token::Ident("import" | "require"), Some(Token::Punct('('))) => {
                match tokens.get(i + 2) {
                    Some(Token::Str(s)) => Some(*s),
                    _ => None,
                }
            }
            _ => None,
        };
        if let Some(literal) = literal {
            out.push(lex::unquote(literal).to_string());
        }
    }
    out
}

/// Where `specifier`, imported from `from`, points among `all`.
fn resolve(
    from: &str,
    specifier: &str,
    aliases: &BTreeMap<String, String>,
    all: &BTreeSet<String>,
) -> Option<String> {
    let base = if specifier.starts_with('.') {
        let dir = from.rsplit_once('/').map_or("", |(d, _)| d);
        normalize(&format!("{dir}/{specifier}"))
    } else {
        let (alias, target) = aliases
            .iter()
            .filter(|(alias, _)| specifier.starts_with(alias.as_str()))
            .max_by_key(|(alias, _)| alias.len())?;
        normalize(&format!(
            "{}/{}",
            target.trim_end_matches('/'),
            &specifier[alias.len()..]
        ))
    };
    if all.contains(&base) {
        return Some(base);
    }
    // ESM TypeScript imports `./x.js` for `./x.ts`.
    for (js, ts) in [
        (".js", ".ts"),
        (".jsx", ".tsx"),
        (".mjs", ".mts"),
        (".js", ".tsx"),
    ] {
        if let Some(stem) = base.strip_suffix(js) {
            let candidate = format!("{stem}{ts}");
            if all.contains(&candidate) {
                return Some(candidate);
            }
        }
    }
    PROBES
        .iter()
        .map(|ext| format!("{base}{ext}"))
        .chain(PROBES.iter().map(|ext| format!("{base}/index{ext}")))
        .find(|candidate| all.contains(candidate))
}

/// `a/./b/../c` as `a/c`.
fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

/// For each file, the other files it uses.
pub fn uses(
    files: &BTreeMap<&str, &str>,
    aliases: &BTreeMap<String, String>,
    all: &BTreeSet<String>,
) -> BTreeSet<(String, String)> {
    let mut edges = BTreeSet::new();
    for (&path, &text) in files {
        for specifier in specifiers(text) {
            if let Some(target) = resolve(path, &specifier, aliases, all)
                && target != path
                && files.contains_key(target.as_str())
            {
                edges.insert((path.to_string(), target));
            }
        }
    }
    edges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_imports_exports_and_requires() {
        let found = specifiers(
            "import a from './a';\nimport type { B } from \"../b\";\nimport './side';\nexport * from './c'\nconst d = require('./d');\nconst e = await import(`./e`);\n// import x from './x'\nconst s = 'from';\n",
        );
        assert_eq!(found, ["./a", "../b", "./side", "./c", "./d", "./e"]);
    }

    #[test]
    fn resolves_relative_paths_aliases_and_indexes() {
        let all: BTreeSet<String> = [
            "client/src/app/page.tsx",
            "client/src/lib/api.ts",
            "client/src/ui/index.ts",
            "client/src/util.ts",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let aliases = BTreeMap::from([("@/".to_string(), "client/src/".to_string())]);
        let from = "client/src/app/page.tsx";
        let resolve = |s: &str| resolve(from, s, &aliases, &all);
        assert_eq!(
            resolve("../lib/api").as_deref(),
            Some("client/src/lib/api.ts")
        );
        assert_eq!(
            resolve("../lib/api.js").as_deref(),
            Some("client/src/lib/api.ts")
        );
        assert_eq!(resolve("@/ui").as_deref(), Some("client/src/ui/index.ts"));
        assert_eq!(resolve("@/util").as_deref(), Some("client/src/util.ts"));
        assert_eq!(resolve("react"), None);
    }
}
