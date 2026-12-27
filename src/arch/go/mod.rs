//! Go: which files a file uses, by the names it says. The files of a
//! package see each other's names without importing anything, so an edge
//! goes to the file declaring the name, in the same package or, for
//! `store.Open`, in the one imported. Methods are followed only from what
//! has its type written down: receivers, parameters, variables, fields.

mod defs;
mod packages;
mod read;
mod scan;

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use super::lex::Syntax;
use packages::{Packages, folder};
use read::{Facts, Name};

pub(super) use defs::definitions;

pub(super) const SYNTAX: Syntax = Syntax {
    line_comments: &["//"],
    // A raw string is like a comment: nothing is escaped in it.
    block_comments: &[("/*", "*/"), ("`", "`")],
    nested: false,
    strings: &["\"", "'"],
    char_literals: false,
    raw_strings: false,
    multiline_strings: false,
    swift_strings: false,
};

pub const EXTENSIONS: &[&str] = &["go"];

const SYSTEMS: &[&str] = &[
    "aix",
    "android",
    "darwin",
    "dragonfly",
    "freebsd",
    "illumos",
    "ios",
    "js",
    "linux",
    "netbsd",
    "openbsd",
    "plan9",
    "solaris",
    "wasip1",
    "windows",
];

const PROCESSORS: &[&str] = &[
    "386", "amd64", "arm", "arm64", "loong64", "mips", "mips64", "mips64le", "mipsle", "ppc64",
    "ppc64le", "riscv64", "s390x", "wasm",
];

/// The build tags a file wants set, or not set: from its name, like
/// `open_linux.go`, and its `//go:build` line when that's a plain list.
fn build_tags(path: &str, text: &str) -> BTreeSet<(String, bool)> {
    let mut tags = BTreeSet::new();
    let file = path.rsplit('/').next().unwrap_or(path);
    let stem = file.strip_suffix(".go").unwrap_or(file);
    let stem = stem.strip_suffix("_test").unwrap_or(stem);
    // What's before the first `_` is never a tag: `linux.go` is for all.
    let words: Vec<&str> = stem.split('_').skip(1).collect();
    let mut last = words.iter().rev();
    let mut word = last.next();
    if let Some(processor) = word.filter(|w| PROCESSORS.contains(w)) {
        tags.insert((processor.to_string(), true));
        word = last.next();
    }
    if let Some(system) = word.filter(|w| SYSTEMS.contains(w)) {
        tags.insert((system.to_string(), true));
    }
    let line = text
        .lines()
        .take_while(|l| !l.starts_with("package "))
        .find_map(|l| l.strip_prefix("//go:build "));
    if let Some(line) = line.filter(|l| !l.contains("||") && !l.contains('(')) {
        for tag in line.split("&&").map(str::trim) {
            let name = tag.trim_start_matches('!');
            tags.insert((name.to_string(), name.len() == tag.len()));
        }
    }
    tags
}

/// Whether two files can be in the same build.
fn build_together(a: &BTreeSet<(String, bool)>, b: &BTreeSet<(String, bool)>) -> bool {
    a.iter().all(|(tag, on)| {
        let differs = |known: &[&str]| {
            *on && known.contains(&tag.as_str())
                && b.iter()
                    .any(|(t, on)| *on && t != tag && known.contains(&t.as_str()))
        };
        !b.contains(&(tag.clone(), !on)) && !differs(SYSTEMS) && !differs(PROCESSORS)
    })
}

struct File<'a> {
    path: &'a str,
    facts: Facts,
    tags: BTreeSet<(String, bool)>,
    /// The package it's in.
    package: usize,
    /// The project's packages it imports, by the name they have in it.
    imports: BTreeMap<String, usize>,
    /// The ones it imports with `.`, whose names it uses as its own.
    dots: Vec<usize>,
}

impl File<'_> {
    fn is_test(&self) -> bool {
        self.path.ends_with("_test.go")
    }
}

struct Project<'a> {
    files: Vec<File<'a>>,
    /// The files declaring each name of each package.
    declared: HashMap<(usize, String), Vec<usize>>,
    edges: BTreeSet<(String, String)>,
}

/// For each file, the other files it uses. `all` is every path there is.
pub fn uses(files: &BTreeMap<&str, &str>, all: &BTreeSet<String>) -> BTreeSet<(String, String)> {
    // A folder can have several packages: `store`, its `store_test`, and
    // programs to run on their own.
    let mut ids: BTreeMap<(&str, String), usize> = BTreeMap::new();
    let mut read: Vec<File> = Vec::new();
    for (&path, &text) in files {
        let facts = read::facts(text);
        let next = ids.len();
        let key = (folder(path), facts.package.clone());
        read.push(File {
            path,
            tags: build_tags(path, text),
            package: *ids.entry(key).or_insert(next),
            facts,
            imports: BTreeMap::new(),
            dots: Vec::new(),
        });
    }
    let imports: Vec<(&str, &str)> = read
        .iter()
        .flat_map(|f| f.facts.imports.iter().map(|i| (f.path, i.path.as_str())))
        .collect();
    let paths = all.iter().map(String::as_str).chain(files.keys().copied());
    let packages = Packages::new(paths, &imports);
    // What importing a folder gives: not its tests, nor a `main` next to it.
    let mut importable: HashMap<&str, (&str, usize)> = HashMap::new();
    for ((dir, name), id) in &ids {
        let is_tests = read
            .iter()
            .filter(|f| f.package == *id)
            .all(|f| f.is_test());
        let taken = importable.get(dir).is_some_and(|(n, _)| *n != "main");
        if !is_tests && !(taken && name == "main") {
            importable.insert(dir, (name, *id));
        }
    }

    let mut edges = BTreeSet::new();
    let mut named = Vec::new();
    for (at, file) in read.iter().enumerate() {
        for import in &file.facts.imports {
            let Some((name, id)) = packages
                .find(folder(file.path), &import.path)
                .and_then(|dir| importable.get(dir))
            else {
                continue;
            };
            if import.alias.as_deref() == Some("_") {
                // Imported only for what its `init`s do.
                for other in read.iter().filter(|o| o.package == *id) {
                    if other.facts.init && !other.is_test() {
                        edges.insert((file.path.to_string(), other.path.to_string()));
                    }
                }
            } else {
                let name = import.alias.as_deref().unwrap_or(name).to_string();
                named.push((at, name, *id));
            }
        }
    }
    for (at, name, id) in named {
        if name == "." {
            read[at].dots.push(id);
        } else {
            read[at].imports.insert(name, id);
        }
    }

    let mut declared: HashMap<(usize, String), Vec<usize>> = HashMap::new();
    for (at, file) in read.iter().enumerate() {
        for name in &file.facts.declares {
            declared
                .entry((file.package, name.clone()))
                .or_default()
                .push(at);
        }
    }
    let mut project = Project {
        files: read,
        declared,
        edges,
    };
    for user in 0..project.files.len() {
        project.follow(user);
    }
    project.edges
}

impl Project<'_> {
    /// Adds the edges out of the file `user`.
    fn follow(&mut self, user: usize) {
        let mut targets = BTreeSet::new();
        let facts = &self.files[user].facts;
        for name in &facts.names {
            let Some((package, at)) = self.find(user, name) else {
                continue;
            };
            targets.extend(self.declaring(user, package, &name[at]));
            // `db.Save`, of a variable of the package's.
            if let Some((file, of)) = self.field(package, "", &name[at]) {
                targets.extend(self.member(user, file, of, &name[at + 1..]));
            }
        }
        for (of, members) in &facts.members {
            targets.extend(self.member(user, user, of, members));
        }
        let from = self.files[user].path;
        for target in targets {
            let to = self.files[target].path;
            if to != from {
                self.edges.insert((from.to_string(), to.to_string()));
            }
        }
    }

    /// The package `name`, written in `file`, is from, and which part of it
    /// is the package's own name.
    fn find(&self, file: usize, name: &[String]) -> Option<(usize, usize)> {
        let file = &self.files[file];
        let first = name.first()?;
        if let Some(package) = file.imports.get(first) {
            return (name.len() > 1).then_some((*package, 1));
        }
        [&file.package]
            .into_iter()
            .chain(&file.dots)
            .find(|package| self.declared.contains_key(&(**package, first.clone())))
            .map(|package| (*package, 0))
    }

    /// The files declaring `name` in `package`, as `user` sees it. There are
    /// several when each is for another build, like `open_linux.go` and
    /// `open_windows.go`; none when it's the user's own.
    fn declaring(&self, user: usize, package: usize, name: &str) -> Vec<usize> {
        let Some(files) = self.declared.get(&(package, name.to_string())) else {
            return Vec::new();
        };
        if files.contains(&user) {
            return Vec::new();
        }
        let from = &self.files[user];
        let sees = |file: &File| {
            // Tests' names are only for the tests next to them, and a file
            // no build has is run on its own.
            let test = !file.is_test() || from.is_test() && folder(file.path) == folder(from.path);
            test && !file.tags.contains(&("ignore".to_string(), true))
                && build_together(&from.tags, &file.tags)
        };
        files
            .iter()
            .copied()
            .filter(|&f| sees(&self.files[f]))
            .collect()
    }

    /// The type of `field` in the type `of`, and the file saying so.
    fn field(&self, package: usize, of: &str, field: &str) -> Option<(usize, &Name)> {
        let whole = if of.is_empty() { field } else { of };
        let key = (of.to_string(), field.to_string());
        self.declared
            .get(&(package, whole.to_string()))?
            .iter()
            .find_map(|&f| Some((f, self.files[f].facts.fields.get(&key)?)))
    }

    /// The files with the method that `members` ends up at, from a value of
    /// the type `of`, written in `file`: for `db.Save` from a `Server`, the
    /// one with the `Save` of its field `db`'s type.
    fn member(&self, user: usize, file: usize, of: &Name, members: &[String]) -> Vec<usize> {
        let mut at = Some((file, of));
        for member in members {
            let Some((file, of)) = at.take() else {
                break;
            };
            // The type, then the ones embedded in it, nearest first.
            let mut types = VecDeque::from([(file, of)]);
            let mut seen = BTreeSet::new();
            while let Some((file, name)) = types.pop_front() {
                let Some((package, i)) = self.find(file, name) else {
                    continue;
                };
                let of = &name[i];
                if !seen.insert((package, of)) {
                    continue;
                }
                let method = format!("{of}.{member}");
                if self.declared.contains_key(&(package, method.clone())) {
                    return self.declaring(user, package, &method);
                }
                at = self.field(package, of, member);
                if at.is_some() {
                    break;
                }
                for &f in self
                    .declared
                    .get(&(package, of.clone()))
                    .into_iter()
                    .flatten()
                {
                    let embeds = self.files[f].facts.embeds.get(of);
                    types.extend(embeds.into_iter().flatten().map(|e| (f, e)));
                }
            }
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edges(files: &[(&str, &str)]) -> Vec<(String, String)> {
        let all = files.iter().map(|(p, _)| p.to_string()).collect();
        let files = files.iter().copied().collect();
        uses(&files, &all).into_iter().collect()
    }

    fn pairs(edges: &[(String, String)]) -> Vec<(&str, &str)> {
        edges
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect()
    }

    #[test]
    fn finds_what_each_file_uses() {
        let found = edges(&[
            ("go.mod", ""),
            (
                "cmd/app/main.go",
                r#"package main

import (
	"log"
	_ "ex.com/app/internal/migrations"
	db "ex.com/app/internal/store"
	. "ex.com/app/internal/units"
	"github.com/other/project/web"
)

// web.Serve, Unused
func main() {
	db, err := db.Open("db.Item{}")
	log.Print(db.Item, err, Metre, web.Serve)
	helper(`Unused`)
}
"#,
            ),
            (
                "cmd/app/helper.go",
                "package main\nfunc helper(s string) {}\n",
            ),
            ("cmd/app/unused.go", "package main\nvar Unused, err int\n"),
            (
                "cmd/other/main.go",
                "package main\nfunc helper() {}\nfunc main() { helper() }\n",
            ),
            ("internal/log/log.go", "package log\nfunc Print() {}\n"),
            (
                "internal/migrations/a.go",
                "package migrations\nfunc init() { shared() }\n",
            ),
            (
                "internal/migrations/b.go",
                "package migrations\nfunc shared() {}\n",
            ),
            (
                "internal/store/item.go",
                "package store\ntype Item struct { Name string }\n",
            ),
            ("internal/store/name.go", "package store\nfunc Name() {}\n"),
            (
                "internal/store/open.go",
                "package store\nfunc Open(p string) (Item, error) { i := Item{Name: p}; return i, i.Name() }\n",
            ),
            (
                "internal/units/units.go",
                "package units\nconst Metre = 1\n",
            ),
            ("web/web.go", "package web\nfunc Serve() {}\n"),
        ]);
        assert_eq!(
            pairs(&found),
            [
                ("cmd/app/main.go", "cmd/app/helper.go"),
                ("cmd/app/main.go", "internal/migrations/a.go"),
                ("cmd/app/main.go", "internal/store/open.go"),
                ("cmd/app/main.go", "internal/units/units.go"),
                ("internal/migrations/a.go", "internal/migrations/b.go"),
                ("internal/store/open.go", "internal/store/item.go"),
            ]
        );
    }

    #[test]
    fn methods_are_found_by_written_types() {
        let found = edges(&[
            (
                "api/server.go",
                "package api\nimport \"ex.com/app/store\"\ntype Server struct { Base; db *store.DB }\nfunc New(db *store.DB) { s := &Server{db: db}; s.routes() }\n",
            ),
            (
                "api/routes.go",
                "package api\nfunc (s *Server) routes() { s.db.Save(); s.ping(); s.gone(); x.Load() }\n",
            ),
            ("api/base.go", "package api\ntype Base struct{}\n"),
            ("api/ping.go", "package api\nfunc (Base) ping() {}\n"),
            (
                "api/other.go",
                "package api\ntype T int\nfunc (T) gone() {}\nfunc (T) Load() {}\n",
            ),
            ("store/db.go", "package store\ntype DB struct{}\n"),
            ("store/load.go", "package store\nfunc (d *DB) Load() {}\n"),
            ("store/save.go", "package store\nfunc (d *DB) Save() {}\n"),
        ]);
        assert_eq!(
            pairs(&found),
            [
                ("api/ping.go", "api/base.go"),
                ("api/routes.go", "api/ping.go"),
                ("api/routes.go", "api/server.go"),
                ("api/routes.go", "store/save.go"),
                ("api/server.go", "api/base.go"),
                ("api/server.go", "api/routes.go"),
                ("api/server.go", "store/db.go"),
                ("store/load.go", "store/db.go"),
                ("store/save.go", "store/db.go"),
            ]
        );
    }

    #[test]
    fn tests_and_builds_keep_apart() {
        let found = edges(&[
            ("fs/fs.go", "package fs\nfunc Do() { open(); sync() }\n"),
            (
                "fs/fs_test.go",
                "package fs\nvar Sync = sync\nfunc open() {}\n",
            ),
            (
                "fs/out_test.go",
                "package fs_test\nimport \"ex.com/m/fs\"\nfunc f() { fs.Do(); fs.Sync(); open() }\n",
            ),
            (
                "fs/gen.go",
                "//go:build ignore\n\npackage main\nfunc main() { open() }\n",
            ),
            ("fs/open_linux.go", "package fs\nfunc open() { fd() }\n"),
            (
                "fs/open_windows_arm64.go",
                "package fs\nfunc open() { fd() }\n",
            ),
            ("fs/fd_linux.go", "package fs\nfunc fd() {}\n"),
            ("fs/fd_windows.go", "package fs\nfunc fd() {}\n"),
            (
                "fs/sync.go",
                "//go:build !race\n\npackage fs\nfunc sync() { lock() }\n",
            ),
            (
                "fs/race.go",
                "//go:build race\n\npackage fs\nfunc lock() {}\n",
            ),
            (
                "use/use.go",
                "package use\nimport \"ex.com/m/fs\"\nvar _ = fs.Sync\n",
            ),
        ]);
        assert_eq!(
            pairs(&found),
            [
                ("fs/fs.go", "fs/open_linux.go"),
                ("fs/fs.go", "fs/open_windows_arm64.go"),
                ("fs/fs.go", "fs/sync.go"),
                ("fs/fs_test.go", "fs/sync.go"),
                ("fs/open_linux.go", "fs/fd_linux.go"),
                ("fs/open_windows_arm64.go", "fs/fd_windows.go"),
                ("fs/out_test.go", "fs/fs.go"),
                ("fs/out_test.go", "fs/fs_test.go"),
            ]
        );
    }

    #[test]
    fn odd_input_is_fine() {
        assert!(edges(&[]).is_empty());
        // Types that embed each other.
        let loops =
            "package a\ntype A struct { *B }\ntype B struct { *A }\nfunc f(a A) { a.b.c() }\n";
        assert!(edges(&[("a.go", loops), ("b.go", ""), ("c.go", "package")]).is_empty());
    }
}
