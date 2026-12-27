//! Just enough lexing to find imports and qualified names: comments (and,
//! when asked, strings) blanked out, so what's left is code, and that code
//! split into tokens.

/// How a language writes comments and strings.
pub struct Syntax {
    pub line_comments: &'static [&'static str],
    pub block_comments: &'static [(&'static str, &'static str)],
    /// Whether block comments nest, as in Rust and F#.
    pub nested: bool,
    /// What opens and closes a string, longest first, like `"""` before
    /// `"`. Backslash escapes apply to the single-character ones.
    pub strings: &'static [&'static str],
    /// Whether `'` is a character literal only with one character (or an
    /// escape) and a closing `'` after it, as in Rust's `'a'` next to the
    /// lifetime `'a`, and F#'s next to the type variable `'T`.
    pub char_literals: bool,
    /// Rust's raw strings: `r"…"`, `r#"…"#`.
    pub raw_strings: bool,
    /// Whether a one-character-quoted string can run over several lines,
    /// as in Rust and F#. Where it can't, an unclosed one ends with its line.
    pub multiline_strings: bool,
    /// Swift's strings, `"…"`, `"""…"""` and `#"…"#`, where the code in
    /// `\(…)` is still code.
    pub swift_strings: bool,
}

/// `text` with comments, and strings unless `keep_strings`, turned into
/// spaces. Line breaks stay, so line numbers and indentation hold.
pub fn strip(text: &str, syntax: &Syntax, keep_strings: bool) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let blank = |out: &mut Vec<u8>, range: &[u8]| {
        out.extend(range.iter().map(|&b| if b == b'\n' { b'\n' } else { b' ' }));
    };
    'scan: while i < bytes.len() {
        let rest = &bytes[i..];
        for prefix in syntax.line_comments {
            if rest.starts_with(prefix.as_bytes()) {
                let end = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
                blank(&mut out, &rest[..end]);
                i += end;
                continue 'scan;
            }
        }
        for (open, close) in syntax.block_comments {
            // F#'s `(*)` is the operator, not a comment.
            if rest.starts_with(open.as_bytes()) && !rest.starts_with(b"(*)") {
                let end = block_end(rest, open.as_bytes(), close.as_bytes(), syntax.nested);
                blank(&mut out, &rest[..end]);
                i += end;
                continue 'scan;
            }
        }
        if syntax.raw_strings
            && let Some(end) = raw_string_end(rest)
            && (i == 0 || !is_ident_byte(bytes[i - 1]))
        {
            if keep_strings {
                out.extend_from_slice(&rest[..end]);
            } else {
                blank(&mut out, &rest[..end]);
            }
            i += end;
            continue;
        }
        if syntax.swift_strings
            && let Some((end, code)) = swift_string(rest)
        {
            out.extend_from_slice(if keep_strings { &rest[..end] } else { &code });
            i += end;
            continue;
        }
        if syntax.char_literals && rest[0] == b'\'' {
            let len = match rest.get(1) {
                Some(b'\\') => rest[2..].iter().position(|&b| b == b'\'').map(|p| p + 3),
                Some(_) => {
                    // One character, which may take several bytes; `'` is
                    // ASCII, so what follows it starts a character.
                    let width = text[i + 1..].chars().next().map_or(1, char::len_utf8);
                    (rest.get(1 + width) == Some(&b'\'')).then_some(width + 2)
                }
                None => None,
            };
            match len {
                Some(len) => {
                    blank(&mut out, &rest[..len]);
                    i += len;
                }
                None => {
                    out.push(b'\'');
                    i += 1;
                }
            }
            continue;
        }
        for delimiter in syntax.strings {
            let delimiter = delimiter.as_bytes();
            if rest.starts_with(delimiter) {
                let end = string_end(rest, delimiter, syntax.multiline_strings);
                if keep_strings {
                    out.extend_from_slice(&rest[..end]);
                } else {
                    blank(&mut out, &rest[..end]);
                }
                i += end;
                continue 'scan;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Where the block comment at the start of `text` ends, past its close.
fn block_end(text: &[u8], open: &[u8], close: &[u8], nested: bool) -> usize {
    let mut depth = 0;
    let mut i = 0;
    while i < text.len() {
        if text[i..].starts_with(open) && (nested || depth == 0) {
            depth += 1;
            i += open.len();
        } else if text[i..].starts_with(close) {
            depth -= 1;
            i += close.len();
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    text.len()
}

/// Where the string at the start of `text`, opened by `delimiter`, ends.
fn string_end(text: &[u8], delimiter: &[u8], multiline: bool) -> usize {
    let escapes = delimiter.len() == 1;
    let mut i = delimiter.len();
    while i < text.len() {
        if escapes && text[i] == b'\\' {
            i += 2;
        } else if text[i..].starts_with(delimiter) {
            return i + delimiter.len();
        } else if escapes && !multiline && delimiter != b"`" && text[i] == b'\n' {
            // An unclosed one-line string ends with its line.
            return i;
        } else {
            i += 1;
        }
    }
    text.len()
}

/// The length of the raw string `r"…"` / `r#"…"#` at the start of `text`.
fn raw_string_end(text: &[u8]) -> Option<usize> {
    let rest = text
        .strip_prefix(b"r")
        .or_else(|| text.strip_prefix(b"br"))?;
    let skipped = text.len() - rest.len();
    let hashes = rest.iter().take_while(|&&b| b == b'#').count();
    if rest.get(hashes) != Some(&b'"') {
        return None;
    }
    let mut close = vec![b'"'];
    close.extend(std::iter::repeat_n(b'#', hashes));
    let body = &rest[hashes + 1..];
    let end = body
        .windows(close.len())
        .position(|w| w == close.as_slice())
        .map_or(body.len(), |p| p + close.len());
    Some(skipped + hashes + 1 + end)
}

/// The Swift string at the start of `text`: its length, and its bytes with
/// everything blanked but the code in its interpolations.
fn swift_string(text: &[u8]) -> Option<(usize, Vec<u8>)> {
    let hashes = text.iter().take_while(|&&b| b == b'#').count();
    let quotes: &[u8] = if text[hashes..].starts_with(b"\"\"\"") {
        b"\"\"\""
    } else if text[hashes..].starts_with(b"\"") {
        b"\""
    } else {
        return None;
    };
    let marks = vec![b'#'; hashes];
    let close = [quotes, &marks].concat();
    let escape = [b"\\", marks.as_slice()].concat();
    let blank = |b: u8| if b == b'\n' { b'\n' } else { b' ' };
    let mut i = hashes + quotes.len();
    let mut out = vec![b' '; i];
    while i < text.len() {
        let rest = &text[i..];
        if rest.starts_with(&close) {
            out.resize(out.len() + close.len(), b' ');
            return Some((i + close.len(), out));
        }
        if !rest.starts_with(&escape) {
            if rest[0] == b'\n' && quotes.len() == 1 {
                // An unclosed one-line string ends with its line.
                break;
            }
            out.push(blank(rest[0]));
            i += 1;
            continue;
        }
        // Past the escape and the character it's for.
        let after = (i + escape.len() + 1).min(text.len());
        out.extend(text[i..after].iter().map(|&b| blank(b)));
        let interpolates = text.get(i + escape.len()) == Some(&b'(');
        i = after;
        if !interpolates {
            continue;
        }
        let mut depth = 1;
        while i < text.len() {
            if let Some((end, code)) = swift_string(&text[i..]) {
                out.extend(code);
                i += end;
                continue;
            }
            match text[i] {
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            out.push(if depth == 0 { b' ' } else { text[i] });
            i += 1;
            if depth == 0 {
                break;
            }
        }
    }
    Some((i, out))
}

pub fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token<'a> {
    Ident(&'a str),
    /// A string literal, quotes and all.
    Str(&'a str),
    Punct(char),
}

/// Splits code (stripped of comments) into identifiers, strings and
/// punctuation, skipping white space and numbers. `quotes` are the
/// characters that open strings kept by `strip`.
pub fn tokens<'a>(code: &'a str, quotes: &[u8]) -> Vec<Token<'a>> {
    let bytes = code.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
        } else if quotes.contains(&b) {
            let end = i + string_end(&bytes[i..], &[b], false);
            out.push(Token::Str(&code[i..end]));
            i = end;
        } else if b.is_ascii_digit() {
            while i < bytes.len() && is_ident_byte(bytes[i]) {
                i += 1;
            }
        } else if is_ident_byte(b) {
            let start = i;
            while i < bytes.len() && is_ident_byte(bytes[i]) {
                i += 1;
            }
            out.push(Token::Ident(&code[start..i]));
        } else {
            let c = code[i..].chars().next().unwrap_or(' ');
            out.push(Token::Punct(c));
            i += c.len_utf8();
        }
    }
    out
}

/// A string token's text without its quotes.
pub fn unquote(literal: &str) -> &str {
    let inner = literal
        .get(1..literal.len().saturating_sub(1))
        .unwrap_or("");
    if literal.len() >= 2 { inner } else { "" }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUST: Syntax = Syntax {
        line_comments: &["//"],
        block_comments: &[("/*", "*/")],
        nested: true,
        strings: &["\""],
        char_literals: true,
        raw_strings: true,
        multiline_strings: true,
        swift_strings: false,
    };

    #[test]
    fn strips_comments_and_strings_keeping_lines() {
        let code = "use a::b; // use c::d\n/* x /* y */ z */ let s = \"crate::e\";\nlet c = '\"'; fn f<'a>() {}\nr#\"crate::g\"#";
        let stripped = strip(code, &RUST, false);
        assert_eq!(stripped.lines().count(), code.lines().count());
        assert!(stripped.contains("use a::b;"));
        assert!(!stripped.contains("c::d"));
        assert!(!stripped.contains("crate::e"));
        assert!(!stripped.contains("crate::g"));
        assert!(stripped.contains("fn f<'a>()"));
        assert!(stripped.contains("let s ="));
        // A string over several lines hides what's in it.
        let multiline = strip(
            "let t = \"\\\nuse crate::x;\n\";\nuse crate::y;",
            &RUST,
            false,
        );
        assert!(!multiline.contains("crate::x"));
        assert!(multiline.contains("crate::y"));
    }

    #[test]
    fn keeps_the_code_in_swift_strings() {
        let blanked = |code: &str| {
            let stripped = strip(code, &crate::arch::swift::SYNTAX, false);
            assert_eq!(stripped.len(), code.len(), "{code}");
            stripped.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        assert_eq!(blanked(r#"a("x \(b.c("y", d)) z") e"#), "a( b.c( , d) ) e");
        assert_eq!(blanked("\"\"\"\nsay \"hi\" {\n\"\"\" a"), "a");
        assert_eq!(blanked("#\"a \\\" \\(no) \\#(yes)\"# b"), "yes b");
        assert_eq!(blanked("\"\\\"{\" a // \"\nb"), "a b");
        assert_eq!(blanked("\"open {\nb"), "b");
        assert_eq!(blanked("#if os(macOS)"), "#if os(macOS)");
    }

    #[test]
    fn keeps_strings_when_asked() {
        let syntax = Syntax {
            line_comments: &["//"],
            block_comments: &[("/*", "*/")],
            nested: false,
            strings: &["\"", "'", "`"],
            char_literals: false,
            raw_strings: false,
            multiline_strings: false,
            swift_strings: false,
        };
        let code = "import x from './x'; // import y from './y'\n";
        let stripped = strip(code, &syntax, true);
        let tokens = tokens(&stripped, b"\"'`");
        assert!(tokens.contains(&Token::Str("'./x'")));
        assert!(!stripped.contains("./y"));
    }
}
