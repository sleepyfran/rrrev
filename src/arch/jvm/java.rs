//! Reads what a Java file declares: its types and their methods.

use super::{JAVA_KEYWORDS, Range, Read, annotation_end, enum_entries, generics, name};
use crate::arch::functions::{Code, Def, Kind};

const MODIFIERS: &[&str] = &[
    "public",
    "private",
    "protected",
    "static",
    "final",
    "abstract",
    "default",
    "synchronized",
    "native",
    "strictfp",
    "transient",
    "volatile",
    "sealed",
    "non",
];

/// A type around the code being read.
struct Owner<'a> {
    /// With the types it's in: `Store.Entry`.
    full: String,
    name: &'a str,
    range: Range,
    /// A record's parameters, which its compact constructor takes.
    record: String,
}

pub(super) fn read(c: &Code, text: &str, out: &mut Read) {
    let mut reader = Reader { c, text, out };
    let from = reader.out.body;
    reader.variables(from);
    reader.members(from, c.toks.len(), None);
}

struct Reader<'a, 'b> {
    c: &'b Code<'a>,
    text: &'b str,
    out: &'b mut Read,
}

impl<'a> Reader<'a, '_> {
    /// Hides the names of variables and methods, `Type name` and then `=`,
    /// `;` and such, over the whole file: they're no types.
    fn variables(&mut self, from: usize) {
        let c = self.c;
        let Some(end) = c.toks.len().checked_sub(1) else {
            return;
        };
        for i in from.max(1)..end {
            let Some(word) = c.ident(i).filter(|w| !JAVA_KEYWORDS.contains(w)) else {
                continue;
            };
            let after_type = match c.toks[i - 1].kind {
                Kind::Punct(']') => true,
                Kind::Punct('>') => i < 2 || !c.pair(i - 2, '-', '>'),
                Kind::Ident => {
                    let mut k = i - 1;
                    while k >= 2 && c.is(k - 1, '.') && c.ident(k - 2).is_some() {
                        k -= 2;
                    }
                    // `Foo` in `@Nullable Foo` isn't a name.
                    let annotation = k > 0 && c.is(k - 1, '@');
                    let word = c.ident(i - 1).unwrap_or_default();
                    !annotation && (!JAVA_KEYWORDS.contains(&word) || PRIMITIVES.contains(&word))
                }
                Kind::Punct(_) => false,
            };
            let ends = matches!(
                c.toks[i + 1].kind,
                Kind::Punct('=' | ';' | ',' | ')' | ':' | '[' | '(')
            );
            if after_type && ends {
                self.out.hide(word, (0, usize::MAX));
            }
        }
    }

    /// Whether the token at `i` starts a type, and which one its name is.
    fn type_name(&self, i: usize) -> Option<usize> {
        let c = self.c;
        if i > 0 && c.is(i - 1, '.') {
            return None;
        }
        let is_type = match c.ident(i)? {
            "class" | "interface" | "enum" => true,
            "record" => c.is(i + 2, '(') || c.is(i + 2, '<'),
            _ => false,
        };
        (is_type && c.ident(i + 1).is_some()).then_some(i + 1)
    }

    /// The members between two tokens, of `owner` or of the file.
    fn members(&mut self, from: usize, to: usize, owner: Option<&Owner>) {
        let c = self.c;
        let mut i = from;
        let mut private = false;
        let mut public = false;
        while i < to {
            if c.is(i, '@') && c.ident(i + 1) != Some("interface") {
                i = annotation_end(c, i);
                continue;
            }
            if let Some(at) = self.type_name(i) {
                if owner.is_none() && !public {
                    let word = name(c, at).unwrap_or_default();
                    self.out.closed.insert(word.to_string());
                }
                i = self.type_at(i, at, owner) + 1;
                (private, public) = (false, false);
                continue;
            }
            if let Some(word) = c.ident(i)
                && MODIFIERS.contains(&word)
            {
                private |= word == "private";
                public |= word == "public";
                i += 1;
                continue;
            }
            if c.is(i, '{') {
                // An initializer.
                let end = c.matching(i).unwrap_or(to);
                self.code((i, end));
                i = end + 1;
                continue;
            }
            if c.ident(i).is_none() && !c.is(i, '<') {
                i += 1;
                continue;
            }
            i = self.member(i, owner, private).unwrap_or(i) + 1;
            (private, public) = (false, false);
        }
    }

    /// The type at `i`, with its name at `at`; the token it ends on.
    fn type_at(&mut self, i: usize, at: usize, owner: Option<&Owner>) -> usize {
        let c = self.c;
        let word = name(c, at).unwrap_or_default();
        let last = c.toks.len();
        let Some(open) = c.until(at + 1, true, |c, k| {
            c.is(k, '{') || c.is(k, ';') || c.is(k, '}')
        }) else {
            return at;
        };
        let end = if c.is(open, '{') {
            c.matching(open).unwrap_or(last)
        } else {
            open
        };
        let range = (i, end);
        self.out
            .hide(word, owner.map_or((0, usize::MAX), |o| o.range));
        if owner.is_none() {
            self.out.types.push(word.to_string());
        }
        for generic in generics(c, at + 1) {
            self.out.hide(generic, range);
        }
        let mut this = Owner {
            full: owner.map_or(word.to_string(), |o| format!("{}.{word}", o.full)),
            name: word,
            range,
            record: String::new(),
        };
        if c.ident(i) == Some("record") {
            let params = if c.is(at + 1, '<') {
                c.matching(at + 1).map_or(at + 1, |m| m + 1)
            } else {
                at + 1
            };
            if c.is(params, '(')
                && let Some(close) = c.matching(params)
            {
                this.record = c.between(params, close);
                self.constructor(&this, at, (at, close), &this.record);
            }
        }
        if !c.is(open, '{') {
            return end;
        }
        let mut from = open + 1;
        if c.ident(i) == Some("enum") {
            let (names, after) = enum_entries(c, from, end);
            for entry in names {
                self.out.hide(entry, range);
            }
            self.code((from, after));
            from = after;
        }
        self.members(from, end, Some(&this));
        end
    }

    fn constructor(&mut self, owner: &Owner, at: usize, range: Range, params: &str) {
        let c = self.c;
        self.out.defs.push(Def {
            name: owner.name.to_string(),
            qualified: format!("{}.constructor", owner.full),
            signature: format!("{}({params})", owner.full),
            text: self.text[c.toks[range.0].start..c.toks[range.1].end].to_string(),
            name_at: c.toks[at].start,
            start: c.toks[range.0].start,
        });
    }

    /// The method, constructor or field at `start`, past its modifiers; the
    /// token it ends on.
    fn member(&mut self, start: usize, owner: Option<&Owner>, private: bool) -> Option<usize> {
        let c = self.c;
        let head = if c.is(start, '<') {
            c.matching(start)? + 1
        } else {
            start
        };
        let stop = c.until(head, true, |c, k| {
            matches!(c.toks[k].kind, Kind::Punct('(' | '=' | ';' | '{' | '}'))
        })?;
        let at = stop.checked_sub(1).filter(|&k| k >= head)?;
        let word = name(c, at);
        if c.is(stop, '}') {
            return Some(at);
        }
        if let Some(word) = word {
            self.out.own.insert(word.to_string());
            if !private && owner.is_some() {
                self.out.members.insert(word.to_string());
            }
        }
        if c.is(stop, ';') {
            return Some(stop);
        }
        if c.is(stop, '=') {
            let end = c.until(stop, false, |c, k| c.is(k, ';'))?;
            self.code((stop, end));
            return Some(end);
        }
        if c.is(stop, '{') {
            let end = c.matching(stop)?;
            if let Some(o) = owner.filter(|o| word == Some(o.name) && at == head) {
                self.constructor(o, at, (start, end), &o.record);
            }
            self.code((stop, end));
            return Some(end);
        }
        let word = word?;
        let close = c.matching(stop)?;
        let body = c.until(close + 1, false, |c, k| {
            c.is(k, '{') || c.is(k, ';') || c.is(k, '}')
        })?;
        let end = if c.is(body, '{') {
            c.matching(body)?
        } else if c.is(body, ';') {
            body
        } else {
            body - 1
        };
        for generic in generics(c, start) {
            self.out.hide(generic, (start, end));
        }
        self.code((stop, end));
        let params = c.between(stop, close);
        if at == head {
            if let Some(o) = owner.filter(|o| o.name == word) {
                self.constructor(o, at, (start, end), &params);
            }
            return Some(end);
        }
        let qualified = owner.map_or(word.to_string(), |o| format!("{}.{word}", o.full));
        let returns = c
            .code
            .get(c.toks[head].start..c.toks[at].start)
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        self.out.defs.push(Def {
            name: word.to_string(),
            signature: format!("{returns} {qualified}({params})"),
            qualified,
            text: self.text[c.toks[start].start..c.toks[end].end].to_string(),
            name_at: c.toks[at].start,
            start: c.toks[start].start,
        });
        Some(end)
    }

    /// Hides the types that code between two tokens declares for itself.
    fn code(&mut self, range: Range) {
        for i in range.0..range.1.min(self.c.toks.len()) {
            if let Some(at) = self.type_name(i) {
                let local = name(self.c, at).unwrap_or_default();
                self.out.hide(local, range);
                for generic in generics(self.c, at + 1) {
                    self.out.hide(generic, range);
                }
            }
        }
    }
}

const PRIMITIVES: &[&str] = &[
    "boolean", "byte", "char", "double", "float", "int", "long", "short", "void", "var",
];
