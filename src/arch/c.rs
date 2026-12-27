//! C and C++: which files a file includes, by the paths in its `#include`
//! lines, and the functions it declares or defines. Both languages share
//! their headers, so they're read as one.
//!
//! A header and its source file stay two modules, with only the uses the
//! code has: `foo.c` includes `foo.h`, and so does whoever calls it, so both
//! point at `foo.h` and nothing points at `foo.c`. Sending the header's users
//! on to `foo.c` would draw uses no one wrote, and break layer rules that
//! keep `src/` behind `include/`. It does mean a function changed only in
//! `foo.c` has no callers by name: they use its prototype in `foo.h`.
//!
//! There's no build to ask for include folders, so a path that isn't next to
//! the file is looked for at the end of the project's paths.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::functions::{Code, Def, Kind};
use super::lex::{self, Syntax};

/// For the names a file mentions. Reading includes and functions goes
/// through `strip` below, which knows every raw string and escape.
pub(super) const SYNTAX: Syntax = Syntax {
    line_comments: &["//"],
    // Raw strings open and close differently, like a comment.
    block_comments: &[("/*", "*/"), ("R\"(", ")\"")],
    nested: false,
    strings: &["\""],
    char_literals: true,
    raw_strings: false,
    multiline_strings: false,
    swift_strings: false,
};

pub const EXTENSIONS: &[&str] = &["c", "h", "cc", "cpp", "cxx", "c++", "hpp", "hh", "hxx"];

/// The system's headers, which `<…>` means even when the project has a file
/// of the same name. C++'s own have no extension, so they never match one.
const SYSTEM: &[&str] = &[
    "assert.h",
    "complex.h",
    "ctype.h",
    "dirent.h",
    "dlfcn.h",
    "errno.h",
    "fcntl.h",
    "fenv.h",
    "float.h",
    "getopt.h",
    "inttypes.h",
    "iso646.h",
    "limits.h",
    "locale.h",
    "malloc.h",
    "math.h",
    "memory.h",
    "netdb.h",
    "poll.h",
    "pthread.h",
    "sched.h",
    "semaphore.h",
    "setjmp.h",
    "signal.h",
    "stdalign.h",
    "stdarg.h",
    "stdatomic.h",
    "stdbool.h",
    "stddef.h",
    "stdint.h",
    "stdio.h",
    "stdlib.h",
    "stdnoreturn.h",
    "string.h",
    "strings.h",
    "syslog.h",
    "termios.h",
    "tgmath.h",
    "threads.h",
    "time.h",
    "uchar.h",
    "unistd.h",
    "wchar.h",
    "wctype.h",
    "windows.h",
];

const SYSTEM_FOLDERS: &[&str] = &["sys", "net", "netinet", "arpa", "linux", "mach", "asm"];

/// An `#include`, as written.
#[derive(Debug, PartialEq, Eq)]
struct Include {
    path: String,
    /// `<…>` rather than `"…"`.
    angled: bool,
}

/// A file ready to read: everything here has the original's length, so
/// offsets hold.
#[derive(Debug, Default)]
struct Source {
    /// Without comments, strings and preprocessor lines.
    code: String,
    /// The same with its strings, for showing signatures.
    shown: String,
    includes: Vec<Include>,
}

fn blank(bytes: &mut [u8]) {
    for b in bytes {
        if *b != b'\n' {
            *b = b' ';
        }
    }
}

/// `text` without comments and strings, and without only its comments.
fn strip(text: &str) -> (Vec<u8>, Vec<u8>) {
    let bytes = text.as_bytes();
    let mut code = bytes.to_vec();
    let mut shown = bytes.to_vec();
    let mut i = 0;
    // The mark Windows editors put first would hide an `#include` there.
    if bytes.starts_with("\u{feff}".as_bytes()) {
        i = 3;
        blank(&mut code[..i]);
        blank(&mut shown[..i]);
    }
    while i < bytes.len() {
        let rest = &bytes[i..];
        let (len, comment) = if rest.starts_with(b"//") {
            (line_end(rest), true)
        } else if rest.starts_with(b"/*") {
            let end = find(&rest[2..], b"*/").map_or(rest.len(), |p| p + 4);
            (end, true)
        } else if let Some(len) = raw_string(bytes, i) {
            (len, false)
        } else if rest[0] == b'"' || rest[0] == b'\'' && !separates_digits(bytes, i) {
            (quoted(rest), false)
        } else {
            i += 1;
            continue;
        };
        blank(&mut code[i..i + len]);
        if comment {
            blank(&mut shown[i..i + len]);
        }
        i += len;
    }
    (code, shown)
}

fn find(bytes: &[u8], what: &[u8]) -> Option<usize> {
    bytes.windows(what.len()).position(|w| w == what)
}

/// Where the line at the start of `bytes` ends, following a `\` at its end
/// onto the next.
fn line_end(bytes: &[u8]) -> usize {
    let mut i = 0;
    while let Some(p) = bytes[i..].iter().position(|&b| b == b'\n') {
        let line = &bytes[..i + p];
        if !line.strip_suffix(b"\r").unwrap_or(line).ends_with(b"\\") {
            return i + p;
        }
        i += p + 1;
    }
    bytes.len()
}

/// The length of the raw string `R"x(…)x"` at `i`.
fn raw_string(bytes: &[u8], i: usize) -> Option<usize> {
    let rest = bytes[i..].strip_prefix(b"R\"")?;
    let before = bytes[..i]
        .iter()
        .rposition(|&b| !lex::is_ident_byte(b))
        .map_or(0, |p| p + 1);
    if !matches!(&bytes[before..i], b"" | b"L" | b"u" | b"U" | b"u8") {
        return None;
    }
    let open = rest.iter().take(17).position(|&b| b == b'(')?;
    if rest[..open]
        .iter()
        .any(|b| b.is_ascii_whitespace() || matches!(b, b'"' | b'\\' | b')'))
    {
        return None;
    }
    let close = [b")", &rest[..open], b"\""].concat();
    let end = find(&rest[open..], &close).map_or(rest.len(), |p| open + p + close.len());
    Some(end + 2)
}

/// Whether the `'` at `i` is inside a number, like `1'000`.
fn separates_digits(bytes: &[u8], i: usize) -> bool {
    let run = bytes[..i]
        .iter()
        .rev()
        .take_while(|&&b| lex::is_ident_byte(b) || b == b'\'')
        .last();
    run.is_some_and(u8::is_ascii_digit)
}

/// The length of the `"…"` or `'…'` at the start of `bytes`. An unclosed
/// one ends with its line.
fn quoted(bytes: &[u8]) -> usize {
    let mut i = 1;
    while i < bytes.len() {
        match bytes[i] {
            // `\` before a Windows line break too.
            b'\\' if bytes[i + 1..].starts_with(b"\r\n") => i += 3,
            b'\\' => i += 2,
            b'\n' => return i,
            b if b == bytes[0] => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

/// An `#if` that's still open: where each of its branches starts, and
/// whether the first is an `#if 0`.
struct Conditional {
    branches: Vec<usize>,
    dead: bool,
}

/// Whether a conditional's branch can be read along with the others: it
/// closes what it opens, and ends where a declaration does.
fn stands_alone(branch: &[u8]) -> bool {
    let mut depth = 0i32;
    for b in branch {
        match b {
            b'(' | b'{' => depth += 1,
            b')' | b'}' => depth -= 1,
            _ => {}
        }
    }
    let last = branch.iter().rfind(|b| !b.is_ascii_whitespace());
    depth == 0 && matches!(last, None | Some(b';' | b'}' | b':'))
}

fn read(text: &str) -> Source {
    let (mut code, mut shown) = strip(text);
    let mut includes = Vec::new();
    let mut open: Vec<Conditional> = Vec::new();
    let mut at = 0;
    while at < code.len() {
        let line = at;
        let indent = code[at..]
            .iter()
            .take_while(|b| matches!(b, b' ' | b'\t' | b'\r'))
            .count();
        if code.get(at + indent) != Some(&b'#') {
            at += code[at..]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(code.len() - at, |p| p + 1);
            continue;
        }
        let end = at + line_end(&text.as_bytes()[at..]);
        let directive = String::from_utf8_lossy(&shown[at + indent + 1..end]).into_owned();
        blank(&mut code[line..end]);
        blank(&mut shown[line..end]);
        at = end;
        let directive = directive.trim_start();
        let word = directive
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(directive.len());
        let (word, rest) = directive.split_at(word);
        let rest = rest.trim();
        match word {
            "include" | "import" if !open.iter().any(|c| c.dead && c.branches.len() == 1) => {
                includes.extend(include(rest));
            }
            "if" | "ifdef" | "ifndef" => open.push(Conditional {
                branches: vec![end],
                dead: word == "if" && rest == "0",
            }),
            "else" | "elif" | "elifdef" | "elifndef" => {
                if let Some(c) = open.last_mut() {
                    c.branches.push(end);
                }
            }
            "endif" => {
                let Some(c) = open.pop() else { continue };
                let ends = c.branches[1..].iter().copied().chain([line]);
                let mut branches: Vec<_> = c.branches.iter().copied().zip(ends).collect();
                if c.dead {
                    let (from, to) = branches.remove(0);
                    blank(&mut code[from..to]);
                    blank(&mut shown[from..to]);
                }
                // Two versions of the same `if (…) {` or function head can't
                // both be read, or their braces don't add up.
                if branches.len() > 1 && !branches.iter().all(|&(a, b)| stands_alone(&code[a..b])) {
                    for (from, to) in branches.drain(1..) {
                        blank(&mut code[from..to]);
                        blank(&mut shown[from..to]);
                    }
                }
            }
            _ => {}
        }
    }
    let string = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap_or_default();
    Source {
        code: string(code),
        shown: string(shown),
        includes,
    }
}

/// What comes after `#include`: a path, or `None` for a macro.
fn include(rest: &str) -> Option<Include> {
    let angled = rest.starts_with('<');
    let close = if angled { '>' } else { '"' };
    let path = rest.strip_prefix(['<', '"'])?;
    let path = path[..path.find(close)?].trim().replace('\\', "/");
    (!path.is_empty()).then_some(Include { path, angled })
}

/// `a/./b/../c` as `a/c`; `None` when it leaves the project.
fn normalize(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// Where `include`, in `from`, points. `by_name` has the project's paths by
/// file name.
fn resolve<'a>(
    from: &str,
    include: &Include,
    by_name: &HashMap<&str, Vec<&'a str>>,
) -> Option<&'a str> {
    // `../` from an include folder that isn't known: what's after it still
    // tells.
    let mut wanted = include.path.as_str();
    while let Some(rest) = wanted
        .strip_prefix("../")
        .or_else(|| wanted.strip_prefix("./"))
    {
        wanted = rest;
    }
    let wanted = normalize(wanted)?;
    let name = wanted.rsplit('/').next()?;
    let named = by_name.get(name)?;
    if !include.angled {
        let beside = normalize(&format!("{}/{}", folder(from), include.path));
        if let Some(found) = named.iter().find(|p| Some(**p) == beside.as_deref()) {
            return Some(found);
        }
    }
    let mut found: Vec<&str> = named
        .iter()
        .copied()
        .filter(|p| {
            p.strip_suffix(wanted.as_str())
                .is_some_and(|root| root.is_empty() || root.ends_with('/'))
        })
        .collect();
    if include.angled {
        let system = match wanted.split_once('/') {
            Some((first, _)) => SYSTEM_FOLDERS.contains(&first),
            // With no folder to go by, only a name the project has once.
            None => SYSTEM.contains(&name) || found.len() > 1,
        };
        if system {
            return None;
        }
    }
    // The nearest, then the one least deep; none when that doesn't settle it.
    let rank = |path: &str| {
        let root = path[..path.len() - wanted.len()].trim_end_matches('/');
        let shared = folder(from)
            .split('/')
            .zip(root.split('/'))
            .take_while(|(a, b)| a == b && !a.is_empty())
            .count();
        (Reverse(shared), path.matches('/').count())
    };
    found.sort_by_key(|p| rank(p));
    match found[..] {
        [] => None,
        [first, second, ..] if rank(first) == rank(second) => None,
        [first, ..] => Some(first),
    }
}

/// For each file, the other files it includes. `all` are the project's
/// paths, for telling when an include is of a file outside the layers.
pub fn uses(files: &BTreeMap<&str, &str>, all: &BTreeSet<String>) -> BTreeSet<(String, String)> {
    let mut by_name: HashMap<&str, Vec<&str>> = HashMap::new();
    let paths: BTreeSet<&str> = all
        .iter()
        .map(String::as_str)
        .chain(files.keys().copied())
        .collect();
    for path in paths {
        let name = path.rsplit('/').next().unwrap_or(path);
        by_name.entry(name).or_default().push(path);
    }
    let mut edges = BTreeSet::new();
    for (&path, &text) in files {
        for include in read(text).includes {
            if let Some(target) = resolve(path, &include, &by_name)
                && target != path
                && files.contains_key(target)
            {
                edges.insert((path.to_string(), target.to_string()));
            }
        }
    }
    edges
}

/// What can come before a declaration's type and isn't part of it.
const MODIFIERS: &[&str] = &[
    "static",
    "inline",
    "extern",
    "virtual",
    "explicit",
    "constexpr",
    "consteval",
    "constinit",
    "friend",
    "export",
    "register",
    "thread_local",
    "_Noreturn",
    "__inline",
    "__inline__",
    "__forceinline",
    "__extension__",
];

/// Words whose `(…)` is about the declaration, not its parameters.
const ATTRIBUTES: &[&str] = &[
    "__attribute__",
    "__attribute",
    "__declspec",
    "alignas",
    "_Alignas",
    "explicit",
];

/// Types written with a `(…)`.
const TYPE_CALLS: &[&str] = &["decltype", "typeof", "__typeof__", "_Atomic", "_BitInt"];

/// Words that are never a function's name.
const KEYWORDS: &[&str] = &[
    "if",
    "else",
    "for",
    "while",
    "do",
    "switch",
    "case",
    "return",
    "goto",
    "sizeof",
    "alignof",
    "catch",
    "throw",
    "new",
    "delete",
    "noexcept",
    "requires",
    "asm",
    "__asm__",
    "static_assert",
    "_Static_assert",
    "typeid",
    "co_return",
    "co_await",
    "co_yield",
    "void",
    "bool",
    "_Bool",
    "char",
    "short",
    "int",
    "long",
    "float",
    "double",
    "signed",
    "unsigned",
    "auto",
    "const",
    "volatile",
    "struct",
    "class",
    "union",
    "enum",
    "typename",
];

/// Whether `word` is written like a macro: `EXPORT`.
fn is_caps(word: &str) -> bool {
    word.len() > 1
        && word.bytes().any(|b| b.is_ascii_uppercase())
        && !word.bytes().any(|b| b.is_ascii_lowercase())
}

/// What the `}` coming up closes, when it isn't skipped with its `{`.
enum Scope {
    /// A namespace or `extern "C"`, which don't show in names.
    Open,
    /// A class, by its full name.
    Class(String),
}

/// The functions `text` defines or declares. One declared and then defined
/// in the same file counts once, as its definition.
pub(super) fn definitions(text: &str) -> Vec<Def> {
    let source = read(text);
    let code = Code::new(&source.code);
    let shown = Code {
        code: &source.shown,
        toks: code.toks.clone(),
    };
    let mut reader = Reader {
        c: code,
        shown,
        text,
        scopes: Vec::new(),
        found: Vec::new(),
    };
    reader.read();
    let defined: HashSet<String> = reader
        .found
        .iter()
        .filter(|f| f.body)
        .map(|f| f.overload.clone())
        .collect();
    reader
        .found
        .into_iter()
        .filter(|f| f.body || !defined.contains(&f.overload))
        .map(|f| f.def)
        .collect()
}

struct Found {
    def: Def,
    body: bool,
    /// Its name with its parameters' types, to tell overloads apart.
    overload: String,
}

struct Reader<'a> {
    c: Code<'a>,
    shown: Code<'a>,
    text: &'a str,
    scopes: Vec<Scope>,
    found: Vec<Found>,
}

/// A function's name in its declaration.
struct Name {
    /// Where it starts, with the types it's written after: `A::b`.
    from: usize,
    /// The token to point at.
    at: usize,
    /// The types it's written after.
    owners: Vec<String>,
    name: String,
}

impl Reader<'_> {
    /// Goes over the declarations outside functions, one at a time.
    fn read(&mut self) {
        let mut i = 0;
        while i < self.c.toks.len() {
            i = self.declaration(i).max(i + 1);
        }
    }

    fn len(&self) -> usize {
        self.c.toks.len()
    }

    /// The token past the bracket opening at `i`; the end when it's never
    /// closed.
    fn past_bracket(&self, i: usize) -> usize {
        self.c.matching(i).map_or(self.len(), |close| close + 1)
    }

    /// The `>` that closes the `<` at `i`; `None` when it's a less-than.
    fn angle_close(&self, i: usize) -> Option<usize> {
        let mut depth = 0;
        let mut j = i;
        while j < self.len() {
            match self.c.toks[j].kind {
                Kind::Punct('<') => depth += 1,
                Kind::Punct('>') if !self.c.pair(j - 1, '-', '>') => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(j);
                    }
                }
                Kind::Punct('(' | '[') => {
                    j = self.past_bracket(j);
                    continue;
                }
                Kind::Punct(';' | '{' | '}' | ')' | ']') => return None,
                _ => {}
            }
            j += 1;
        }
        None
    }

    /// The `<` that the `>` at `i` closes.
    fn angle_open(&self, i: usize) -> Option<usize> {
        let mut depth = 0;
        for j in (0..=i).rev() {
            match self.c.toks[j].kind {
                Kind::Punct('>') => depth += 1,
                Kind::Punct('<') => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(j);
                    }
                }
                Kind::Punct(';' | '{' | '}') => return None,
                _ => {}
            }
        }
        None
    }

    /// Past the declaration `i` is in: its `;`, or its block when it isn't a
    /// value. Stops at a `}` around it.
    fn past(&self, i: usize) -> usize {
        let mut value = false;
        let mut j = i;
        while j < self.len() {
            match self.c.toks[j].kind {
                Kind::Punct(';') => return j + 1,
                Kind::Punct('}') => return j,
                Kind::Punct('=') => value = true,
                Kind::Punct('(' | '[') => {
                    j = self.past_bracket(j);
                    continue;
                }
                Kind::Punct('{') => {
                    j = self.past_bracket(j);
                    if !value {
                        return j;
                    }
                    continue;
                }
                _ => {}
            }
            j += 1;
        }
        j
    }

    /// Past the modifier, attribute or `template<…>` at `i`, if there's one.
    fn past_modifier(&self, i: usize) -> Option<usize> {
        let c = &self.c;
        if c.pair(i, '[', '[') {
            return Some(self.past_bracket(i));
        }
        let word = c.ident(i)?;
        if word == "template" {
            // `template Foo<int>;` has none.
            if !c.is(i + 1, '<') {
                return Some(i + 1);
            }
            let mut j = self.angle_close(i + 1)? + 1;
            if c.ident(j) == Some("requires") {
                j = self.past_constraint(j + 1);
            }
            return Some(j);
        }
        if ATTRIBUTES.contains(&word) && c.is(i + 1, '(') {
            return Some(self.past_bracket(i + 1));
        }
        MODIFIERS.contains(&word).then_some(i + 1)
    }

    /// Past `A<T> && (B || C)`, from just after `requires`.
    fn past_constraint(&self, mut i: usize) -> usize {
        let c = &self.c;
        loop {
            while c.is(i, '!') {
                i += 1;
            }
            if c.is(i, '(') {
                i = self.past_bracket(i);
            } else {
                while c.ident(i).is_some() {
                    i += 1;
                    if c.is(i, '<')
                        && let Some(close) = self.angle_close(i)
                    {
                        i = close + 1;
                    }
                    if !c.pair(i, ':', ':') {
                        break;
                    }
                    i += 2;
                }
            }
            if !(c.pair(i, '&', '&') || c.pair(i, '|', '|')) {
                return i;
            }
            i += 2;
        }
    }

    fn past_modifiers(&self, mut i: usize) -> usize {
        while let Some(next) = self.past_modifier(i) {
            i = next;
        }
        i
    }

    /// The class around, by its full name.
    fn class(&self) -> Option<&str> {
        self.scopes.iter().rev().find_map(|s| match s {
            Scope::Class(name) => Some(name.as_str()),
            Scope::Open => None,
        })
    }

    /// Reads the declaration at `i`, and returns where the next one starts:
    /// inside its block, for a namespace or class.
    fn declaration(&mut self, i: usize) -> usize {
        let c = &self.c;
        if c.is(i, '}') {
            self.scopes.pop();
            return i + 1;
        }
        if c.is(i, ';') {
            return i + 1;
        }
        if c.is(i, '@') {
            // Objective-C, in a header shared with it.
            return if c.ident(i + 1) == Some("end") {
                i + 2
            } else {
                self.past(i)
            };
        }
        let head = self.past_modifiers(i);
        // A macro in front of a class or namespace, like `EXPORT`.
        let mut at = head;
        while c.ident(at).is_some_and(is_caps) && c.ident(at + 1).is_some() {
            at = self.past_modifiers(at + 1);
        }
        if c.is(head, '{') {
            // `extern "C" {` and `export {`; any other block isn't code to
            // read here.
            if head > i && matches!(c.ident(head - 1), Some("extern" | "export")) {
                self.scopes.push(Scope::Open);
                return head + 1;
            }
            return self.past_bracket(head);
        }
        match c.ident(at) {
            Some("namespace") => {
                let mut j = at + 1;
                while j < self.len() && !(c.is(j, '{') || c.is(j, ';') || c.is(j, '}')) {
                    j += 1;
                }
                if c.is(j, '{') {
                    self.scopes.push(Scope::Open);
                }
                return if c.is(j, '}') { j } else { j + 1 };
            }
            Some("class" | "struct" | "union") => {
                if let Some((name, open)) = self.class_head(at) {
                    self.scopes.push(match (name, self.class()) {
                        (None, _) => Scope::Open,
                        (Some(name), None) => Scope::Class(name),
                        (Some(name), Some(outer)) => Scope::Class(format!("{outer}::{name}")),
                    });
                    return open + 1;
                }
            }
            Some("using" | "typedef" | "concept" | "static_assert" | "_Static_assert") => {
                return self.past(at);
            }
            _ => {}
        }
        self.function(i, head)
    }

    /// The name of the class at `i` and its `{`; `None` when it's only
    /// mentioned, as in `struct a *b(void)`.
    fn class_head(&self, i: usize) -> Option<(Option<String>, usize)> {
        let c = &self.c;
        let mut name: Option<String> = None;
        let mut j = i + 1;
        loop {
            if let Some(next) = self.past_modifier(j) {
                j = next;
            } else if let Some(word) = c.ident(j) {
                if j == i + 1 && c.is(j + 1, '(') {
                    // `class EXPORT(x) Name`.
                    j = self.past_bracket(j + 1);
                    continue;
                }
                if word != "final" {
                    name = Some(match name {
                        Some(outer) if j > 1 && c.pair(j - 2, ':', ':') => {
                            format!("{outer}::{word}")
                        }
                        _ => word.to_string(),
                    });
                }
                j += 1;
            } else if c.is(j, '<') {
                j = self.angle_close(j)? + 1;
            } else if c.pair(j, ':', ':') {
                j += 2;
            } else if c.is(j, ':') {
                // Past what it inherits from.
                let open = c.until(j, false, |c, k| c.is(k, '{') || c.is(k, ';'))?;
                return c.is(open, '{').then_some((name, open));
            } else {
                return c.is(j, '{').then_some((name, j));
            }
        }
    }

    /// Reads the function declared at `start`, whose modifiers end at `head`,
    /// if that's what it is. Returns where the next declaration starts.
    fn function(&mut self, start: usize, head: usize) -> usize {
        let c = &self.c;
        let mut j = head;
        while j < self.len() {
            if let Some(word) = c.ident(j) {
                if word == "operator" {
                    // Up to the parameters, past the ones of `operator()`.
                    let call = c.is(j + 1, '(') && c.is(j + 2, ')');
                    let mut open = if call { j + 3 } else { j + 1 };
                    while open < self.len()
                        && !(c.is(open, '(') || c.is(open, ';') || c.is(open, '{'))
                    {
                        open += 1;
                    }
                    if !c.is(open, '(') {
                        return self.past(j);
                    }
                    let name = self.operator(j, open);
                    return self.finish(start, head, name, open);
                }
                let called = c.is(j + 1, '(');
                j += 1;
                if called && (ATTRIBUTES.contains(&word) || TYPE_CALLS.contains(&word)) {
                    j = self.past_bracket(j);
                }
                continue;
            }
            match c.toks[j].kind {
                Kind::Punct('(') => {
                    let Some(name) = self.name(head, j) else {
                        return self.past(j);
                    };
                    let constructs = self.constructs(&name);
                    if constructs || name.from > head && !c.is(j + 1, '*') {
                        return self.finish(start, head, name, j);
                    }
                    // Nothing before the name: a macro, alone on its line or
                    // in front of a declaration, like `API(int) f(void)`.
                    let after = self.past_bracket(j);
                    let gap = c.toks.get(after).map_or("\n", |t| {
                        c.code
                            .get(c.toks[after - 1].end..t.start)
                            .unwrap_or_default()
                    });
                    let another = match c.ident(after) {
                        Some(word) => {
                            matches!(
                                word,
                                "class" | "struct" | "union" | "namespace" | "template"
                            )
                        }
                        // `LIST_OF(int) *f(void)`.
                        None => !c.is(after, '*') && !c.is(after, '&'),
                    };
                    if another || gap.contains('\n') {
                        return after;
                    }
                    j = after;
                }
                Kind::Punct('<') => match self.angle_close(j) {
                    Some(close) => j = close + 1,
                    None => return self.past(j),
                },
                Kind::Punct('[') => j = self.past_bracket(j),
                Kind::Punct(':') if c.pair(j, ':', ':') => j += 2,
                Kind::Punct(':')
                    if j > start
                        && matches!(
                            c.ident(j - 1),
                            Some(
                                "public"
                                    | "private"
                                    | "protected"
                                    | "signals"
                                    | "slots"
                                    | "Q_SLOTS"
                            )
                        ) =>
                {
                    return j + 1;
                }
                Kind::Punct('=' | '{' | '}' | ';' | '.') => return self.past(j).max(start + 1),
                _ => j += 1,
            }
        }
        j
    }

    /// The name before the parameters at `open`.
    fn name(&self, head: usize, open: usize) -> Option<Name> {
        let c = &self.c;
        let mut at = open.checked_sub(1)?;
        if c.is(at, '>') {
            // `max<int>(…)`.
            at = self.angle_open(at)?.checked_sub(1)?;
        }
        let word = c.ident(at)?;
        if at < head || KEYWORDS.contains(&word) || word.as_bytes()[0].is_ascii_digit() {
            return None;
        }
        let destroys = at > head && c.is(at - 1, '~');
        let from = at - usize::from(destroys);
        let (from, owners) = self.owners(head, from);
        Some(Name {
            from,
            at,
            owners,
            name: if destroys {
                format!("~{word}")
            } else {
                word.to_string()
            },
        })
    }

    /// The operator at `at`, with its parameters at `open`.
    fn operator(&self, at: usize, open: usize) -> Name {
        let what = self.shown.between(at, open);
        let spaced = what.starts_with(|c: char| c.is_alphabetic() || c == '_');
        let (from, owners) = self.owners(0, at);
        Name {
            from,
            at,
            owners,
            name: format!("operator{}{what}", if spaced { " " } else { "" }),
        }
    }

    /// The types written before the name at `from`, without their generic
    /// arguments, and where they start.
    fn owners(&self, head: usize, mut from: usize) -> (usize, Vec<String>) {
        let c = &self.c;
        let mut owners = Vec::new();
        while from >= head + 2 && c.pair(from - 2, ':', ':') {
            let mut k = from - 2;
            let mut owner = None;
            if k > head {
                k -= 1;
                if c.is(k, '>') {
                    k = self.angle_open(k).map_or(0, |open| open.saturating_sub(1));
                }
                owner = c
                    .ident(k)
                    .filter(|word| k >= head && !KEYWORDS.contains(word));
            }
            let Some(owner) = owner else {
                // `::name`, from the top.
                from -= 2;
                break;
            };
            owners.insert(0, owner.to_string());
            from = k;
        }
        (from, owners)
    }

    /// Whether `name` is a constructor or destructor, which have no type.
    fn constructs(&self, name: &Name) -> bool {
        let class = match name.owners.last() {
            Some(owner) => Some(owner.as_str()),
            None => self.class().and_then(|c| c.rsplit("::").next()),
        };
        class == Some(name.name.trim_start_matches('~'))
    }

    /// Adds the function called `name` with its parameters at `open`, once
    /// what's after them says it is one. Returns where the next declaration
    /// starts.
    fn finish(&mut self, start: usize, head: usize, name: Name, open: usize) -> usize {
        let c = &self.c;
        let Some(close) = c.matching(open) else {
            return self.len();
        };
        let Some(tail) = self.tail(close + 1) else {
            // A macro without a `;`, with the next declaration after it.
            return match c.ident(close + 1) {
                Some(_) => close + 1,
                None => self.past(open),
            };
        };
        let body = c.is(tail.end, '{');
        if !body && self.is_value(open, close) {
            return tail.end + 1;
        }
        let end = if body {
            match c.matching(tail.end) {
                Some(end) => end,
                None => return self.len(),
            }
        } else {
            tail.end
        };
        let is_friend = (start..head).any(|k| c.ident(k) == Some("friend"));
        let constructs = self.constructs(&name);
        let mut parts = Vec::new();
        if !is_friend && let Some(class) = self.class() {
            parts.push(class.to_string());
        }
        parts.extend(name.owners);
        parts.push(name.name.clone());
        let qualified = parts.join("::");
        let returns = if constructs {
            String::new()
        } else {
            self.returns(head, name.from)
        };
        let signature = format!(
            "{returns}{qualified}({}){}",
            self.shown.between(open, close),
            tail.shown
        );
        let def = Def {
            name: name.name,
            qualified,
            signature,
            text: self.text[c.toks[start].start..c.toks[end].end].to_string(),
            name_at: c.toks[name.at].start,
            start: c.toks[start].start,
        };
        let overload = format!(
            "{}({}){}",
            def.qualified,
            self.types(open, close),
            tail.shown
        );
        self.found.push(Found {
            def,
            body,
            overload,
        });
        end + 1
    }

    /// The type before the name at `name`, with the space after it if it has
    /// one: `int `, `char *`. Empty for an operator that's its own type.
    fn returns(&self, head: usize, name: usize) -> String {
        let c = &self.c;
        let mut from = head;
        loop {
            // A macro in front, unless it's the type itself: `UINT const`.
            let is_const = |k: usize| matches!(c.ident(k), Some("const" | "volatile"));
            let kind = from + 1 + usize::from(is_const(from + 1));
            let export = c.ident(from).is_some_and(is_caps)
                && kind < name
                && c.ident(kind).is_some_and(|word| !is_caps(word));
            match self.past_modifier(from) {
                Some(next) if next <= name => from = next,
                _ if export => from += 1,
                _ => break,
            }
        }
        if from >= name {
            return String::new();
        }
        let (Some(first), Some(last)) = (c.toks.get(from), c.toks.get(name)) else {
            return String::new();
        };
        let raw = &self.shown.code[first.start..last.start];
        let mut out = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if raw.ends_with(|c: char| c.is_whitespace()) {
            out.push(' ');
        }
        out
    }

    /// The parameters between `open` and `close` without their names and
    /// defaults, which a prototype and its definition can write differently.
    fn types(&self, open: usize, close: usize) -> String {
        let c = &self.c;
        let mut types = Vec::new();
        let mut j = open + 1;
        while j < close {
            let mut words: Vec<&str> = Vec::new();
            let mut value = false;
            while j < close && !c.is(j, ',') {
                let next = match c.toks[j].kind {
                    Kind::Punct('(' | '[' | '{') => self.past_bracket(j),
                    Kind::Punct('<') => self.angle_close(j).unwrap_or(j) + 1,
                    _ => j + 1,
                };
                value |= c.is(j, '=');
                if !value {
                    let inside = c.toks[j..next].iter();
                    words.extend(inside.map(|t| &c.code[t.start..t.end]));
                }
                j = next;
            }
            // The last word is the name, if there's a type before it.
            if let [before @ .., last] = &words[..]
                && last.bytes().all(lex::is_ident_byte)
                && !KEYWORDS.contains(last)
                && before.last() != Some(&":")
                && before
                    .iter()
                    .any(|w| !matches!(*w, "const" | "volatile" | "struct" | "enum" | "union"))
            {
                words.pop();
            }
            types.push(words.join(" "));
            j += 1;
        }
        types.join(", ")
    }

    /// Whether what's between `open` and `close` are values, not parameters:
    /// `Lock lock(1);` makes a variable.
    fn is_value(&self, open: usize, close: usize) -> bool {
        let c = &self.c;
        // A string is blank in the code.
        let quoted = self.shown.code[c.toks[open].end..c.toks[close].start]
            .trim_start()
            .starts_with(['"', '\'']);
        quoted
            || (open + 1..close)
                .filter(|&k| k == open + 1 || c.is(k - 1, ','))
                .any(|k| match c.ident(k) {
                    Some(word) => {
                        word.as_bytes()[0].is_ascii_digit()
                            || matches!(
                                word,
                                "true" | "false" | "nullptr" | "NULL" | "this" | "new" | "sizeof"
                            )
                    }
                    None => ['&', '*', '-', '{', '!'].into_iter().any(|p| c.is(k, p)),
                })
    }

    /// What's after a function's parameters, from `i`, up to its body or its
    /// `;`; `None` when it isn't a function's.
    fn tail(&self, mut i: usize) -> Option<Tail> {
        let c = &self.c;
        let mut shown = String::new();
        loop {
            if c.is(i, '{') || c.is(i, ';') {
                return Some(Tail { end: i, shown });
            }
            if let Some(word) = c.ident(i) {
                match word {
                    "const" | "volatile" => {
                        shown.push(' ');
                        shown.push_str(word);
                    }
                    "override" | "final" | "try" | "mutable" => {}
                    "requires" => {
                        i = self.past_constraint(i + 1);
                        continue;
                    }
                    "noexcept" | "throw" | "asm" => {}
                    _ if is_caps(word) || word.starts_with("__") => {}
                    // An old-style definition, or not a function.
                    _ => return None,
                }
                i += 1;
                if c.is(i, '(') {
                    i = self.past_bracket(i);
                }
            } else if c.pair(i, '-', '>') {
                let stop = c.until(i + 2, false, |c, k| {
                    c.is(k, '{') || c.is(k, ';') || c.is(k, '=') || c.ident(k) == Some("requires")
                })?;
                let returns = self.shown.between(i + 1, stop);
                let returns = returns
                    .trim_end_matches(" override")
                    .trim_end_matches(" final");
                shown.push_str(" -> ");
                shown.push_str(returns);
                i = stop;
            } else if c.pair(i, '[', '[') {
                i = self.past_bracket(i);
            } else if c.is(i, '&') {
                let both = c.pair(i, '&', '&');
                shown.push_str(if both { " &&" } else { " &" });
                i += 1 + usize::from(both);
            } else if c.is(i, '=') {
                // `= 0`, `= default` and `= delete`.
                let known = matches!(c.ident(i + 1), Some("0" | "default" | "delete"));
                return (known && c.is(i + 2, ';')).then_some(Tail { end: i + 2, shown });
            } else if c.is(i, ':') {
                i = self.past_initializers(i + 1)?;
            } else {
                return None;
            }
        }
    }

    /// Past a constructor's `a(1), b{2}`, from just after the `:`.
    fn past_initializers(&self, mut i: usize) -> Option<usize> {
        let c = &self.c;
        loop {
            while !(c.is(i, '(') || c.is(i, '{')) {
                i = if c.is(i, '<') {
                    self.angle_close(i)? + 1
                } else if c.ident(i).is_some() || c.is(i, ':') {
                    i + 1
                } else {
                    return None;
                };
            }
            i = c.matching(i)? + 1;
            while c.is(i, '.') {
                i += 1;
            }
            if !c.is(i, ',') {
                return Some(i);
            }
            i += 1;
        }
    }
}

/// How a function's declaration ends.
struct Tail {
    /// Its body's `{` or its `;`.
    end: usize,
    /// What of it belongs in the signature: ` const`, ` -> int`.
    shown: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signatures(text: &str) -> Vec<String> {
        definitions(text).into_iter().map(|d| d.signature).collect()
    }

    fn edges(files: &[(&str, &str)], outside: &[&str]) -> Vec<(String, String)> {
        let files: BTreeMap<&str, &str> = files.iter().copied().collect();
        let all = files.keys().chain(outside).map(|p| p.to_string()).collect();
        uses(&files, &all).into_iter().collect()
    }

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.to_string(), b.to_string())
    }

    #[test]
    fn reads_includes() {
        let source = read(
            r##"
#include "a.h"
  #  include <b/c.h> // why
#include /* odd */ "d.h"
#include CONFIG_H
// #include "no.h"
/*
#include "no.h"
*/
const char *s = "\
#include \"no.h\"";
auto r = R"x(
#include "no.h"
)" )x";
#if 0
#include "no.h"
#if 1
#include "no.h"
#endif
#else
#include "e.h"
#endif
#ifdef WIN32
#include "win\f.h"
#endif
"##,
        );
        let includes: Vec<(&str, bool)> = source
            .includes
            .iter()
            .map(|i| (i.path.as_str(), i.angled))
            .collect();
        assert_eq!(
            includes,
            [
                ("a.h", false),
                ("b/c.h", true),
                ("d.h", false),
                ("e.h", false),
                ("win/f.h", false),
            ]
        );
    }

    #[test]
    fn a_byte_order_mark_hides_nothing() {
        let text = "\u{feff}#include \"a.h\"\r\nint b(void);\r\n";
        assert_eq!(read(text).includes.len(), 1);
        assert_eq!(signatures(text), ["int b(void)"]);
    }

    #[test]
    fn finds_what_each_file_includes() {
        let found = edges(
            &[
                (
                    "src/mail.c",
                    "#include \"mail.h\"\n#include \"util/text.h\"\n#include <string.h>\n#include <stdio.h>\n",
                ),
                ("include/app/mail.h", "#include \"../app/types.h\"\n"),
                ("include/app/types.h", "#pragma once\n"),
                // Users of the header don't use `mail.c`.
                (
                    "src/main.cpp",
                    "#include <app/mail.h>\n#include <vector>\n#include \"main.cpp\"\n",
                ),
                ("src/util/text.h", ""),
                // Not what `<string.h>` means.
                ("src/util/string.h", ""),
                // Only the end of a name.
                ("src/gmail.h", ""),
            ],
            &[],
        );
        assert_eq!(
            found,
            [
                pair("include/app/mail.h", "include/app/types.h"),
                pair("src/mail.c", "include/app/mail.h"),
                pair("src/mail.c", "src/util/text.h"),
                pair("src/main.cpp", "include/app/mail.h"),
            ]
        );
    }

    #[test]
    fn the_nearest_of_two_headers_wins() {
        let found = edges(
            &[
                ("one/src/a.c", "#include \"config.h\"\n"),
                ("one/include/config.h", ""),
                ("two/src/a.c", "#include \"config.h\"\n"),
                ("two/include/config.h", ""),
                // As near as each other: can't tell.
                ("three/a.c", "#include \"config.h\"\n#include <config.h>\n"),
            ],
            &[],
        );
        assert_eq!(
            found,
            [
                pair("one/src/a.c", "one/include/config.h"),
                pair("two/src/a.c", "two/include/config.h"),
            ]
        );
    }

    #[test]
    fn a_header_outside_the_layers_is_no_other_one() {
        let found = edges(
            &[("src/a.c", "#include \"config.h\"\n"), ("lib/config.h", "")],
            &["src/config.h"],
        );
        assert_eq!(found, []);
    }

    #[test]
    fn reads_c_functions() {
        let text = r##"
#ifdef __cplusplus
extern "C" {
#endif
#define CALL(x) void x(void) { x(); }
#define LONG(x) \
    int long_##x(int a) { return a; }
typedef int (*callback)(int, void *);
typedef struct node { int (*visit)(struct node *n); } node;
struct point { int x, y; };
static const int table[] = { SIZE(1), SIZE(2) };
int (*handler)(int) = NULL;
int add(int a, int b);
int
sub(int a,
    int b /* less */)
{
    if (a > b) { return add(a, -b); }
    while (b) { b--; }
    return 0;
}
static inline struct node *node_new(callback visit) { return 0; }
API_EXPORT const char *name(void) __attribute__((pure));
PyAPI_FUNC(int) wrapped(void);
LIST_OF(int) *listed(void);
DWORD WINAPI run(DWORD n);
TEST(suite, name) { helper(1); }
DECLARE_THING(thing);
unsigned long long big(char c) { return c == '\'' || c == '"' ? 1 : 0; }
void variadic(const char *fmt, ...) PRINTF_LIKE(1, 2);
struct point origin(void) { struct point p = {0}; return p; }
enum color { RED = SHIFT(1), BLUE };
#ifdef __cplusplus
}
#endif
"##;
        assert_eq!(
            signatures(text),
            [
                "int add(int a, int b)",
                "int sub(int a, int b)",
                "struct node *node_new(callback visit)",
                "const char *name(void)",
                "PyAPI_FUNC(int) wrapped(void)",
                "LIST_OF(int) *listed(void)",
                "DWORD WINAPI run(DWORD n)",
                "unsigned long long big(char c)",
                "void variadic(const char *fmt, ...)",
                "struct point origin(void)",
            ]
        );
    }

    #[test]
    fn reads_cpp_functions_and_methods() {
        let text = r##"
#pragma once
namespace app::mail { inline namespace v1 {
class Forward;
template <typename T, int N = (3 > 2)>
class EXPORT Box final : public Base<T, int>, private Other {
    Q_OBJECT
    Q_PROPERTY(int size READ size)
public:
    explicit Box(int size = 1'000) : Base<T, int>(size), size_{size} { init(); }
    Box(const Box &) = delete;
    virtual ~Box() noexcept override;
    [[nodiscard]] virtual int size() const = 0;
    static auto make(std::string name = "a, b)") -> std::unique_ptr<Box>;
    bool operator==(const Box &other) const { return true; }
    T operator()(int i) &&;
    explicit operator bool() const;
    friend void swap(Box &a, Box &b);
    template <typename U> requires Small<U> && (sizeof(U) < 8) void put(U &&u);
    struct Item { std::map<int, std::vector<int>> all() { return {}; } int n{f()}; };
    using Fn = void (*)(int);
    std::function<void(int)> callback;
    int bits : 3;
};
template <typename T, int N>
Box<T, N>::~Box() {}
template <typename T, int N>
int Box<T, N>::Item::count(std::vector<T> v) const & { return max<int>(1, 2); }
}}
Mail::Mail(int a) try : a_(a) {} catch (...) { fail(); }
std::string Mail::raw() { return R"x(void fake() { )" )x"; }
app::Lock lock(1);
app::Lock named("n");
auto Mail::size() const -> int { auto f = [](int x) { return x; }; return f(1); }
Vec operator+(const Vec &a, const Vec &b);
template <> void show<int>(int n) {}
decltype(auto) any() { return 1; }
"##;
        assert_eq!(
            signatures(text),
            [
                "Box::Box(int size = 1'000)",
                "Box::Box(const Box &)",
                "int Box::size() const",
                "auto Box::make(std::string name = \"a, b)\") -> std::unique_ptr<Box>",
                "bool Box::operator==(const Box &other) const",
                "T Box::operator()(int i) &&",
                "Box::operator bool() const",
                "void swap(Box &a, Box &b)",
                "void Box::put(U &&u)",
                "std::map<int, std::vector<int>> Box::Item::all()",
                "Box::~Box()",
                "int Box::Item::count(std::vector<T> v) const &",
                "Mail::Mail(int a)",
                "std::string Mail::raw()",
                "auto Mail::size() const -> int",
                "Vec operator+(const Vec &a, const Vec &b)",
                "void show(int n)",
                "decltype(auto) any()",
            ]
        );
        let defs = definitions(text);
        // A constructor is called by its type's name.
        assert_eq!(defs[0].name, "Box");
        for d in &defs {
            assert!(text[d.start..].starts_with(&d.text));
            let name = d.name.trim_start_matches('~');
            let name = name.split([' ', '=', '+', '(']).next().unwrap();
            assert!(text[d.name_at..].starts_with(name), "{}", d.signature);
        }
    }

    #[test]
    fn a_prototype_gives_way_to_its_definition() {
        let text = "static int a(int);\nint b(void);\nvoid a(int x, int y);\nvoid a(const B);\nstatic int a(int x) { return x; }\n";
        assert_eq!(
            signatures(text),
            [
                "int b(void)",
                "void a(int x, int y)",
                "void a(const B)",
                "int a(int x)",
            ]
        );
    }

    #[test]
    fn conditionals_keep_the_braces_even() {
        let text = r##"
#ifdef A
int one(int a) {
#else
int one(long a) {
#endif
    return 1;
}
#ifdef B
void two(void) {}
#else
void three(void) {}
#endif
#if 0
don't read( {
#endif
void four(void) {
#ifdef C
    if (x) {
#else
    if (y) {
#endif
    }
}
void five(void);
"##;
        assert_eq!(
            signatures(text),
            [
                "int one(int a)",
                "void two(void)",
                "void three(void)",
                "void four(void)",
                "void five(void)",
            ]
        );
    }

    #[test]
    fn odd_input_is_fine() {
        let text = "#include \"é.h\"\n#if A\ntemplate <class T> class Ünï : B<T> { Ünï(int a = '\\'') : a{1} {} ~Ünï(); };\n#else\nint é::ñ(char *s = \"ü\") const -> int { /* ß */ return R\"x(ö)x\"; }\n#endif\nbool operator==(A a) = delete;\r\n\\\r\n@end friend extern \"C\" { }";
        for (at, _) in text.char_indices() {
            for piece in [&text[..at], &text[at..]] {
                let source = read(piece);
                assert_eq!(source.code.len(), piece.len());
                assert_eq!(source.shown.len(), piece.len());
                definitions(piece);
            }
        }
        for text in [
            "",
            "}",
            "(",
            ")",
            "<",
            ">",
            "::",
            "::(",
            "~(",
            ">(",
            "operator",
            "operator(",
            "a::operator(",
            "template",
            "template<",
            "class",
            "class A :",
            "class A<",
            "f(",
            "int f()",
            "int f() ->",
            "int f() = ",
            "A::A() :",
            "#",
            "#endif",
            "#else",
            "#include",
            "#include \"",
            "#include <>",
            "R\"(",
            "R\"",
            "'\\",
            "\"\\",
            "/*",
            "/*/",
            "requires",
            "namespace",
            "extern",
            "@",
        ] {
            assert_eq!(read(text).code.len(), text.len());
            definitions(text);
            edges(&[("a.c", text), ("b.h", "")], &[]);
        }
    }
}
