//! Reads what a Kotlin file declares: its types, functions and properties,
//! and the names that hide others in parts of it.

use std::collections::{BTreeSet, HashMap};

use super::{Callable, Range, Read, annotation_end, enum_entries, generics, name};
use crate::arch::functions::{Code, Def, Kind};

pub(super) const MODIFIERS: &[&str] = &[
    "public",
    "private",
    "protected",
    "internal",
    "open",
    "final",
    "abstract",
    "sealed",
    "override",
    "data",
    "enum",
    "annotation",
    "inner",
    "value",
    "inline",
    "noinline",
    "crossinline",
    "suspend",
    "operator",
    "infix",
    "tailrec",
    "external",
    "const",
    "lateinit",
    "vararg",
    "expect",
    "actual",
    "companion",
    "reified",
];

const EVERYWHERE: Range = (0, usize::MAX);

/// A type around the code being read.
#[derive(Clone)]
struct Owner {
    /// With the types it's in: `Store.Entry`. A companion object goes by
    /// its type's name, as its members do.
    full: String,
    range: Range,
    /// Whether it's in a function, so what's in it isn't the module's.
    local: bool,
}

/// A `{…}`: a type's body with an owner, any other code without.
struct Scope {
    range: Range,
    owner: Option<Owner>,
}

/// Where a declaration is.
enum Level {
    File,
    Type(Owner),
    /// In a function or an initializer, reaching as far as the range.
    Code(Range),
}

pub(super) fn read(c: &Code, text: &str, out: &mut Read) {
    let mut reader = Reader {
        c,
        text,
        scopes: Vec::new(),
        bodies: HashMap::new(),
        busy: None,
        out,
    };
    for i in reader.out.body..c.toks.len() {
        reader.token(i);
    }
}

struct Reader<'a, 'b> {
    c: &'b Code<'a>,
    text: &'b str,
    scopes: Vec<Scope>,
    /// The types whose `{` is coming up, by its token.
    bodies: HashMap<usize, Owner>,
    /// The declaration being gone through: a `val` in it isn't a member.
    busy: Option<Range>,
    out: &'b mut Read,
}

impl Reader<'_, '_> {
    fn token(&mut self, i: usize) {
        let c = self.c;
        while self.scopes.last().is_some_and(|s| i > s.range.1) {
            self.scopes.pop();
        }
        if c.is(i, '{') {
            let range = (i, c.matching(i).unwrap_or(c.toks.len()));
            let owner = self.bodies.remove(&i);
            if owner.is_none() {
                for param in lambda_params(c, i) {
                    self.out.hide(param, range);
                }
            }
            self.scopes.push(Scope { range, owner });
            return;
        }
        // Not `Foo::class` or `x.value`.
        if i > 0 && (c.is(i - 1, '.') || c.is(i - 1, ':') && c.ident(i) == Some("class")) {
            return;
        }
        let named = c.ident(i + 1).is_some();
        match c.ident(i) {
            Some("class" | "interface") if named => self.type_at(i),
            Some("object") if i > 0 && c.ident(i - 1) == Some("companion") => self.companion(i),
            Some("object") if named => self.type_at(i),
            Some("typealias") if named => self.alias(i),
            Some("fun") if c.ident(i + 1) != Some("interface") => {
                self.function(i);
            }
            Some("val" | "var") => {
                self.property(i);
            }
            Some("constructor") if c.is(i + 1, '(') => {
                self.constructor(i);
            }
            Some("for") if c.is(i + 1, '(') => {
                let end = c
                    .until(i + 2, true, |c, k| c.ident(k) == Some("in"))
                    .unwrap_or(i + 1);
                self.hide_listed(i, end);
            }
            Some("catch") if c.is(i + 1, '(') => {
                if let (Some(close), Level::Code(range)) = (c.matching(i + 1), self.level(i)) {
                    for k in params(c, i + 1, close) {
                        self.out.hide(name(c, k).unwrap_or_default(), range);
                    }
                }
            }
            _ => {}
        }
    }

    fn level(&self, i: usize) -> Level {
        let scope = self.scopes.last();
        if let Some(busy) = self.busy
            && (busy.0..=busy.1).contains(&i)
            && scope.is_none_or(|s| s.range.0 < busy.0)
        {
            return Level::Code(busy);
        }
        match scope {
            None => Level::File,
            Some(Scope {
                owner: Some(owner), ..
            }) => Level::Type(owner.clone()),
            Some(s) => Level::Code(s.range),
        }
    }

    /// Hides the names in the list after `i`, `(a, (b, c)`, up to `end`:
    /// loop variables, and a value taken apart.
    fn hide_listed(&mut self, i: usize, end: usize) {
        let range = match self.level(i) {
            Level::Code(range) => range,
            Level::Type(owner) => owner.range,
            Level::File => EVERYWHERE,
        };
        for k in i + 2..end {
            if let Some(word) = name(self.c, k)
                && (self.c.is(k - 1, '(') || self.c.is(k - 1, ','))
            {
                self.out.hide(word, range);
            }
        }
    }

    /// Whether the declaration at `i` has `private` before it.
    fn private(&self, i: usize) -> bool {
        let c = self.c;
        let mut k = i;
        while k > 0 {
            k -= 1;
            match c.ident(k) {
                Some("private") => return true,
                Some(word) if MODIFIERS.contains(&word) => {}
                Some(_) if k > 0 && c.is(k - 1, '@') => k -= 1,
                _ => return false,
            }
        }
        false
    }

    /// Notes a type's name; what it's called with the types it's in, and
    /// whether it's in a function.
    fn declare_type(&mut self, i: usize) -> (String, bool) {
        let word = name(self.c, i + 1).unwrap_or_default();
        match self.level(i) {
            Level::File => {
                self.out.hide(word, EVERYWHERE);
                if !self.private(i) {
                    self.out.types.push(word.to_string());
                }
                (word.to_string(), false)
            }
            Level::Type(owner) => {
                self.out.hide(word, owner.range);
                (format!("{}.{word}", owner.full), owner.local)
            }
            Level::Code(range) => {
                self.out.hide(word, range);
                (word.to_string(), true)
            }
        }
    }

    fn type_at(&mut self, i: usize) {
        let c = self.c;
        let (full, local) = self.declare_type(i);
        let mut k = i + 2;
        if c.is(k, '<') {
            k = c.matching(k).map_or(k, |m| m + 1);
        }
        // `@Inject internal constructor(…)`.
        let mut p = k;
        loop {
            if c.is(p, '@') {
                p = annotation_end(c, p);
            } else if c.ident(p).is_some_and(|w| MODIFIERS.contains(&w)) {
                p += 1;
            } else {
                break;
            }
        }
        if c.ident(p) == Some("constructor") {
            k = p + 1;
        }
        let takes = if c.is(k, '(') {
            c.matching(k).map(|close| (k, close))
        } else {
            None
        };
        if let Some((_, close)) = takes {
            k = close + 1;
        }
        let head = head_end(c, k, |_, _| false);
        let end = if c.is(head, '{') {
            c.matching(head).unwrap_or(c.toks.len())
        } else {
            head - 1
        };
        let range = (i, end);
        for generic in generics(c, i + 2) {
            self.out.hide(generic, range);
        }
        if let Some((open, close)) = takes {
            for k in params(c, open, close) {
                let word = name(c, k).unwrap_or_default();
                self.out.hide(word, range);
                if matches!(c.ident(k - 1), Some("val" | "var")) {
                    self.out.own.insert(word.to_string());
                    if !self.private(k - 1) {
                        self.out.members.insert(word.to_string());
                    }
                }
            }
            if !local {
                let word = name(c, i + 1).unwrap_or_default();
                let params = c.between(open, close);
                self.define(word, &full, "constructor", &params, i + 1, (i + 1, close));
            }
        }
        if !matches!(self.level(i), Level::Code(_)) {
            self.busy = Some((i, head - 1));
        }
        if c.is(head, '{') {
            if i > 0 && c.ident(i - 1) == Some("enum") {
                for entry in enum_entries(c, head + 1, end).0 {
                    self.out.hide(entry, range);
                }
            }
            self.bodies.insert(head, Owner { full, range, local });
        }
    }

    fn companion(&mut self, i: usize) {
        let Level::Type(owner) = self.level(i) else {
            return;
        };
        let from = if self.c.ident(i + 1).is_some() && !statement(self.c, i + 1) {
            i + 2
        } else {
            i + 1
        };
        let head = head_end(self.c, from, |_, _| false);
        if self.c.is(head, '{') {
            self.bodies.insert(head, owner);
        }
    }

    fn alias(&mut self, i: usize) {
        self.declare_type(i);
        let end = head_end(self.c, i + 2, |_, _| false);
        for generic in generics(self.c, i + 2) {
            self.out.hide(generic, (i, end));
        }
    }

    /// Notes the function or property named at `at`. `callable` is what
    /// other files know it by when it isn't in a type.
    fn declare(&mut self, i: usize, at: usize, callable: Callable) {
        let word = name(self.c, at).unwrap_or_default();
        let private = self.private(i);
        match self.level(i) {
            Level::File => {
                self.out.hide(word, EVERYWHERE);
                self.out.own.insert(word.to_string());
                if !private {
                    self.out.callables.push(callable);
                }
            }
            Level::Type(owner) => {
                self.out.hide(word, owner.range);
                self.out.own.insert(word.to_string());
                if !private {
                    self.out.members.insert(word.to_string());
                }
            }
            Level::Code(range) => self.out.hide(word, range),
        }
    }

    fn define(
        &mut self,
        word: &str,
        owner: &str,
        key: &str,
        params: &str,
        at: usize,
        range: Range,
    ) {
        let c = self.c;
        self.out.defs.push(Def {
            name: word.to_string(),
            qualified: format!("{owner}.{key}"),
            signature: format!("{owner}({params})"),
            text: self.slice(range),
            name_at: c.toks[at].start,
            start: c.toks[range.0].start,
        });
    }

    fn slice(&self, range: Range) -> String {
        let end = range.1.min(self.c.toks.len() - 1);
        self.text[self.c.toks[range.0].start..self.c.toks[end].end].to_string()
    }

    /// What a declaration at `i` is called from the outside, before its own
    /// name: nothing in a file, `Store.` in a type, `None` in a function.
    fn prefix(&self, i: usize) -> Option<String> {
        match self.level(i) {
            Level::File => Some(String::new()),
            Level::Type(owner) if !owner.local => Some(format!("{}.", owner.full)),
            _ => None,
        }
    }

    fn function(&mut self, i: usize) -> Option<()> {
        let c = self.c;
        let mut from = i + 1;
        if c.is(from, '<') {
            from = c.matching(from)? + 1;
        }
        // Past a receiver in parentheses: `fun (() -> Unit).twice()`.
        let mut j = from;
        while c.is(j, '(') {
            let after = c.matching(j)? + 1;
            let dot = if c.is(after, '?') { after + 1 } else { after };
            if !c.is(dot, '.') {
                break;
            }
            j = dot + 1;
        }
        let open = c.until(j, true, |c, k| {
            matches!(c.toks[k].kind, Kind::Punct('(' | '{' | '}' | '=' | ';'))
        })?;
        if !c.is(open, '(') {
            return None;
        }
        let close = c.matching(open)?;
        let mut k = close + 1;
        let is_where = |c: &Code, k: usize| c.ident(k) == Some("where");
        let mut returns = None;
        if c.is(k, ':') {
            let stop = head_end(c, k + 1, |c, k| c.is(k, '=') || is_where(c, k));
            returns = Some(c.between(k, stop));
            k = stop;
        }
        if is_where(c, k) {
            k = head_end(c, k + 1, |c, k| c.is(k, '='));
        }
        let end = body_end(c, k)?;
        let range = (i, end);
        for generic in generics(c, i + 1) {
            self.out.hide(generic, range);
        }
        for k in params(c, open, close) {
            self.out.hide(name(c, k).unwrap_or_default(), range);
        }
        // `fun(x: Int) = …` has no name.
        let at = open - 1;
        let word = name(c, at).filter(|_| at >= from)?;
        let receiver = (at > from).then(|| c.between(from - 1, at - 1));
        let takes = if at > from {
            words(c, from, at)
        } else {
            words(c, open, close)
        };
        self.declare(
            i,
            at,
            Callable {
                name: word.to_string(),
                extension: receiver.is_some(),
                takes,
            },
        );
        if let Some(prefix) = self.prefix(i) {
            let receiver = receiver.map_or(String::new(), |r| format!("{r}."));
            let qualified = format!("{prefix}{receiver}{word}");
            let params = c.between(open, close);
            self.out.defs.push(Def {
                name: word.to_string(),
                signature: match returns {
                    Some(r) => format!("{qualified}({params}): {r}"),
                    None => format!("{qualified}({params})"),
                },
                qualified,
                text: self.slice(range),
                name_at: c.toks[at].start,
                start: c.toks[i].start,
            });
        }
        if !matches!(self.level(i), Level::Code(_)) {
            self.busy = Some(range);
        }
        Some(())
    }

    fn property(&mut self, i: usize) -> Option<()> {
        let c = self.c;
        let mut from = i + 1;
        if c.is(from, '<') {
            from = c.matching(from)? + 1;
        }
        if c.is(from, '(') {
            // `val (a, b) = pair`.
            let close = c.matching(from)?;
            self.hide_listed(from - 1, close);
            return None;
        }
        // Past a receiver: `val List<Item>.total`.
        let mut at = from;
        loop {
            c.ident(at)?;
            let mut k = at + 1;
            if c.is(k, '<') {
                k = c.matching(k)? + 1;
            }
            if c.is(k, '?') {
                k += 1;
            }
            if !c.is(k, '.') {
                break;
            }
            at = k + 1;
        }
        let word = name(c, at)?;
        if let Level::Code(range) = self.level(i) {
            // One in a constructor is noted with it.
            self.out.hide(word, range);
            return None;
        }
        let receiver = (at > from).then(|| c.between(from - 1, at - 1));
        let accessor =
            |c: &Code, k: usize| matches!(c.ident(k), Some("get" | "set")) && c.is(k + 1, '(');
        let mut k = at + 1;
        let mut kind = String::new();
        if c.is(k, ':') {
            let stop = head_end(c, k + 1, |c, k| {
                c.is(k, '=') || c.ident(k) == Some("by") || accessor(c, k)
            });
            kind = format!(": {}", c.between(k, stop));
            k = stop;
        }
        if c.is(k, '=') || c.ident(k) == Some("by") {
            k = expression_end(c, k + 1);
        }
        let mut end = k - 1;
        // Its `get()` and `set(value)`.
        let mut computed = false;
        loop {
            let mut a = end + 1;
            loop {
                if c.is(a, '@') {
                    a = annotation_end(c, a);
                } else if c.ident(a).is_some_and(|w| MODIFIERS.contains(&w)) {
                    a += 1;
                } else {
                    break;
                }
            }
            if !accessor(c, a) {
                break;
            }
            let Some(close) = c.matching(a + 1) else {
                break;
            };
            if let Some(value) = name(c, a + 2) {
                self.out.hide(value, (a, close));
            }
            let mut k = close + 1;
            if c.is(k, ':') {
                k = head_end(c, k + 1, |c, k| c.is(k, '='));
            }
            let Some(stop) = body_end(c, k) else {
                break;
            };
            if let Some(value) = name(c, a + 2) {
                self.out.hide(value, (a, stop));
            }
            computed |= c.ident(a) == Some("get");
            end = stop;
        }
        let range = (i, end);
        for generic in generics(c, i + 1) {
            self.out.hide(generic, range);
        }
        self.declare(
            i,
            at,
            Callable {
                name: word.to_string(),
                extension: receiver.is_some(),
                takes: words(c, from, at),
            },
        );
        if let Some(prefix) = self.prefix(i).filter(|_| computed) {
            let receiver = receiver.map_or(String::new(), |r| format!("{r}."));
            let qualified = format!("{prefix}{receiver}{word}");
            self.out.defs.push(Def {
                name: word.to_string(),
                signature: format!("{qualified}{kind}"),
                qualified,
                text: self.slice(range),
                name_at: c.toks[at].start,
                start: c.toks[i].start,
            });
        }
        self.busy = Some(range);
        Some(())
    }

    /// The `constructor(…) : this(…) {…}` at `i`.
    fn constructor(&mut self, i: usize) -> Option<()> {
        let Level::Type(owner) = self.level(i) else {
            return None;
        };
        let c = self.c;
        let close = c.matching(i + 1)?;
        let mut end = close;
        if c.is(end + 1, ':') && c.is(end + 3, '(') {
            end = c.matching(end + 3)?;
        }
        if c.is(end + 1, '{') {
            end = c.matching(end + 1)?;
        }
        for k in params(c, i + 1, close) {
            self.out.hide(name(c, k).unwrap_or_default(), (i, end));
        }
        if !owner.local {
            let word = owner.full.rsplit('.').next().unwrap_or_default();
            let params = c.between(i + 1, close);
            self.define(word, &owner.full, "constructor", &params, i, (i, end));
        }
        self.busy = Some((i, end));
        Some(())
    }
}

/// The names between two tokens.
fn words(c: &Code, from: usize, to: usize) -> BTreeSet<String> {
    (from..to)
        .filter_map(|k| name(c, k))
        .map(str::to_string)
        .collect()
}

/// The parameters in the parentheses `open` to `close`: the names with a
/// type after them.
fn params(c: &Code, open: usize, close: usize) -> Vec<usize> {
    let mut found = Vec::new();
    let mut depth = 0;
    for k in open + 1..close {
        match c.toks[k].kind {
            Kind::Punct('(' | '[' | '{' | '<') => depth += 1,
            Kind::Punct('>') if c.pair(k - 1, '-', '>') => {}
            Kind::Punct(')' | ']' | '}' | '>') => depth -= 1,
            Kind::Ident
                if depth == 0
                    && c.is(k + 1, ':')
                    && !c.pair(k + 1, ':', ':')
                    && !c.is(k - 1, '@') =>
            {
                found.push(k)
            }
            _ => {}
        }
    }
    found
}

/// The parameters of the lambda whose `{` is at `open`: `a`, `b` and `c` in
/// `{ a, (b, c) -> …`. None for the `{` of a `when`, where `a -> …` is a
/// case.
fn lambda_params<'a>(c: &Code<'a>, open: usize) -> Vec<&'a str> {
    if before_is(c, open, &["when"]) {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut k = open + 1;
    loop {
        if c.is(k, '(') {
            let Some(close) = c.matching(k) else {
                return Vec::new();
            };
            found.extend(
                (k + 1..close)
                    .filter(|&j| c.is(j - 1, '(') || c.is(j - 1, ','))
                    .filter_map(|j| name(c, j)),
            );
            k = close + 1;
        } else if let Some(word) = name(c, k) {
            found.push(word);
            k += 1;
        } else {
            return Vec::new();
        }
        if c.is(k, ':') && !c.pair(k, ':', ':') {
            // A type that's a function has its own `->`, which only counts
            // when it's in parentheses.
            match c.until(k + 1, true, |c, k| c.is(k, ',') || c.pair(k, '-', '>')) {
                Some(stop) => k = stop,
                None => return Vec::new(),
            }
        }
        if c.pair(k, '-', '>') {
            return found;
        }
        if !c.is(k, ',') {
            return Vec::new();
        }
        k += 1;
    }
}

/// Whether what's before `i` is one of `words`, or one with its condition:
/// `when` or `when (x)`.
fn before_is(c: &Code, i: usize, words: &[&str]) -> bool {
    let Some(mut k) = i.checked_sub(1) else {
        return false;
    };
    if c.is(k, ')') {
        let mut depth = 0;
        loop {
            match c.toks[k].kind {
                Kind::Punct(')') => depth += 1,
                Kind::Punct('(') => depth -= 1,
                _ => {}
            }
            let Some(before) = k.checked_sub(1) else {
                return false;
            };
            k = before;
            if depth == 0 {
                break;
            }
        }
    }
    c.ident(k).is_some_and(|w| words.contains(&w))
}

/// Whether the token at `k` starts a statement: the first on its line, with
/// neither it nor what's before carrying on the one before.
fn statement(c: &Code, k: usize) -> bool {
    let (Some(before), Some(at)) = (k.checked_sub(1).map(|b| c.toks[b]), c.toks.get(k)) else {
        return false;
    };
    if !c
        .code
        .get(before.end..at.start)
        .is_some_and(|s| s.contains('\n'))
    {
        return false;
    }
    let goes_on = match at.kind {
        Kind::Punct('!') => c.pair(k, '!', '='),
        Kind::Punct(p) => matches!(
            p,
            '.' | '?' | ':' | '&' | '|' | '=' | ',' | ')' | '*' | '/' | '%' | '<' | '>'
        ),
        Kind::Ident => matches!(
            c.ident(k),
            Some("else" | "catch" | "finally" | "where" | "as")
        ),
    };
    let unfinished = match before.kind {
        // Not after `x++`, or a `>` or `?` that ends a type.
        Kind::Punct(p @ ('+' | '-')) => !(k > 1 && c.pair(k - 2, p, p)),
        Kind::Punct('>') => k > 1 && c.pair(k - 2, '-', '>'),
        Kind::Punct(')') => before_is(c, k, &["if", "while", "for"]),
        Kind::Punct(p) => matches!(p, '.' | ',' | ':' | '=' | '&' | '|' | '*' | '/' | '%' | '<'),
        Kind::Ident => matches!(
            c.ident(k - 1),
            Some(
                "else"
                    | "try"
                    | "return"
                    | "throw"
                    | "in"
                    | "is"
                    | "as"
                    | "by"
                    | "to"
                    | "or"
                    | "and"
                    | "xor"
            )
        ),
    };
    !goes_on && !unfinished
}

/// Where a declaration's head ends, from `k`: at its body's `{`, what `stop`
/// accepts, or the next statement. The end of the file if none is there.
fn head_end(c: &Code, k: usize, stop: impl Fn(&Code, usize) -> bool) -> usize {
    c.until(k, true, |c, j| {
        matches!(c.toks[j].kind, Kind::Punct('{' | '}' | ')' | ';'))
            || stop(c, j)
            || statement(c, j)
    })
    .unwrap_or(c.toks.len())
}

/// The token past the expression at `k`.
fn expression_end(c: &Code, k: usize) -> usize {
    c.until(k, false, |c, j| {
        matches!(c.toks[j].kind, Kind::Punct('}' | ')' | ';' | ',')) || statement(c, j)
    })
    .unwrap_or(c.toks.len())
}

/// The token a function ends on, when its head ends at `k`: its block's, its
/// expression's, or the head's for one without a body.
fn body_end(c: &Code, k: usize) -> Option<usize> {
    if c.is(k, '{') {
        c.matching(k)
    } else if c.is(k, '=') {
        Some(expression_end(c, k + 1) - 1)
    } else {
        Some(k - 1)
    }
}
