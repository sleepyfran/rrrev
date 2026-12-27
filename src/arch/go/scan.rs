//! Splits Go into tokens, with the ends of statements its line breaks imply.

use crate::arch::lex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Ident,
    Keyword,
    /// A string, rune or number.
    Literal,
    /// `:=`.
    Define,
    /// `...`.
    Dots,
    /// The end of a statement, written or implied by a line break.
    Semi,
    Op(char),
}

#[derive(Debug, Clone, Copy)]
pub struct Tok {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
}

const KEYWORDS: &[&str] = &[
    "break",
    "case",
    "chan",
    "const",
    "continue",
    "default",
    "defer",
    "else",
    "fallthrough",
    "for",
    "func",
    "go",
    "goto",
    "if",
    "import",
    "interface",
    "map",
    "package",
    "range",
    "return",
    "select",
    "struct",
    "switch",
    "type",
    "var",
];

/// Splits `text` into tokens, ending statements at line breaks as Go does.
pub fn scan(text: &str) -> Vec<Tok> {
    let bytes = text.as_bytes();
    let mut out: Vec<Tok> = Vec::new();
    let mut i = 0;
    // Whether a line break here ends a statement.
    let mut ends = false;
    while i < bytes.len() {
        let start = i;
        let b = bytes[i];
        let next = bytes.get(i + 1).copied();
        let find = |from: usize, what: &str| {
            let rest = bytes.get(from..).unwrap_or_default();
            rest.windows(what.len()).position(|w| w == what.as_bytes())
        };
        let mut push = |kind, end| out.push(Tok { kind, start, end });
        if b.is_ascii_whitespace() {
            i += 1;
            if b == b'\n' && ends {
                push(Kind::Semi, i);
                ends = false;
            }
        } else if b == b'/' && next == Some(b'/') {
            i = find(i, "\n").map_or(bytes.len(), |p| start + p);
        } else if b == b'/' && next == Some(b'*') {
            i = find(i + 2, "*/").map_or(bytes.len(), |p| start + p + 4);
            if ends && bytes[start..i].contains(&b'\n') {
                push(Kind::Semi, i);
                ends = false;
            }
        } else if b == b'`' {
            i = find(i + 1, "`").map_or(bytes.len(), |p| start + p + 2);
            push(Kind::Literal, i);
            ends = true;
        } else if b == b'"' || b == b'\'' {
            i += 1;
            // An unclosed one ends with its line.
            while i < bytes.len() && bytes[i] != b && bytes[i] != b'\n' {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            i = if bytes.get(i) == Some(&b) { i + 1 } else { i }.min(bytes.len());
            push(Kind::Literal, i);
            ends = true;
        } else if b.is_ascii_digit() || b == b'.' && next.is_some_and(|n| n.is_ascii_digit()) {
            i += 1;
            while i < bytes.len() {
                let exponent = matches!(bytes[i], b'+' | b'-')
                    && matches!(bytes[i - 1], b'e' | b'E' | b'p' | b'P')
                    && bytes.get(i + 1).is_some_and(u8::is_ascii_digit);
                if !(lex::is_ident_byte(bytes[i]) || bytes[i] == b'.' || exponent) {
                    break;
                }
                i += 1;
            }
            push(Kind::Literal, i);
            ends = true;
        } else if lex::is_ident_byte(b) {
            while i < bytes.len() && lex::is_ident_byte(bytes[i]) {
                i += 1;
            }
            let word = &text[start..i];
            if KEYWORDS.contains(&word) {
                push(Kind::Keyword, i);
                ends = matches!(word, "break" | "continue" | "fallthrough" | "return");
            } else {
                push(Kind::Ident, i);
                ends = true;
            }
        } else {
            let (kind, len) = match b {
                b':' if next == Some(b'=') => (Kind::Define, 2),
                b'.' if bytes[i..].starts_with(b"...") => (Kind::Dots, 3),
                b';' => (Kind::Semi, 1),
                _ => (Kind::Op(b as char), 1),
            };
            i += len;
            push(kind, i);
            let twice = i >= 2 && bytes[i - 2] == b;
            ends = matches!(b, b')' | b']' | b'}') || matches!(b, b'+' | b'-') && twice;
        }
    }
    out
}

/// For each opening bracket, the token closing it, or the end of the tokens
/// when nothing does. For any other token, itself.
pub fn closers(toks: &[Tok]) -> Vec<usize> {
    let mut close: Vec<usize> = (0..toks.len()).collect();
    let mut open: Vec<(usize, char)> = Vec::new();
    for (i, tok) in toks.iter().enumerate() {
        match tok.kind {
            Kind::Op('(') => open.push((i, ')')),
            Kind::Op('[') => open.push((i, ']')),
            Kind::Op('{') => open.push((i, '}')),
            Kind::Op(c @ (')' | ']' | '}')) => {
                // Ones left open inside end here too.
                if let Some(at) = open.iter().rposition(|(_, want)| *want == c) {
                    for (j, _) in open.drain(at..) {
                        close[j] = i;
                    }
                }
            }
            _ => {}
        }
    }
    for (i, _) in open {
        close[i] = toks.len();
    }
    close
}
