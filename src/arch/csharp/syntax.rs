//! What reading C#'s uses and its functions have in common: which words are
//! keywords, which `<` open type arguments, and how declarations start.

use std::collections::HashMap;

use super::super::functions::{Code, Kind};

/// Keywords that name a type.
const BUILTIN: &[&str] = &[
    "bool", "byte", "char", "decimal", "double", "dynamic", "float", "int", "long", "nint",
    "nuint", "object", "sbyte", "short", "string", "uint", "ulong", "ushort", "var", "void",
];

/// Words no type or member can be called without an `@`.
#[rustfmt::skip]
const RESERVED: &[&str] = &[
    "abstract", "as", "base", "break", "case", "catch", "checked", "class", "const", "continue",
    "default", "delegate", "do", "else", "enum", "event", "explicit", "extern", "false", "finally",
    "fixed", "for", "foreach", "goto", "if", "implicit", "in", "interface", "internal", "is",
    "lock", "namespace", "new", "null", "operator", "out", "override", "params", "private",
    "protected", "public", "readonly", "ref", "return", "sealed", "sizeof", "stackalloc", "static",
    "struct", "switch", "this", "throw", "true", "try", "typeof", "unchecked", "unsafe", "using",
    "virtual", "volatile", "while",
];

/// Words that are only keywords in some places, where they come before or
/// after an expression or a type.
#[rustfmt::skip]
const CONTEXTUAL: &[&str] = &[
    "and", "ascending", "async", "await", "by", "descending", "equals", "file", "from", "global",
    "group", "into", "join", "let", "not", "on", "or", "orderby", "partial", "required", "scoped",
    "select", "when", "where", "with", "yield",
];

pub(super) const MODIFIERS: &[&str] = &[
    "abstract",
    "async",
    "const",
    "extern",
    "file",
    "internal",
    "new",
    "override",
    "partial",
    "private",
    "protected",
    "public",
    "readonly",
    "required",
    "sealed",
    "static",
    "unsafe",
    "virtual",
    "volatile",
];

/// The furthest a list of type arguments is followed, in tokens.
const MAX_ANGLES: usize = 400;

/// A file's code, with the brackets that are hard to pair up paired up.
pub(super) struct Source<'a> {
    pub c: Code<'a>,
    /// Where the type arguments opening at a `<` close, and the reverse.
    closes: HashMap<usize, usize>,
    pub opens: HashMap<usize, usize>,
}

/// A type's declaration: `class`, `struct`, `interface`, `enum` or `record`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TypeDecl {
    /// The token its name is.
    pub name: usize,
    pub is_enum: bool,
    pub is_interface: bool,
}

impl<'a> Source<'a> {
    pub fn new(code: &'a str) -> Self {
        let c = Code::new(code);
        let mut closes = HashMap::new();
        let mut opens = HashMap::new();
        for i in 0..c.toks.len() {
            if let Some(close) = type_arguments(&c, i) {
                closes.insert(i, close);
                opens.insert(close, i);
            }
        }
        Source { c, closes, opens }
    }

    /// The word at `i`, unless it's a number.
    pub fn word(&self, i: usize) -> Option<&'a str> {
        self.c
            .ident(i)
            .filter(|w| !w.starts_with(|c: char| c.is_ascii_digit()))
    }

    /// The word at `i`, unless an `@` makes it a plain name.
    pub fn keyword(&self, i: usize) -> Option<&'a str> {
        self.word(i).filter(|_| i == 0 || !self.c.is(i - 1, '@'))
    }

    /// The word at `i` if it can be the name of something.
    pub fn name(&self, i: usize) -> Option<&'a str> {
        let word = self.word(i)?;
        let plain = self.keyword(i).is_none();
        (plain || !RESERVED.contains(&word) && !BUILTIN.contains(&word)).then_some(word)
    }

    /// Whether the word at `i` is one of the keywords that go between names,
    /// like `where` and `and`.
    pub fn is_contextual(&self, i: usize) -> bool {
        self.keyword(i).is_some_and(|w| CONTEXTUAL.contains(&w))
    }

    /// Whether the word at `i` can end a type, so a name after it is what's
    /// being declared: `Vault` or `int`, but not `return` or `async`.
    pub fn ends_type(&self, i: usize) -> bool {
        self.word(i).is_some()
            && !self.is_contextual(i)
            && !self.keyword(i).is_some_and(|w| RESERVED.contains(&w))
    }

    /// Past the type arguments at `i`, if they're there.
    pub fn past_angles(&self, i: usize) -> usize {
        self.closes.get(&i).map_or(i, |close| close + 1)
    }

    pub fn closes(&self) -> impl Iterator<Item = (usize, usize)> {
        self.closes.iter().map(|(&open, &close)| (open, close))
    }

    /// How many type arguments or parameters open at `i`; 0 for none.
    pub fn arity(&self, i: usize) -> usize {
        let Some(&close) = self.closes.get(&i) else {
            return 0;
        };
        let mut depth = 0;
        let mut count = 1;
        for t in &self.c.toks[i..close] {
            match t.kind {
                Kind::Punct('<' | '(' | '[') => depth += 1,
                Kind::Punct('>' | ')' | ']') => depth -= 1,
                Kind::Punct(',') if depth == 1 => count += 1,
                _ => {}
            }
        }
        count
    }

    /// The type parameters that open at `i`: `T` and `Key` in `<T, in Key>`.
    pub fn type_parameters(&self, i: usize) -> Vec<String> {
        let Some(&close) = self.closes.get(&i) else {
            return Vec::new();
        };
        (i + 1..close)
            .filter(|&k| self.c.is(k + 1, ',') || k + 1 == close)
            .filter_map(|k| self.name(k))
            .map(str::to_string)
            .collect()
    }

    /// The dotted name at `i` and the token after it. A part with type
    /// arguments says how many, as in `` List`1 ``, since `Result` and
    /// `Result<T>` are different types.
    pub fn path(&self, mut i: usize) -> (Vec<String>, usize) {
        let mut parts = Vec::new();
        loop {
            if self.c.is(i, '@') {
                i += 1;
            }
            let Some(name) = self.name(i) else {
                break;
            };
            parts.push(with_arity(name, self.arity(i + 1)));
            i = self.past_angles(i + 1);
            let more = self.c.is(i, '.') && (self.name(i + 1).is_some() || self.c.is(i + 1, '@'));
            if !more {
                break;
            }
            i += 1;
        }
        (parts, i)
    }

    /// The type declared by the keyword at `i`.
    pub fn type_decl(&self, i: usize) -> Option<TypeDecl> {
        let word = self.keyword(i)?;
        // `where T : class` is a constraint.
        if i > 0 && (self.c.is(i - 1, ':') || self.c.is(i - 1, ',') || self.c.is(i - 1, '.')) {
            return None;
        }
        let mut name = i + 1;
        match word {
            "class" | "struct" | "interface" | "enum" => {}
            "record" => {
                if matches!(self.keyword(name), Some("class" | "struct")) {
                    name += 1;
                }
            }
            _ => return None,
        }
        if self.c.is(name, '@') {
            name += 1;
        }
        self.name(name)?;
        let after = self.past_angles(name + 1);
        let declares = "({;:".chars().any(|p| self.c.is(after, p))
            || self.keyword(after) == Some("where")
            || after >= self.c.toks.len();
        declares.then_some(TypeDecl {
            name,
            is_enum: word == "enum",
            is_interface: word == "interface",
        })
    }

    /// The name and the opening `(` of the method, constructor or delegate
    /// declared between `from` and `to`, past parentheses that are part of
    /// its return type.
    pub fn parameters(&self, from: usize, to: usize) -> Option<(usize, usize)> {
        let mut k = from;
        while k < to {
            if self.c.is(k, '<') {
                k = self.past_angles(k).max(k + 1);
                continue;
            }
            if !self.c.is(k, '(') {
                k += 1;
                continue;
            }
            if k > from {
                let name = match self.opens.get(&(k - 1)) {
                    Some(open) => open.checked_sub(1),
                    None => Some(k - 1),
                };
                if let Some(name) = name.filter(|&n| n >= from && self.name(n).is_some()) {
                    return Some((name, k));
                }
            }
            k = self.c.matching(k)? + 1;
        }
        None
    }
}

pub(super) fn with_arity(name: &str, arity: usize) -> String {
    if arity == 0 {
        name.to_string()
    } else {
        format!("{name}`{arity}")
    }
}

/// Where the type arguments opening at `i` close, if that's what the `<`
/// there is, and not "less than".
fn type_arguments(c: &Code, i: usize) -> Option<usize> {
    if !c.is(i, '<') || i == 0 || c.ident(i - 1).is_none() {
        return None;
    }
    let mut brackets = Vec::new();
    for j in i..c.toks.len().min(i + MAX_ANGLES) {
        let Kind::Punct(p) = c.toks[j].kind else {
            if c.ident(j)?.starts_with(|c: char| c.is_ascii_digit()) {
                return None;
            }
            continue;
        };
        match p {
            '<' | '(' | '[' => brackets.push(p),
            '>' | ')' | ']' => {
                let open = match p {
                    '>' => '<',
                    ')' => '(',
                    _ => '[',
                };
                if brackets.pop() != Some(open) {
                    return None;
                }
                if brackets.is_empty() {
                    // What can't come after a type or a generic call means
                    // these were comparisons.
                    let next = c.toks.get(j + 1).map(|t| t.kind);
                    let fits = match next {
                        Some(Kind::Punct(p)) => "()[]{}<>:;,.?=|^&*!".contains(p),
                        _ => true,
                    };
                    return fits.then_some(j);
                }
            }
            ',' | '.' | '?' | ':' | '*' | '@' => {}
            _ => return None,
        }
    }
    None
}
