//! Java and Kotlin, which share packages and use each other: which files a
//! file uses, by its imports, and by name for what needs none: the rest of
//! its package, `import a.b.*` and names written in full. Members reached
//! through a value aren't followed, as that takes a compiler; Kotlin's
//! top-level functions and extensions are.

mod java;
mod kotlin;
mod strip;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::functions::{Code, Def, Kind};

pub const JAVA: &[&str] = &["java"];
pub const KOTLIN: &[&str] = &["kt", "kts"];

/// The first and last token of a stretch of code.
type Range = (usize, usize);

/// What one file declares.
#[derive(Debug, Default)]
struct Read {
    package: String,
    imports: Vec<Import>,
    /// The token the code after the imports starts at.
    body: usize,
    /// What Java calls the class of a Kotlin file's functions, when the file
    /// sets it with `@file:JvmName`.
    facade: Option<String>,
    /// The types other files can name, without the ones inside another.
    types: Vec<String>,
    /// The ones only its own package can, Java's without `public`.
    closed: BTreeSet<String>,
    /// The functions and properties outside of types, Kotlin only.
    callables: Vec<Callable>,
    /// The functions and properties in types, but for private ones.
    members: BTreeSet<String>,
    /// Every function and property, private or not.
    own: BTreeSet<String>,
    /// Names that are the file's own (types, parameters, local values) and
    /// where they hide anything else called that.
    hidden: HashMap<String, Vec<Range>>,
    defs: Vec<Def>,
}

#[derive(Debug, PartialEq, Eq)]
struct Import {
    path: Vec<String>,
    /// What the file calls it; `None` for `a.b.*`.
    name: Option<String>,
}

#[derive(Debug)]
struct Callable {
    name: String,
    /// Whether it's called on a value: `fun Item.total()`.
    extension: bool,
    /// The names in its receiver's type, or in its parameters, to tell
    /// functions called the same apart.
    takes: BTreeSet<String>,
}

impl Read {
    fn hide(&mut self, name: &str, range: Range) {
        self.hidden.entry(name.to_string()).or_default().push(range);
    }

    fn hides(&self, name: &str, at: usize) -> bool {
        self.hidden
            .get(name)
            .is_some_and(|ranges| ranges.iter().any(|r| (r.0..=r.1).contains(&at)))
    }
}

/// What a file's code names.
#[derive(Debug, Default)]
struct Names {
    /// `a.b.C` and where it is.
    paths: BTreeMap<Vec<String>, Vec<usize>>,
    /// What comes after a dot: `total` in `item.total()`.
    members: BTreeSet<String>,
}

/// Runs `with` on the code of `text` and what it declares.
fn read<T>(text: &str, kotlin: bool, with: impl FnOnce(&Code, Read) -> T) -> T {
    let stripped = strip::strip(text, kotlin);
    // Tokens from the code alone, but read from the text with its strings,
    // for signatures. A name keeps its backticks, so it's no keyword.
    let c = Code {
        toks: Code::new(&stripped.code).toks,
        code: &stripped.shown,
    };
    let mut out = head(&c, kotlin);
    if kotlin {
        kotlin::read(&c, text, &mut out);
    } else {
        java::read(&c, text, &mut out);
    }
    with(&c, out)
}

pub(super) fn definitions(text: &str, kotlin: bool) -> Vec<Def> {
    read(text, kotlin, |_, read| read.defs)
}

pub(super) fn idents(text: &str, kotlin: bool) -> BTreeSet<String> {
    let stripped = strip::strip(text, kotlin);
    Code::new(&stripped.code)
        .toks
        .iter()
        .filter(|t| t.kind == Kind::Ident)
        .filter_map(|t| text.get(t.start..t.end))
        .map(|name| name.trim_matches('`').to_string())
        .collect()
}

/// The name at `i`, without the backticks Kotlin can put around it.
fn name<'a>(c: &Code<'a>, i: usize) -> Option<&'a str> {
    let word = c.ident(i)?.trim_matches('`');
    (!word.is_empty() && !word.as_bytes()[0].is_ascii_digit()).then_some(word)
}

/// The names of `a.b.c` from `i`, and the token after them.
fn dotted(c: &Code, mut i: usize) -> (Vec<String>, usize) {
    let mut names = Vec::new();
    while let Some(word) = name(c, i) {
        names.push(word.to_string());
        i += 1;
        if !c.is(i, '.') || name(c, i + 1).is_none() {
            break;
        }
        i += 1;
    }
    (names, i)
}

/// Past the annotation whose `@` is at `i`.
fn annotation_end(c: &Code, i: usize) -> usize {
    let mut k = i + 1;
    // `@file:Name`, `@get:Name`.
    if c.ident(k).is_some() && c.is(k + 1, ':') {
        k += 2;
    }
    if c.is(k, '[') {
        return c.matching(k).map_or(k, |m| m + 1).max(i + 1);
    }
    while c.ident(k).is_some() {
        k += 1;
        if !c.is(k, '.') {
            break;
        }
        k += 1;
    }
    if c.is(k, '(') && c.toks[k - 1].end == c.toks[k].start {
        k = c.matching(k).map_or(k, |m| m + 1);
    }
    k
}

/// The names in the `<…>` at `at`, if there's one: `K` and `V` in
/// `<K : Any, V>`.
fn generics<'a>(c: &Code<'a>, at: usize) -> Vec<&'a str> {
    let mut found = Vec::new();
    if !c.is(at, '<') {
        return found;
    }
    let Some(close) = c.matching(at) else {
        return found;
    };
    let mut depth = 0;
    let mut start = true;
    let mut k = at + 1;
    while k < close {
        if c.is(k, '@') {
            k = annotation_end(c, k);
            continue;
        }
        match c.toks[k].kind {
            Kind::Punct('<' | '(' | '[') => depth += 1,
            Kind::Punct('>' | ')' | ']') => depth -= 1,
            Kind::Punct(',') if depth == 0 => start = true,
            Kind::Ident if start && !matches!(c.ident(k), Some("in" | "out" | "reified")) => {
                found.extend(name(c, k));
                start = false;
            }
            _ => {}
        }
        k += 1;
    }
    found
}

/// The constants an enum's body starts with, and the token after them.
fn enum_entries<'a>(c: &Code<'a>, from: usize, to: usize) -> (Vec<&'a str>, usize) {
    let mut found = Vec::new();
    let mut k = from;
    while k < to {
        if c.is(k, '@') {
            k = annotation_end(c, k);
            continue;
        }
        let Some(entry) = name(c, k) else {
            break;
        };
        found.push(entry);
        k += 1;
        for open in ['(', '{'] {
            if c.is(k, open) {
                k = c.matching(k).unwrap_or(to) + 1;
            }
        }
        if !c.is(k, ',') {
            break;
        }
        k += 1;
    }
    (found, k.min(to))
}

/// The package and imports at the top.
fn head(c: &Code, kotlin: bool) -> Read {
    let mut out = Read::default();
    let mut i = 0;
    while i < c.toks.len() {
        if c.is(i, '@') {
            if c.ident(i + 1) == Some("interface") {
                break;
            }
            let end = annotation_end(c, i);
            if let Some(k) = (i..end).find(|&k| c.ident(k) == Some("JvmName"))
                && c.is(k + 1, '(')
                && c.is(k + 2, '(')
                && c.is(k + 3, ')')
            {
                out.facade = Some(c.between(k + 2, k + 3).trim_matches('"').to_string());
            }
            i = end;
            continue;
        }
        if c.is(i, ';') {
            i += 1;
            continue;
        }
        match c.ident(i) {
            Some("package") => {
                let (path, end) = dotted(c, i + 1);
                out.package = path.join(".");
                i = end;
            }
            Some("import") => {
                let mut from = i + 1;
                if !kotlin
                    && matches!(c.ident(from), Some("static" | "module"))
                    && c.ident(from + 1).is_some()
                {
                    from += 1;
                }
                let (path, mut end) = dotted(c, from);
                let mut name = path.last().cloned();
                if c.is(end, '.') && c.is(end + 1, '*') {
                    name = None;
                    end += 2;
                } else if kotlin && c.ident(end) == Some("as") {
                    name = self::name(c, end + 1).map(str::to_string);
                    end += 2;
                }
                if !path.is_empty() {
                    out.imports.push(Import { path, name });
                }
                i = end;
            }
            _ => break,
        }
        out.body = i;
    }
    out
}

const KOTLIN_KEYWORDS: &[&str] = &[
    "as",
    "break",
    "class",
    "continue",
    "do",
    "else",
    "false",
    "for",
    "fun",
    "if",
    "in",
    "interface",
    "is",
    "null",
    "object",
    "package",
    "return",
    "super",
    "this",
    "throw",
    "true",
    "try",
    "typealias",
    "val",
    "var",
    "when",
    "while",
    // Words that are keywords in some places, and `it`.
    "by",
    "catch",
    "constructor",
    "finally",
    "get",
    "import",
    "init",
    "it",
    "set",
    "where",
];

const JAVA_KEYWORDS: &[&str] = &[
    "abstract",
    "assert",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extends",
    "final",
    "finally",
    "float",
    "for",
    "goto",
    "if",
    "implements",
    "import",
    "instanceof",
    "int",
    "interface",
    "long",
    "native",
    "new",
    "package",
    "permits",
    "private",
    "protected",
    "public",
    "record",
    "return",
    "sealed",
    "short",
    "static",
    "strictfp",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "throws",
    "transient",
    "try",
    "var",
    "void",
    "volatile",
    "when",
    "while",
    "yield",
    "true",
    "false",
    "null",
];

/// Every name in the code that could be another file's.
fn names(c: &Code, kotlin: bool, from: usize) -> Names {
    let mut out = Names::default();
    let keywords = if kotlin {
        KOTLIN_KEYWORDS
    } else {
        JAVA_KEYWORDS
    };
    let touches = |a: usize| c.toks.get(a + 1).is_some_and(|b| c.toks[a].end == b.start);
    for i in from..c.toks.len() {
        let (Some(raw), Some(word)) = (c.ident(i), name(c, i)) else {
            continue;
        };
        // `a..b` is a range, not a member.
        let range = i > 1 && c.pair(i - 2, '.', '.');
        let after_dot = i > 0 && c.is(i - 1, '.') && !range;
        // `Item::total`, but not `::total`.
        let referred = i > 2
            && c.pair(i - 2, ':', ':')
            && touches(i - 3)
            && !matches!(c.toks[i - 3].kind, Kind::Punct('(' | ',' | '=' | '{'));
        if after_dot || referred {
            out.members.insert(word.to_string());
            continue;
        }
        if keywords.contains(&raw) {
            continue;
        }
        let called = c.is(i + 1, '(');
        if kotlin {
            // `open class`, but `open()` may be a function.
            if kotlin::MODIFIERS.contains(&raw) && !called && !c.is(i + 1, '.') {
                continue;
            }
            // `loop@ for`, and `this@Screen`.
            let label = c.is(i + 1, '@') && touches(i);
            let to_label = i > 1 && c.is(i - 1, '@') && touches(i - 1) && {
                touches(i - 2) && c.ident(i - 2).is_some()
            };
            if label || to_label {
                continue;
            }
        } else if called
            && !word.starts_with(char::is_uppercase)
            && !(i > 0 && (c.ident(i - 1) == Some("new") || c.is(i - 1, '@')))
        {
            // A method. Java has none outside of types.
            continue;
        }
        // `name: Type`, and `name = value` in a call.
        let typed = kotlin && c.is(i + 1, ':') && !c.pair(i + 1, ':', ':');
        let argument = c.is(i + 1, '=')
            && !c.pair(i + 1, '=', '=')
            && i > 0
            && (c.is(i - 1, '(') || c.is(i - 1, ','));
        if typed || argument {
            continue;
        }
        out.paths.entry(dotted(c, i).0).or_default().push(i);
    }
    out
}

/// The files that declare each name, by its full name.
#[derive(Default)]
struct Index<'a> {
    types: HashMap<String, Vec<usize>>,
    /// The classes Java sees a Kotlin file's functions in: `UtilKt`.
    facades: HashMap<String, Vec<usize>>,
    callables: HashMap<String, Vec<(usize, &'a Callable)>>,
    packages: HashMap<&'a str, Vec<usize>>,
    /// The types only their own package can name.
    closed: BTreeSet<String>,
}

struct File<'a> {
    path: &'a str,
    kotlin: bool,
    read: Read,
    names: Names,
}

fn full(package: &str, name: &str) -> String {
    if package.is_empty() {
        name.to_string()
    } else {
        format!("{package}.{name}")
    }
}

/// `dates` in `src/dates.kt` is `DatesKt` to Java.
fn facade(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    let stem = file.split_once('.').map_or(file, |(stem, _)| stem);
    let mut chars = stem.chars();
    let first = chars.next().map(|c| c.to_uppercase().to_string());
    let rest: String = chars
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    format!("{}{rest}Kt", first.unwrap_or_default())
}

/// For each file, the other files it uses.
pub fn uses(files: &BTreeMap<&str, &str>) -> BTreeSet<(String, String)> {
    let files: Vec<File> = files
        .iter()
        .map(|(&path, &text)| {
            let kotlin = !path.ends_with(".java");
            let (mut read, names) = read(text, kotlin, |c, read| {
                let names = names(c, kotlin, read.body);
                (read, names)
            });
            if path.ends_with(".kts") {
                // What a script declares is its own.
                read.types.clear();
                read.callables.clear();
            }
            File {
                path,
                kotlin,
                read,
                names,
            }
        })
        .collect();
    let mut index = Index::default();
    for (i, f) in files.iter().enumerate() {
        let package = f.read.package.as_str();
        index.packages.entry(package).or_default().push(i);
        for name in &f.read.types {
            let files = index.types.entry(full(package, name)).or_default();
            files.push(i);
            if f.read.closed.contains(name) {
                index.closed.insert(full(package, name));
            }
        }
        for callable in &f.read.callables {
            let same = index.callables.entry(full(package, &callable.name));
            same.or_default().push((i, callable));
        }
        if !f.read.callables.is_empty() {
            let name = f.read.facade.clone().unwrap_or_else(|| facade(f.path));
            let same = index.facades.entry(full(package, &name));
            same.or_default().push(i);
        }
    }
    let mut edges = BTreeSet::new();
    for user in 0..files.len() {
        let used = Resolver {
            files: &files,
            index: &index,
            user,
        }
        .used();
        edges.extend(
            used.into_iter()
                .filter(|&f| f != user)
                .map(|f| (files[user].path.to_string(), files[f].path.to_string())),
        );
    }
    edges
}

/// Finds what one file uses.
struct Resolver<'a> {
    files: &'a [File<'a>],
    index: &'a Index<'a>,
    user: usize,
}

impl Resolver<'_> {
    fn used(&self) -> BTreeSet<usize> {
        let f = &self.files[self.user];
        let mut used = BTreeSet::new();
        for import in &f.read.imports {
            // `a.b.*` is a use by itself only when it's a type's members.
            used.extend(self.at_path(&import.path, import.name.is_some()));
        }
        let mut rest = Vec::new();
        for (path, places) in &f.names.paths {
            if places.iter().all(|&at| f.read.hides(&path[0], at)) || self.imported(&path[0]) {
                continue;
            }
            match self.around(&path[0], |full| self.type_named(full)) {
                Some(found) => used.extend(found),
                None => rest.push(path),
            }
        }
        if !f.kotlin {
            for path in rest {
                used.extend(self.at_path(path, false));
            }
            return used;
        }
        // The files whose types' members this one may name. A function called
        // like a member is likely the member, unless they're in one file.
        let mut near: BTreeSet<usize> = used.clone();
        near.insert(self.user);
        let package = f.read.package.as_str();
        near.extend(self.index.packages.get(package).into_iter().flatten());
        let function = |name: &str, extension: bool| {
            let found = self.around(name, |full| self.callables_named(full, extension))?;
            let member = near
                .iter()
                .any(|n| !found.contains(n) && self.files[*n].read.members.contains(name));
            (!member).then_some(found)
        };
        for path in rest {
            match function(&path[0], false) {
                Some(found) => used.extend(found),
                None if path.len() > 1 => used.extend(self.at_path(path, true)),
                None => {}
            }
        }
        for name in &f.names.members {
            if !self.imported(name)
                && !f.read.own.contains(name)
                && !COMMON_MEMBERS.contains(&name.as_str())
            {
                used.extend(function(name, true).unwrap_or_default());
            }
        }
        used
    }

    fn imported(&self, name: &str) -> bool {
        let imports = &self.files[self.user].read.imports;
        imports.iter().any(|i| i.name.as_deref() == Some(name))
    }

    /// What `find` finds for `name` in the file's package, or in one it
    /// imports all of.
    fn around(&self, name: &str, find: impl Fn(&str) -> Option<Vec<usize>>) -> Option<Vec<usize>> {
        let read = &self.files[self.user].read;
        find(&full(&read.package, name)).or_else(|| {
            read.imports
                .iter()
                .filter(|i| i.name.is_none())
                .map(|i| full(&i.path.join("."), name))
                .filter(|full| !self.index.closed.contains(full))
                .find_map(|full| find(&full))
        })
    }

    /// The files with what `path` starts with: `a.b.Store` in
    /// `a.b.Store.open`, or the function `a.b.open`.
    fn at_path(&self, path: &[String], callables: bool) -> Vec<usize> {
        (1..=path.len())
            .find_map(|n| {
                let full = path[..n].join(".");
                self.type_named(&full).or_else(|| {
                    (callables && n > 1)
                        .then(|| self.callables_named(&full, false))
                        .flatten()
                })
            })
            .unwrap_or_default()
    }

    fn type_named(&self, full: &str) -> Option<Vec<usize>> {
        let files = self.index.types.get(full).or_else(|| {
            // Kotlin can't name these.
            let java = !self.files[self.user].kotlin;
            java.then(|| self.index.facades.get(full)).flatten()
        })?;
        Some(self.nearest(files.clone()))
    }

    /// The files with the function or property `full`. Of several, the ones
    /// for types this file names; none when that doesn't tell.
    fn callables_named(&self, full: &str, extension: bool) -> Option<Vec<usize>> {
        let all: Vec<&(usize, &Callable)> = self
            .index
            .callables
            .get(full)?
            .iter()
            .filter(|(_, c)| c.extension || !extension)
            .collect();
        if all.is_empty() {
            return None;
        }
        let near = self.nearest(all.iter().map(|(f, _)| *f).collect());
        let left: Vec<_> = all.iter().filter(|(f, _)| near.contains(f)).collect();
        let same = left.iter().all(|(_, c)| c.takes == left[0].1.takes);
        if near.len() == 1 || same {
            return Some(near);
        }
        let f = &self.files[self.user];
        let named = |name: &String| {
            self.imported(name) || f.names.paths.keys().any(|path| path.contains(name))
        };
        let telling = left.iter().filter(|(_, c)| {
            c.takes.iter().any(|name| {
                let shared = left.iter().all(|(_, other)| other.takes.contains(name));
                !shared && named(name)
            })
        });
        let files: BTreeSet<usize> = telling.map(|(file, _)| *file).collect();
        Some(files.into_iter().collect())
    }

    /// Of several files declaring the same name, the ones sharing the most
    /// folders with this one: two apps in a repository can share a package,
    /// and an app can have a file for each platform.
    fn nearest(&self, mut files: Vec<usize>) -> Vec<usize> {
        files.sort_unstable();
        files.dedup();
        let folders = |f: usize| {
            let path = self.files[f].path;
            path.rsplit_once('/').map_or("", |(dir, _)| dir).split('/')
        };
        let shared = |f: usize| {
            folders(self.user)
                .zip(folders(f))
                .take_while(|(a, b)| a == b)
                .count()
        };
        let most = files.iter().map(|&f| shared(f)).max().unwrap_or(0);
        files.retain(|&f| f == self.user || shared(f) == most);
        if files.contains(&self.user) {
            return vec![self.user];
        }
        files
    }
}

/// Members so many types have that an extension called the same says
/// nothing about whose is meant.
const COMMON_MEMBERS: &[&str] = &[
    "add",
    "all",
    "also",
    "any",
    "append",
    "apply",
    "clear",
    "close",
    "collect",
    "contains",
    "copy",
    "count",
    "equals",
    "filter",
    "find",
    "first",
    "flatMap",
    "forEach",
    "format",
    "get",
    "hashCode",
    "id",
    "invoke",
    "isEmpty",
    "isNotEmpty",
    "iterator",
    "join",
    "key",
    "last",
    "let",
    "length",
    "map",
    "minus",
    "name",
    "next",
    "plus",
    "put",
    "remove",
    "replace",
    "run",
    "set",
    "size",
    "sort",
    "split",
    "start",
    "stop",
    "toInt",
    "toList",
    "toLong",
    "toString",
    "trim",
    "use",
    "value",
    "values",
];

#[cfg(test)]
mod tests;
