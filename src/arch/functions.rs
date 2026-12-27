//! The functions a module defines and the ones the review changes: each
//! one's name, parameters and return type, read with the same lexing as the
//! imports. A function is changed when its text differs between the two
//! ends, matched by name (and the type it's in). Another module calls it
//! when its code names it.

use std::collections::{BTreeSet, HashMap};

use super::lex::{self, Syntax, Token};
use super::{ModuleStatus, c, csharp, ecma, fsharp, go, jvm, lua, python, ruby, rust, swift};

/// A function the review adds, removes or changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    /// Its name as code calls it: `send`.
    pub name: String,
    /// What it's declared as: `Mail::send(to: &str) -> Result<()>`.
    pub signature: String,
    /// `Added`, `Removed` or `Changed`.
    pub status: ModuleStatus,
    /// The modules that call it, by index.
    pub used_by: Vec<usize>,
    /// How `used_by` was found.
    pub callers: Callers,
    /// Where its name is at the end of the review, to ask a language server
    /// for its references; `None` for one the review removes.
    pub at: Option<NameAt>,
    /// The lines it's on at the start and the end of the review, 1-based
    /// and inclusive: only the start for a removed one, only the end for a
    /// new one.
    pub old_lines: Option<(u32, u32)>,
    pub new_lines: Option<(u32, u32)>,
}

/// Where a function's name is in its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameAt {
    /// 0-based.
    pub line: u32,
    /// A byte into the line.
    pub column: usize,
    /// The line, to tell whether the file on disk still has it there.
    pub text: String,
}

impl NameAt {
    pub(super) fn find(text: &str, offset: usize) -> NameAt {
        let start = text[..offset].rfind('\n').map_or(0, |p| p + 1);
        let end = text[offset..].find('\n').map_or(text.len(), |p| offset + p);
        NameAt {
            line: text[..start].matches('\n').count() as u32,
            column: offset - start,
            text: text[start..end].trim_end_matches('\r').to_string(),
        }
    }
}

/// How a function's callers were found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Callers {
    /// By name: the modules using its module whose code names it. With
    /// why the language server didn't say, when it was asked.
    ByName(Option<String>),
    /// By name while the language server, named, is asked.
    Asking(String),
    /// What the language server, named, found references in.
    Resolved(String),
}

impl Callers {
    /// In a few words, for after "called by".
    pub fn describe(&self) -> String {
        match self {
            Callers::ByName(None) => "by name".to_string(),
            Callers::ByName(Some(why)) => format!("by name; {why}"),
            Callers::Asking(server) => format!("by name, asking {server}…"),
            Callers::Resolved(server) => format!("per {server}"),
        }
    }
}

/// A function as written at one end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Def {
    pub name: String,
    /// The name with the type it's in, to tell `A::new` from `B::new`.
    pub qualified: String,
    pub signature: String,
    /// Its whole text, to tell whether it changed.
    pub text: String,
    /// Where its name is, as a byte offset, for asking a language server
    /// about it.
    pub name_at: usize,
    /// Where its text starts, as a byte offset.
    pub start: usize,
}

impl Def {
    /// The lines it's on, 1-based and inclusive, in `file`, the text it was
    /// read from.
    pub fn lines(&self, file: &str) -> (u32, u32) {
        let line = |offset: usize| file[..offset.min(file.len())].matches('\n').count() as u32 + 1;
        (line(self.start), line(self.start + self.text.len()))
    }
}

fn syntax(lang: &str) -> Option<&'static Syntax> {
    Some(match lang {
        "rust" => &rust::SYNTAX,
        "ecma" => &ecma::SYNTAX,
        "python" => &python::SYNTAX,
        "fsharp" => &fsharp::SYNTAX,
        "swift" => &swift::SYNTAX,
        "lua" => &lua::SYNTAX,
        "go" => &go::SYNTAX,
        "c" => &c::SYNTAX,
        _ => return None,
    })
}

/// The functions `text` defines, in order, leaving out ones nested inside
/// another function.
pub(super) fn definitions(lang: &str, text: &str) -> Vec<Def> {
    match lang {
        "rust" => rust_defs(text),
        "ecma" => ecma_defs(text),
        "python" => python_defs(text),
        "fsharp" => fsharp_defs(text),
        "swift" => swift_defs(text),
        "lua" => lua::definitions(text),
        "go" => go::definitions(text),
        "java" | "kotlin" => jvm::definitions(text, lang == "kotlin"),
        "csharp" => csharp::definitions(text),
        "ruby" => ruby::definitions(text),
        "c" => c::definitions(text),
        _ => Vec::new(),
    }
}

/// A function the review touches, as it was and as it is.
#[derive(Debug, Clone)]
pub(super) struct Change {
    pub old: Option<Def>,
    pub new: Option<Def>,
    pub status: ModuleStatus,
}

impl Change {
    /// As it is, or as it was for one the review removes.
    pub fn def(&self) -> &Def {
        self.new
            .as_ref()
            .or(self.old.as_ref())
            .expect("one end or the other")
    }
}

/// What the review does to the functions of a file: the ones it adds or
/// changes, in the order they're in at the end, then the ones it removes.
pub(super) fn compare(lang: &str, before: Option<&str>, after: Option<&str>) -> Vec<Change> {
    let keyed = |text: Option<&str>| -> Vec<(String, Def)> {
        let mut seen: HashMap<String, usize> = HashMap::new();
        definitions(lang, text.unwrap_or(""))
            .into_iter()
            .map(|d| {
                let n = seen.entry(d.qualified.clone()).or_default();
                *n += 1;
                (format!("{}#{n}", d.qualified), d)
            })
            .collect()
    };
    let old = keyed(before);
    let new = keyed(after);
    let old_by_key: HashMap<&str, &Def> = old.iter().map(|(k, d)| (k.as_str(), d)).collect();
    let new_keys: BTreeSet<&str> = new.iter().map(|(k, _)| k.as_str()).collect();
    let mut out = Vec::new();
    for (key, def) in &new {
        let (old, status) = match old_by_key.get(key.as_str()) {
            None => (None, ModuleStatus::Added),
            Some(was) if was.text != def.text => (Some((*was).clone()), ModuleStatus::Changed),
            Some(_) => continue,
        };
        out.push(Change {
            old,
            new: Some(def.clone()),
            status,
        });
    }
    for (key, def) in &old {
        if !new_keys.contains(key.as_str()) {
            out.push(Change {
                old: Some(def.clone()),
                new: None,
                status: ModuleStatus::Removed,
            });
        }
    }
    out
}

/// Every name `text` mentions in code, for finding who calls what.
pub(super) fn idents(lang: &str, text: &str) -> BTreeSet<String> {
    if matches!(lang, "java" | "kotlin") {
        return jvm::idents(text, lang == "kotlin");
    }
    if lang == "csharp" {
        // It blanks its own strings.
        return csharp::idents(text);
    }
    if lang == "ruby" {
        return ruby::idents(text);
    }
    let Some(syntax) = syntax(lang) else {
        return BTreeSet::new();
    };
    let code = lex::strip(text, syntax, false);
    lex::tokens(&code, b"")
        .into_iter()
        .filter_map(|t| match t {
            Token::Ident(name) => Some(name.to_string()),
            _ => None,
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Ident,
    Punct(char),
}

/// A token, with where it is in the code.
#[derive(Debug, Clone, Copy)]
pub(super) struct Tok {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

/// Splits code (stripped of comments and strings) into identifiers and
/// punctuation, keeping their offsets, which are the same in the original.
fn scan(code: &str) -> Vec<Tok> {
    let bytes = code.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
        } else if lex::is_ident_byte(b) {
            let start = i;
            while i < bytes.len() && lex::is_ident_byte(bytes[i]) {
                i += 1;
            }
            out.push(Tok {
                start,
                end: i,
                kind: Kind::Ident,
            });
        } else {
            let c = code[i..].chars().next().unwrap_or(' ');
            out.push(Tok {
                start: i,
                end: i + c.len_utf8(),
                kind: Kind::Punct(c),
            });
            i += c.len_utf8();
        }
    }
    out
}

/// Code and its tokens, with the questions every language asks of them.
pub(super) struct Code<'a> {
    pub code: &'a str,
    pub toks: Vec<Tok>,
}

impl<'a> Code<'a> {
    pub fn new(code: &'a str) -> Self {
        Code {
            code,
            toks: scan(code),
        }
    }

    /// Where `name` first is as an identifier from token `from`: a
    /// definition's name, after its keywords.
    pub fn find(&self, from: usize, name: &str) -> usize {
        (from..self.toks.len())
            .find(|&i| self.ident(i) == Some(name))
            .map_or(self.toks.get(from).map_or(0, |t| t.start), |i| {
                self.toks[i].start
            })
    }

    pub fn ident(&self, i: usize) -> Option<&'a str> {
        let t = self.toks.get(i)?;
        (t.kind == Kind::Ident).then(|| &self.code[t.start..t.end])
    }

    pub fn is(&self, i: usize, c: char) -> bool {
        self.toks.get(i).is_some_and(|t| t.kind == Kind::Punct(c))
    }

    /// Whether `i` and `i + 1` are `a` and `b` with nothing between them,
    /// like `->`.
    pub fn pair(&self, i: usize, a: char, b: char) -> bool {
        self.is(i, a) && self.is(i + 1, b) && self.toks[i].end == self.toks[i + 1].start
    }

    /// The token that closes the bracket opening at `i`.
    pub fn matching(&self, i: usize) -> Option<usize> {
        let open = match self.toks.get(i)?.kind {
            Kind::Punct(c) => c,
            Kind::Ident => return None,
        };
        let close = match open {
            '(' => ')',
            '[' => ']',
            '{' => '}',
            '<' => '>',
            _ => return None,
        };
        let mut depth = 0;
        for j in i..self.toks.len() {
            match self.toks[j].kind {
                // `->` and `=>` inside angles don't close them.
                Kind::Punct('>')
                    if open == '<'
                        && j > 0
                        && (self.pair(j - 1, '-', '>') || self.pair(j - 1, '=', '>')) => {}
                Kind::Punct(c) if c == open => depth += 1,
                Kind::Punct(c) if c == close => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(j);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// The text between two tokens, on one line with single spaces.
    pub fn between(&self, from: usize, to: usize) -> String {
        let start = self.toks[from].end;
        let end = self.toks.get(to).map_or(self.code.len(), |t| t.start);
        tidy(self.code.get(start..end).unwrap_or(""))
    }

    /// From `i`, the first token at bracket depth 0 that `stop` accepts.
    /// Angles count as brackets when `angles`.
    pub fn until(
        &self,
        mut i: usize,
        angles: bool,
        stop: impl Fn(&Self, usize) -> bool,
    ) -> Option<usize> {
        let mut depth = 0i32;
        while i < self.toks.len() {
            if depth == 0 && stop(self, i) {
                return Some(i);
            }
            match self.toks[i].kind {
                Kind::Punct('(' | '[' | '{') => depth += 1,
                Kind::Punct('<') if angles => depth += 1,
                Kind::Punct(')' | ']' | '}') => {
                    depth -= 1;
                    if depth < 0 {
                        return None;
                    }
                }
                Kind::Punct('>')
                    if angles
                        && !(i > 0
                            && (self.pair(i - 1, '-', '>') || self.pair(i - 1, '=', '>'))) =>
                {
                    depth -= 1
                }
                _ => {}
            }
            i += 1;
        }
        None
    }
}

/// White space squeezed to single spaces, without the ones just inside
/// brackets or before commas, and without a trailing comma.
fn tidy(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = joined
        .replace("( ", "(")
        .replace(" )", ")")
        .replace(" ,", ",")
        .replace("< ", "<")
        .replace(" >", ">");
    if out.ends_with(',') {
        out.pop();
    }
    out
}

fn rust_defs(text: &str) -> Vec<Def> {
    let stripped = lex::strip(text, &rust::SYNTAX, false);
    let c = Code::new(&stripped);
    let mut defs = Vec::new();
    // The `impl` and `trait` blocks around, with where each ends.
    let mut owners: Vec<(usize, String)> = Vec::new();
    // Whether the item coming up is a test, which isn't part of the
    // module's code.
    let mut test = false;
    let mut i = 0;
    while i < c.toks.len() {
        let start = c.toks[i].start;
        while owners.last().is_some_and(|(end, _)| start >= *end) {
            owners.pop();
        }
        if c.is(i, '#')
            && c.is(i + 1, '[')
            && let Some(close) = c.matching(i + 1)
        {
            let attribute = c.between(i + 1, close).replace(' ', "");
            test |= attribute == "test"
                || attribute.ends_with("::test")
                || attribute.starts_with("cfg(test")
                || attribute.contains("::test(");
            i = close + 1;
            continue;
        }
        if test {
            // Past the item the attributes are on: to its block's end, or
            // its `;`.
            test = false;
            if let Some(stop) = c.until(i, true, |c, k| c.is(k, '{') || c.is(k, ';')) {
                i = if c.is(stop, '{') {
                    c.matching(stop).unwrap_or(stop)
                } else {
                    stop
                } + 1;
                continue;
            }
        }
        match c.ident(i) {
            Some("impl" | "trait") => {
                if let Some((name, open)) = rust_owner(&c, i)
                    && let Some(close) = c.matching(open)
                {
                    owners.push((c.toks[close].end, name));
                    i = open + 1;
                    continue;
                }
            }
            Some("fn") if c.ident(i + 1).is_some() => {
                if let Some((def, end)) =
                    rust_fn(&c, i, owners.last().map(|(_, o)| o.as_str()), text)
                {
                    defs.push(def);
                    i = end + 1;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    defs
}

/// The type an `impl` or `trait` at `i` is for, and its opening brace.
fn rust_owner(c: &Code, i: usize) -> Option<(String, usize)> {
    let open = c.until(i + 1, true, |c, j| c.is(j, '{') || c.is(j, ';'))?;
    if !c.is(open, '{') {
        return None;
    }
    if c.ident(i) == Some("trait") {
        return Some((c.ident(i + 1)?.to_string(), open));
    }
    let mut j = i + 1;
    if c.is(j, '<') {
        j = c.matching(j)? + 1;
    }
    // After `for` when it's there: `impl Display for Foo`.
    let mut depth = 0;
    let mut k = j;
    while k < open {
        match c.toks[k].kind {
            Kind::Punct('<' | '(') => depth += 1,
            Kind::Punct('>' | ')') => depth -= 1,
            _ if depth == 0 && c.ident(k) == Some("for") => j = k + 1,
            _ => {}
        }
        k += 1;
    }
    let mut name = None;
    let mut depth = 0;
    for k in j..open {
        match c.toks[k].kind {
            Kind::Punct('<' | '(') => depth += 1,
            Kind::Punct('>' | ')') => depth -= 1,
            Kind::Ident if depth == 0 => match c.ident(k) {
                Some("where") => break,
                Some("dyn" | "mut" | "unsafe" | "const") => {}
                Some(id) => name = Some(id),
                None => {}
            },
            _ => {}
        }
    }
    Some((name?.to_string(), open))
}

/// The `fn` at `i`, and the token it ends on.
fn rust_fn(c: &Code, i: usize, owner: Option<&str>, text: &str) -> Option<(Def, usize)> {
    let name = c.ident(i + 1)?;
    let mut j = i + 2;
    if c.is(j, '<') {
        j = c.matching(j)? + 1;
    }
    if !c.is(j, '(') {
        return None;
    }
    let close = c.matching(j)?;
    let params = c.between(j, close);
    let after = close + 1;
    let ends = |c: &Code, k: usize| c.is(k, '{') || c.is(k, ';') || c.ident(k) == Some("where");
    let (returns, mut k) = if c.pair(after, '-', '>') {
        let stop = c.until(after + 2, true, ends)?;
        (Some(c.between(after + 1, stop)), stop)
    } else {
        (None, after)
    };
    if c.ident(k) == Some("where") {
        k = c.until(k, true, |c, k| c.is(k, '{') || c.is(k, ';'))?;
    }
    let end = if c.is(k, '{') { c.matching(k)? } else { k };
    let qualified = owner.map_or(name.to_string(), |o| format!("{o}::{name}"));
    let signature = match returns {
        Some(r) => format!("{qualified}({params}) -> {r}"),
        None => format!("{qualified}({params})"),
    };
    let def = Def {
        name: name.to_string(),
        qualified,
        signature,
        text: text[c.toks[i].start..c.toks[end].end].to_string(),
        name_at: c.toks[i + 1].start,
        start: c.toks[i].start,
    };
    Some((def, end))
}

const ECMA_KEYWORDS: &[&str] = &[
    "if",
    "for",
    "while",
    "switch",
    "catch",
    "return",
    "function",
    "new",
    "typeof",
    "await",
    "super",
    "with",
    "do",
    "else",
    "throw",
    "delete",
    "void",
    "in",
    "of",
    "instanceof",
    "yield",
];

const ECMA_MODIFIERS: &[&str] = &[
    "static",
    "async",
    "get",
    "set",
    "public",
    "private",
    "protected",
    "readonly",
    "override",
    "abstract",
    "declare",
    "export",
    "default",
];

fn ecma_defs(text: &str) -> Vec<Def> {
    let stripped = lex::strip(text, &ecma::SYNTAX, false);
    let c = Code::new(&stripped);
    let mut defs = Vec::new();
    // The classes around: each one's name, closing brace and the depth of
    // its body.
    let mut classes: Vec<(String, usize, i32)> = Vec::new();
    let mut depth = 0i32;
    let mut i = 0;
    while i < c.toks.len() {
        while classes.last().is_some_and(|(_, close, _)| i > *close) {
            classes.pop();
        }
        let owner = classes.last().map(|(n, _, _)| n.as_str());
        let in_class = classes.last().is_some_and(|(_, _, d)| *d == depth);
        let found = match c.ident(i) {
            Some("class") => {
                let name = c.ident(i + 1).unwrap_or("class").to_string();
                if let Some(open) = c.until(i + 1, true, |c, k| c.is(k, '{'))
                    && let Some(close) = c.matching(open)
                {
                    classes.push((name, close, depth + 1));
                }
                None
            }
            Some("function") => {
                let at = if c.is(i + 1, '*') { i + 2 } else { i + 1 };
                c.ident(at)
                    .and_then(|name| ecma_fn(&c, i, name, at + 1, None, text, false))
            }
            Some("const" | "let" | "var") if !in_class => c
                .ident(i + 1)
                .and_then(|name| ecma_binding(&c, i, name, i + 2, None, text)),
            // `get` and `set` are names too, before a `(`.
            Some(name)
                if in_class
                    && !ECMA_KEYWORDS.contains(&name)
                    && !(ECMA_MODIFIERS.contains(&name) && !c.is(i + 1, '(')) =>
            {
                let starts = i == 0
                    || matches!(c.toks[i - 1].kind, Kind::Punct('{' | '}' | ';' | ')' | '*'))
                    || c.ident(i - 1).is_some_and(|p| ECMA_MODIFIERS.contains(&p));
                if !starts {
                    None
                } else if c.is(i + 1, '(') || c.is(i + 1, '<') {
                    ecma_fn(&c, i, name, i + 1, owner, text, false)
                } else {
                    ecma_binding(&c, i, name, i + 1, owner, text)
                }
            }
            _ => None,
        };
        if let Some((def, end)) = found {
            defs.push(def);
            i = end + 1;
            continue;
        }
        match c.toks[i].kind {
            Kind::Punct('{') => depth += 1,
            Kind::Punct('}') => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    defs
}

/// `name = (…) => …` or `name = function (…) {…}` from `at`, just past the
/// name: a function only when what's assigned is one.
fn ecma_binding<'a>(
    c: &Code<'a>,
    start: usize,
    name: &str,
    at: usize,
    owner: Option<&str>,
    text: &str,
) -> Option<(Def, usize)> {
    // Past a type annotation, to the `=`.
    let eq = c.until(at, true, |c, k| {
        c.is(k, '=') && !c.is(k + 1, '>') && !c.is(k + 1, '=') || c.is(k, ';')
    })?;
    if !c.is(eq, '=') || eq > at + 40 {
        return None;
    }
    let mut j = eq + 1;
    if c.ident(j) == Some("async") {
        j += 1;
    }
    match c.ident(j) {
        Some("function") => {
            let at = if c.is(j + 1, '*') { j + 2 } else { j + 1 };
            let at = if c.ident(at).is_some() { at + 1 } else { at };
            return ecma_fn(c, start, name, at, owner, text, false);
        }
        Some(param) if c.pair(j + 1, '=', '>') => {
            let end = ecma_body(c, j + 3)?;
            return Some((
                ecma_def(c, start, end, name, owner, param.to_string(), None, text),
                end,
            ));
        }
        _ => {}
    }
    if c.is(j, '(') || c.is(j, '<') {
        return ecma_fn(c, start, name, j, owner, text, true);
    }
    None
}

/// A function whose generics or parameters start at `at`; an arrow one
/// when `arrow`.
fn ecma_fn(
    c: &Code,
    start: usize,
    name: &str,
    mut at: usize,
    owner: Option<&str>,
    text: &str,
    arrow: bool,
) -> Option<(Def, usize)> {
    if c.is(at, '<') {
        at = c.matching(at)? + 1;
    }
    if !c.is(at, '(') {
        return None;
    }
    let close = c.matching(at)?;
    let params = c.between(at, close);
    let mut k = close + 1;
    let mut returns = None;
    if c.is(k, ':') {
        let stop = if c.is(k + 1, '{') {
            c.matching(k + 1)? + 1
        } else {
            c.until(k + 1, true, |c, j| {
                c.is(j, '{') || c.is(j, ';') || (arrow && c.pair(j, '=', '>'))
            })?
        };
        returns = Some(c.between(k, stop));
        k = stop;
    }
    let end = if arrow {
        if !c.pair(k, '=', '>') {
            return None;
        }
        ecma_body(c, k + 2)?
    } else if c.is(k, '{') {
        c.matching(k)?
    } else if c.is(k, ';') {
        k
    } else {
        return None;
    };
    Some((
        ecma_def(c, start, end, name, owner, params, returns, text),
        end,
    ))
}

/// An arrow function's body from `at`: a block, or an expression up to a
/// `;`, the end of its line or what closes around it.
fn ecma_body(c: &Code, at: usize) -> Option<usize> {
    if c.is(at, '{') {
        return c.matching(at);
    }
    let from = c.toks.get(at)?.start;
    let mut last = at;
    let mut depth = 0i32;
    let mut k = at;
    while k < c.toks.len() {
        match c.toks[k].kind {
            Kind::Punct('(' | '[' | '{') => depth += 1,
            Kind::Punct(')' | ']' | '}') => {
                depth -= 1;
                if depth < 0 {
                    break;
                }
            }
            Kind::Punct(';' | ',') if depth == 0 => break,
            _ if depth == 0 && k > at && c.code[from..c.toks[k].start].contains('\n') => break,
            _ => {}
        }
        last = k;
        k += 1;
    }
    Some(last)
}

#[allow(clippy::too_many_arguments)]
fn ecma_def(
    c: &Code,
    start: usize,
    end: usize,
    name: &str,
    owner: Option<&str>,
    params: String,
    returns: Option<String>,
    text: &str,
) -> Def {
    let qualified = owner.map_or(name.to_string(), |o| format!("{o}.{name}"));
    let signature = match returns {
        Some(r) => format!("{qualified}({params}): {r}"),
        None => format!("{qualified}({params})"),
    };
    Def {
        name: name.to_string(),
        qualified,
        signature,
        text: text[c.toks[start].start..c.toks[end].end].to_string(),
        name_at: c.find(start, name),
        start: c.toks[start].start,
    }
}

/// The tokens that start a statement in an indented language: the first
/// on their line, outside brackets, with their indentation.
pub(super) fn statements(c: &Code) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut last_line = usize::MAX;
    let mut line = 0;
    let mut scanned = 0;
    for (i, t) in c.toks.iter().enumerate() {
        line += c.code[scanned..t.start].matches('\n').count();
        scanned = t.start;
        if line != last_line && depth <= 0 {
            let line_start = c.code[..t.start].rfind('\n').map_or(0, |p| p + 1);
            out.push((i, t.start - line_start));
        }
        last_line = line;
        match t.kind {
            Kind::Punct('(' | '[' | '{') => depth += 1,
            Kind::Punct(')' | ']' | '}') => depth -= 1,
            _ => {}
        }
    }
    out
}

/// Where the block of the statement at `s` ends: at the next statement no
/// deeper than it, as a byte offset.
pub(super) fn block_end(c: &Code, stmts: &[(usize, usize)], s: usize) -> usize {
    let indent = stmts[s].1;
    stmts[s + 1..]
        .iter()
        .find(|(_, i)| *i <= indent)
        .map_or(c.code.len(), |(t, _)| {
            c.code[..c.toks[*t].start].rfind('\n').unwrap_or(0)
        })
}

fn python_defs(text: &str) -> Vec<Def> {
    let stripped = lex::strip(text, &python::SYNTAX, false);
    let c = Code::new(&stripped);
    let stmts = statements(&c);
    let mut defs = Vec::new();
    let mut classes: Vec<(usize, String)> = Vec::new();
    let mut inside: Option<usize> = None;
    for (s, &(i, indent)) in stmts.iter().enumerate() {
        if inside.is_some_and(|d| indent > d) {
            continue;
        }
        inside = None;
        while classes.last().is_some_and(|(d, _)| *d >= indent) {
            classes.pop();
        }
        let at = if c.ident(i) == Some("async") {
            i + 1
        } else {
            i
        };
        match c.ident(at) {
            Some("class") => {
                if let Some(name) = c.ident(at + 1) {
                    classes.push((indent, name.to_string()));
                }
            }
            Some("def") => {
                inside = Some(indent);
                let Some(name) = c.ident(at + 1) else {
                    continue;
                };
                if !c.is(at + 2, '(') {
                    continue;
                }
                let Some(close) = c.matching(at + 2) else {
                    continue;
                };
                let params = c.between(at + 2, close);
                let returns = if c.pair(close + 1, '-', '>') {
                    c.until(close + 3, false, |c, k| c.is(k, ':'))
                        .map(|stop| c.between(close + 2, stop))
                } else {
                    None
                };
                let qualified = match classes.last() {
                    Some((_, class)) => format!("{class}.{name}"),
                    None => name.to_string(),
                };
                let signature = match returns {
                    Some(r) => format!("{qualified}({params}) -> {r}"),
                    None => format!("{qualified}({params})"),
                };
                let end = block_end(&c, &stmts, s).max(c.toks[close].end);
                defs.push(Def {
                    name: name.to_string(),
                    qualified,
                    signature,
                    text: text[c.toks[i].start..end].trim_end().to_string(),
                    name_at: c.toks[at + 1].start,
                    start: c.toks[i].start,
                });
            }
            _ => {}
        }
    }
    defs
}

const FSHARP_MODIFIERS: &[&str] = &[
    "rec", "inline", "private", "public", "internal", "mutable", "static", "override", "default",
    "member", "abstract",
];

fn fsharp_defs(text: &str) -> Vec<Def> {
    let stripped = lex::strip(text, &fsharp::SYNTAX, false);
    let c = Code::new(&stripped);
    let stmts = statements(&c);
    let mut defs = Vec::new();
    let mut types: Vec<(usize, String)> = Vec::new();
    let mut inside: Option<usize> = None;
    // Whether an `and` continues a `type` rather than a `let rec`.
    let mut in_types = false;
    for (s, &(first, indent)) in stmts.iter().enumerate() {
        if inside.is_some_and(|d| indent > d) {
            continue;
        }
        inside = None;
        while types.last().is_some_and(|(d, _)| *d >= indent) {
            types.pop();
        }
        // Past attributes: `[<Fact>] let …`.
        let mut i = first;
        while c.pair(i, '[', '<') {
            match c.matching(i) {
                Some(close) => i = close + 1,
                None => break,
            }
        }
        if stmts.get(s + 1).is_some_and(|(next, _)| i >= *next) {
            // Attributes on a line of their own.
            continue;
        }
        let keyword = c.ident(i);
        let is_type = keyword == Some("type") || (keyword == Some("and") && in_types);
        if is_type {
            in_types = true;
            if let Some(name) = c.ident(i + 1) {
                types.push((indent, name.to_string()));
            }
            continue;
        }
        let member = matches!(
            keyword,
            Some("member" | "override" | "default" | "abstract" | "static")
        );
        if keyword == Some("let") {
            in_types = false;
        }
        if !member && !matches!(keyword, Some("let" | "and")) {
            continue;
        }
        inside = Some(indent);
        let mut j = i + 1;
        while c.ident(j).is_some_and(|m| FSHARP_MODIFIERS.contains(&m)) {
            j += 1;
        }
        // `this.Name` for a member.
        if member && c.ident(j).is_some() && c.is(j + 1, '.') {
            j += 2;
        }
        let Some(name) = c.ident(j).filter(|n| *n != "val") else {
            continue;
        };
        let mut at = j + 1;
        if c.is(at, '<') {
            match c.matching(at) {
                Some(close) => at = close + 1,
                None => continue,
            }
        }
        let abstract_ = keyword == Some("abstract");
        let Some(sep) = c.until(at, false, |c, k| c.is(k, '=') || c.is(k, ':')) else {
            continue;
        };
        let params = if sep > at {
            c.between(at - 1, sep)
        } else {
            String::new()
        };
        if params.is_empty() && !abstract_ {
            // A value, not a function.
            continue;
        }
        let returns = if c.is(sep, ':') {
            if abstract_ {
                Some(c.between(sep, stmts.get(s + 1).map_or(c.toks.len(), |(t, _)| *t)))
            } else {
                c.until(sep + 1, false, |c, k| c.is(k, '='))
                    .map(|stop| c.between(sep, stop))
            }
        } else {
            None
        };
        let qualified = match types.last() {
            Some((_, t)) => format!("{t}.{name}"),
            None => name.to_string(),
        };
        let mut signature = qualified.clone();
        if !params.is_empty() {
            signature = format!("{signature} {params}");
        }
        if let Some(r) = returns {
            signature = format!("{signature} : {r}");
        }
        let end = block_end(&c, &stmts, s).max(c.toks[sep].end);
        defs.push(Def {
            name: name.to_string(),
            qualified,
            signature,
            text: text[c.toks[first].start..end].trim_end().to_string(),
            name_at: c.toks[j].start,
            start: c.toks[first].start,
        });
    }
    defs
}

/// Swift's functions, initializers and computed properties (a SwiftUI
/// view's `body`), with the type or extension they're in.
fn swift_defs(text: &str) -> Vec<Def> {
    let stripped = lex::strip(text, &swift::SYNTAX, false);
    let c = Code::new(&stripped);
    let mut defs = Vec::new();
    // The types around, with the token each ends on.
    let mut owners: Vec<(usize, String)> = Vec::new();
    let mut i = 0;
    while i < c.toks.len() {
        while owners.last().is_some_and(|(close, _)| i > *close) {
            owners.pop();
        }
        // `.init(…)` and the like are uses.
        let word = c.ident(i).filter(|_| i == 0 || !c.is(i - 1, '.'));
        let owner = owners.last().map(|(_, name)| name.as_str());
        let found = match word {
            Some(word) if swift::starts_type(word, c.ident(i + 1)) => {
                let mut name = c.ident(i + 1).unwrap_or_default().to_string();
                let mut j = i + 2;
                while c.is(j, '.')
                    && let Some(part) = c.ident(j + 1)
                {
                    name = format!("{name}.{part}");
                    j += 2;
                }
                if let Some(open) = c.until(j, false, |c, k| c.is(k, '{'))
                    && let Some(close) = c.matching(open)
                {
                    let full = owner.map_or(name.clone(), |o| format!("{o}.{name}"));
                    owners.push((close, full));
                    i = open + 1;
                    continue;
                }
                None
            }
            Some("func" | "init") => swift_fn(&c, i, owner, text),
            Some("var") => swift_property(&c, i, owner, text),
            _ => None,
        };
        match found {
            Some((def, end)) => {
                defs.push(def);
                i = end + 1;
            }
            None => i += 1,
        }
    }
    defs
}

/// Whether the token at `k` starts a statement: the first on its line, with
/// nothing before it that carries on.
fn swift_statement(c: &Code, k: usize) -> bool {
    let (Some(before), Some(at)) = (c.toks.get(k.wrapping_sub(1)), c.toks.get(k)) else {
        return false;
    };
    c.code[before.end..at.start].contains('\n')
        && !matches!(before.kind, Kind::Punct(',' | ':' | '=' | '&' | '.'))
        && !matches!(at.kind, Kind::Punct(',' | ':' | '=' | '&' | '.'))
        && !(k > 1 && c.pair(k - 2, '-', '>'))
}

/// Where a declaration's head ends, from `k`: at its body's `{`, a `;`, the
/// `}` around it or the next statement. The end of the file if none is there.
fn swift_head_end(c: &Code, k: usize, stop: impl Fn(&Code, usize) -> bool) -> usize {
    c.until(k, true, |c, j| {
        c.is(j, '{') || c.is(j, ';') || c.is(j, '}') || stop(c, j) || swift_statement(c, j)
    })
    .unwrap_or(c.toks.len())
}

/// The `func` or `init` at `i`, and the token it ends on.
fn swift_fn(c: &Code, i: usize, owner: Option<&str>, text: &str) -> Option<(Def, usize)> {
    let is_init = c.ident(i) == Some("init");
    // `init?(…)`, `init!(…)`, and names like `` `default` ``.
    let (name, name_at, mut j) = if is_init {
        let mark = c.is(i + 1, '?') || c.is(i + 1, '!');
        ("init", i, i + 1 + usize::from(mark))
    } else if c.is(i + 1, '`') {
        (c.ident(i + 2)?, i + 2, i + 4)
    } else {
        (c.ident(i + 1)?, i + 1, i + 2)
    };
    if c.is(j, '<') {
        j = c.matching(j)? + 1;
    }
    if !c.is(j, '(') {
        return None;
    }
    let close = c.matching(j)?;
    let params = c.between(j, close);
    let is_where = |c: &Code, k: usize| c.ident(k) == Some("where");
    // Past `async` and `throws(…)`, to `->` if it's there.
    let mut k = close + 1;
    while matches!(
        c.ident(k),
        Some("async" | "reasync" | "throws" | "rethrows")
    ) {
        k += 1;
        if c.is(k, '(') {
            k = c.matching(k)? + 1;
        }
    }
    let mut returns = None;
    if c.pair(k, '-', '>') {
        let stop = swift_head_end(c, k + 2, is_where);
        returns = Some(c.between(k + 1, stop));
        k = stop;
    }
    if is_where(c, k) {
        k = swift_head_end(c, k + 1, |_, _| false);
    }
    // Without a body it's a protocol's requirement.
    let end = if c.is(k, '{') { c.matching(k)? } else { k - 1 };
    let qualified = owner.map_or(name.to_string(), |o| format!("{o}.{name}"));
    let signature = match returns {
        Some(r) => format!("{qualified}({params}) -> {r}"),
        None => format!("{qualified}({params})"),
    };
    // An initializer is called by its type's name.
    let called = match owner {
        Some(o) if is_init => o.rsplit('.').next().unwrap_or(o),
        _ => name,
    };
    Some((
        Def {
            name: called.to_string(),
            qualified,
            signature,
            text: text[c.toks[i].start..c.toks[end].end].to_string(),
            name_at: c.toks[name_at].start,
            start: c.toks[i].start,
        },
        end,
    ))
}

/// The `var name: Type {…}` at `i`, and the token it ends on; `None` for a
/// stored property, or one with a value.
fn swift_property(c: &Code, i: usize, owner: Option<&str>, text: &str) -> Option<(Def, usize)> {
    let name = c.ident(i + 1)?;
    if !c.is(i + 2, ':') {
        return None;
    }
    let open = swift_head_end(c, i + 3, |c, k| c.is(k, '='));
    // `willSet` and `didSet` watch a stored property.
    if !c.is(open, '{') || matches!(c.ident(open + 1), Some("willSet" | "didSet")) {
        return None;
    }
    let end = c.matching(open)?;
    let qualified = owner.map_or(name.to_string(), |o| format!("{o}.{name}"));
    let def = Def {
        name: name.to_string(),
        signature: format!("{qualified}: {}", c.between(i + 2, open)),
        qualified,
        text: text[c.toks[i].start..c.toks[end].end].to_string(),
        name_at: c.toks[i + 1].start,
        start: c.toks[i].start,
    };
    Some((def, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signatures(lang: &str, text: &str) -> Vec<String> {
        definitions(lang, text)
            .into_iter()
            .map(|d| d.signature)
            .collect()
    }

    #[test]
    fn reads_rust_functions_with_their_owners() {
        let text = r#"
pub fn top<T: Into<String>>(a: T, b: &[u8]) -> Result<Vec<u8>, Error> {
    fn inner() {}
    let s = "fn fake() {}";
}

impl<T> Display for Wrapper<T> where T: Debug {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result { Ok(()) }
}

impl App {
    pub(super) async fn load(
        &mut self,
        job: u64,
    ) {
    }
}

#[test]
fn a_test() {}

#[cfg(test)]
mod tests {
    fn helper() {}
}

trait Source {
    fn load(&self) -> anyhow::Result<Diff>;
    fn boxed(&self) -> Box<dyn Fn(u32) -> u32> where Self: Sized { todo!() }
}
"#;
        assert_eq!(
            signatures("rust", text),
            [
                "top(a: T, b: &[u8]) -> Result<Vec<u8>, Error>",
                "Wrapper::fmt(&self, f: &mut Formatter<'_>) -> fmt::Result",
                "App::load(&mut self, job: u64)",
                "Source::load(&self) -> anyhow::Result<Diff>",
                "Source::boxed(&self) -> Box<dyn Fn(u32) -> u32>",
            ]
        );
    }

    #[test]
    fn reads_typescript_functions_and_methods() {
        let text = r#"
export async function fetchAll<T>(url: string, opts?: Options): Promise<T[]> {
  const nested = () => 1;
}
const add = (a: number, b: number): number => a + b;
export const handler = async (req) => {
  return req;
};
const double = x => x * 2;
const value = 3;
const grouped = (a + b);
class Store extends Base {
  private items: Item[] = [];
  constructor(private readonly db: Db) { super(); }
  static create(): Store { return new Store(db); }
  async get(id: string): Promise<{ id: string }> {
    if (id) { return x; }
  }
  onClick = (e: Event) => { this.x(e); };
}
"#;
        assert_eq!(
            signatures("ecma", text),
            [
                "fetchAll(url: string, opts?: Options): Promise<T[]>",
                "add(a: number, b: number): number",
                "handler(req)",
                "double(x)",
                "Store.constructor(private readonly db: Db)",
                "Store.create(): Store",
                "Store.get(id: string): Promise<{ id: string }>",
                "Store.onClick(e: Event)",
            ]
        );
    }

    #[test]
    fn reads_python_functions_and_methods() {
        let text = r#"
def top(a, b: int = 2) -> list[int]:
    def inner():
        pass
    return [a]

class Mail(Base):
    async def send(self, to: str,
                   subject: str) -> None:
        x = (1,
    2)
        pass

def after(): pass
"#;
        assert_eq!(
            signatures("python", text),
            [
                "top(a, b: int = 2) -> list[int]",
                "Mail.send(self, to: str, subject: str) -> None",
                "after()",
            ]
        );
    }

    #[test]
    fn reads_fsharp_functions_and_members() {
        let text = r#"
module Mail =
    let private sanitize (subject: string) : string =
        let inner x = x
        subject.Trim()

    let rec walk node =
        walk node
    and visit (n: Node) = ()

    let value = 3

    type Sender(client: Client) =
        member this.Send (to: string) : Async<unit> =
            async { return () }
        abstract member Flush : unit -> unit
        static member Create() = Sender(Client())
"#;
        assert_eq!(
            signatures("fsharp", text),
            [
                "sanitize (subject: string) : string",
                "walk node",
                "visit (n: Node)",
                "Sender.Send (to: string) : Async<unit>",
                "Sender.Flush : unit -> unit",
                "Sender.Create ()",
            ]
        );
    }

    #[test]
    fn reads_swift_functions_and_properties() {
        let text = r#"
func top<T: View>(_ a: T, by b: [String: Int] = [:]) async throws(Failure) -> [T] where T: Sendable {
    func inner() {}
    var local: Int { 1 }
}
protocol Source {
    var count: Int { get }
    func load() async throws -> Diff
    func save(_ diff: Diff)
}
final class Server: NSObject {
    private var model: Model
    var watched: Int { didSet { go() } }
    let make: () -> Void = { print("}") }
    init?(model: Model) { self.model = .init(model) }
    class func shared() -> Server { "\(x) {" }
    enum Kind {
        case a
        var title: String {
            "a"
        }
    }
    func `default`(
        on: @escaping (Int) -> Void,
    ) {}
}
extension Vault.Item {
    func open() -> some View
    {
    }
}
func last()
"#;
        assert_eq!(
            signatures("swift", text),
            [
                "top(_ a: T, by b: [String: Int] = [:]) -> [T]",
                "Source.count: Int",
                "Source.load() -> Diff",
                "Source.save(_ diff: Diff)",
                "Server.init(model: Model)",
                "Server.shared() -> Server",
                "Server.Kind.title: String",
                "Server.default(on: @escaping (Int) -> Void)",
                "Vault.Item.open() -> some View",
                "last()",
            ]
        );
        let init = &definitions("swift", text)[4];
        assert_eq!(init.name, "Server", "called by its type's name");
        for text in [
            "",
            "func",
            "func a",
            "func a(",
            "init",
            "var x:",
            "class A {",
            "struct A.",
            "}",
        ] {
            definitions("swift", text);
        }
    }

    #[test]
    fn compares_the_two_ends() {
        let before = "fn a() { 1 }\nfn b() { 2 }\nfn c() { 3 }\n";
        let after = "fn a() { 1 }\nfn b() { 20 }\nfn d(x: u8) {}\n";
        let found = compare("rust", Some(before), Some(after));
        let changes: Vec<(String, ModuleStatus)> = found
            .iter()
            .map(|c| (c.def().qualified.clone(), c.status))
            .collect();
        // `b` is on line 2 at both ends; `d` is new on line 3.
        let b = &found[0];
        assert_eq!(b.old.as_ref().unwrap().lines(before), (2, 2));
        assert_eq!(b.new.as_ref().unwrap().lines(after), (2, 2));
        assert_eq!(found[1].new.as_ref().unwrap().lines(after), (3, 3));
        assert_eq!(
            changes,
            [
                ("b".to_string(), ModuleStatus::Changed),
                ("d".to_string(), ModuleStatus::Added),
                ("c".to_string(), ModuleStatus::Removed),
            ]
        );
    }
}
