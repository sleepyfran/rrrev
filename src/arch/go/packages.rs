//! Finds the folder a Go import path is. A path starts with its module's
//! path, which only `go.mod` says, and `go.mod`'s text isn't at hand: it's
//! worked out from what the module's own files import.

use std::collections::{BTreeMap, BTreeSet};

/// The first parts of the standard library's import paths, and cgo's `C`.
/// A project's own `log` folder is never imported as just `log`.
const STANDARD: &[&str] = &[
    "C",
    "archive",
    "bufio",
    "builtin",
    "bytes",
    "cmp",
    "compress",
    "container",
    "context",
    "crypto",
    "database",
    "debug",
    "embed",
    "encoding",
    "errors",
    "expvar",
    "flag",
    "fmt",
    "go",
    "hash",
    "html",
    "image",
    "index",
    "io",
    "iter",
    "log",
    "maps",
    "math",
    "mime",
    "net",
    "os",
    "path",
    "plugin",
    "reflect",
    "regexp",
    "runtime",
    "slices",
    "sort",
    "strconv",
    "strings",
    "structs",
    "sync",
    "syscall",
    "testing",
    "text",
    "time",
    "unicode",
    "unique",
    "unsafe",
    "weak",
];

fn is_standard(import: &str) -> bool {
    STANDARD.contains(&import.split('/').next().unwrap_or(""))
}

pub fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// `path` without `start` and the slash after it.
fn within<'a>(path: &'a str, start: &str) -> Option<&'a str> {
    if start.is_empty() || path == start {
        return Some(&path[start.len()..]);
    }
    path.strip_prefix(start)?.strip_prefix('/')
}

/// `path` without `end` and the slash before it.
fn before<'a>(path: &'a str, end: &str) -> Option<&'a str> {
    path.strip_suffix(end)?.strip_suffix('/')
}

fn join(a: &str, b: &str) -> String {
    match (a, b) {
        ("", _) => b.to_string(),
        (_, "") => a.to_string(),
        _ => format!("{a}/{b}"),
    }
}

/// The project's folders with Go in them, and the modules they're in.
pub struct Packages {
    folders: BTreeSet<String>,
    /// The folder of each `go.mod`, with the module's path when it could be
    /// told. Files in no module count as one at the top.
    modules: BTreeMap<String, Option<String>>,
}

impl Packages {
    /// `imports` has each file with a path it imports.
    pub fn new<'a>(all: impl Iterator<Item = &'a str>, imports: &[(&str, &str)]) -> Packages {
        let mut packages = Packages {
            folders: BTreeSet::new(),
            modules: BTreeMap::from([(String::new(), None)]),
        };
        for path in all {
            if path.ends_with(".go") {
                packages.folders.insert(folder(path).to_string());
            } else if path == "go.mod" || path.ends_with("/go.mod") {
                packages.modules.insert(folder(path).to_string(), None);
            }
        }
        let mut imported: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
        for (from, import) in imports.iter().filter(|(_, i)| !is_standard(i)) {
            let module = packages.module(folder(from)).to_string();
            imported.entry(module).or_default().insert(import);
        }
        for (module, imports) in &imported {
            let path = packages.module_path(module, imports);
            packages.modules.insert(module.clone(), path);
        }
        // A module that imports nothing of its own, in a repository whose
        // other modules are named after their folders: it is too.
        let known: Vec<String> = packages.modules.values().flatten().cloned().collect();
        let unknown: Vec<String> = packages
            .modules
            .iter()
            .filter(|(dir, path)| path.is_none() && !dir.is_empty())
            .map(|(dir, _)| dir.clone())
            .collect();
        for module in unknown {
            let path = packages
                .folders
                .iter()
                .filter(|dir| packages.module(dir) == module)
                .flat_map(|dir| imported.values().flatten().filter_map(|i| before(i, dir)))
                .find(|repo| known.iter().any(|k| within(k, repo).is_some()))
                .map(|repo| join(repo, &module));
            packages.modules.insert(module, path);
        }
        packages
    }

    /// The folder of the module `dir` is in: the nearest around it.
    fn module(&self, dir: &str) -> &str {
        let mut around = dir;
        loop {
            if let Some((module, _)) = self.modules.get_key_value(around) {
                return module;
            }
            around = folder(around);
        }
    }

    /// The path that makes the most of what `module` imports its own
    /// folders. `None` when there's none, or no telling between two.
    fn module_path(&self, module: &str, imports: &BTreeSet<&str>) -> Option<String> {
        let own: BTreeSet<&str> = self
            .folders
            .iter()
            .filter(|dir| self.module(dir) == module)
            .filter_map(|dir| within(dir, module))
            .collect();
        let candidates: BTreeSet<&str> = imports
            .iter()
            .flat_map(|import| {
                import
                    .match_indices('/')
                    .filter(|(at, _)| own.contains(&import[at + 1..]))
                    .map(|(at, _)| &import[..at])
            })
            .collect();
        let score = |path: &str| {
            let found: Vec<bool> = imports
                .iter()
                .filter_map(|import| within(import, path))
                .map(|dir| own.contains(dir))
                .collect();
            let hits = found.iter().filter(|hit| **hit).count();
            // `a.b/c` with `d/e` in it, over `a.b/c/d` with `e`.
            let short = std::cmp::Reverse(path.matches('/').count());
            (2 * hits as isize - found.len() as isize, short)
        };
        let best = candidates.iter().map(|path| score(path)).max()?;
        let mut first = candidates.iter().filter(|path| score(path) == best);
        let path = first.next()?;
        (best.0 > 0 && first.next().is_none()).then(|| path.to_string())
    }

    /// The folder `import` is, for a file in the folder `from`; `None` for
    /// the standard library's and other projects'.
    pub fn find(&self, from: &str, import: &str) -> Option<&str> {
        if is_standard(import) {
            return None;
        }
        let own = self.module(from);
        let vendored = join(own, &format!("vendor/{import}"));
        if let Some(dir) = self.folders.get(&vendored) {
            return Some(dir);
        }
        self.modules
            .iter()
            .filter_map(|(module, path)| {
                let path = path.as_deref()?;
                let dir = self.folders.get(&join(module, within(import, path)?))?;
                (self.module(dir) == module).then_some((module == own, path.len(), dir))
            })
            .max()
            .map(|(_, _, dir)| dir.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packages(all: &[&str], imports: &[(&str, &str)]) -> Packages {
        Packages::new(all.iter().copied(), imports)
    }

    #[test]
    fn other_projects_are_not_this_one() {
        let imports = [
            ("server/cmd/main.go", "ex.com/app/internal/store"),
            ("server/cmd/main.go", "ex.com/app"),
            ("server/cmd/main.go", "log"),
            ("server/cmd/main.go", "github.com/stretchr/testify/assert"),
            ("server/cmd/main.go", "github.com/other/internal/store"),
            ("server/cmd/main.go", "ex.com/app/internal/log"),
        ];
        let p = packages(
            &[
                "server/go.mod",
                "server/app.go",
                "server/assert/assert.go",
                "server/internal/log/log.go",
                "server/internal/store/store.go",
                "server/log/log.go",
                "server/store/store.go",
            ],
            &imports,
        );
        let found: Vec<_> = imports
            .iter()
            .map(|(_, i)| p.find("server/cmd", i))
            .collect();
        assert_eq!(
            found,
            [
                Some("server/internal/store"),
                Some("server"),
                None,
                None,
                None,
                Some("server/internal/log"),
            ]
        );
    }

    #[test]
    fn modules_of_a_repository_find_each_other() {
        let imports = [
            ("api/main.go", "ex.com/repo/api/store"),
            ("api/main.go", "ex.com/repo/libs/mail"),
            ("api/main.go", "ex.com/repo/libs/mail/smtp"),
            ("api/main.go", "github.com/libs/mail"),
        ];
        let p = packages(
            &[
                "api/go.mod",
                "api/main.go",
                "api/store/store.go",
                "api/vendor/github.com/libs/mail/mail.go",
                "libs/mail/go.mod",
                "libs/mail/mail.go",
                "libs/mail/smtp/smtp.go",
            ],
            &imports,
        );
        let found: Vec<_> = imports.iter().map(|(_, i)| p.find("api", i)).collect();
        assert_eq!(
            found,
            [
                Some("api/store"),
                Some("libs/mail"),
                Some("libs/mail/smtp"),
                Some("api/vendor/github.com/libs/mail"),
            ]
        );
    }

    #[test]
    fn two_that_fit_as_well_are_neither() {
        let imports = [("main.go", "a.com/x/log"), ("main.go", "b.com/y/log")];
        let p = packages(&["go.mod", "main.go", "log/log.go"], &imports);
        assert_eq!(p.find("", "a.com/x/log"), None);
        assert_eq!(p.find("", ""), None);
    }
}
