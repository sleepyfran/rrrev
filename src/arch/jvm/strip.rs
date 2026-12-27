//! Blanks what isn't code in Kotlin and Java. Its own rather than `lex`'s,
//! for the code inside Kotlin's `"${…}"`, which can hold strings itself, and
//! names in backticks.

use crate::arch::lex::is_ident_byte;

/// How deep strings inside strings are followed.
const DEEPEST: usize = 32;

/// A file's text with what isn't code blanked, both the same length as it.
pub(super) struct Stripped {
    /// No comments, and each string a pair of parentheses around the code
    /// it holds, so it still counts as one value. A name in backticks is one
    /// word, whatever is in it.
    pub code: String,
    /// Only the comments blanked: what signatures are read from.
    pub shown: String,
}

pub(super) fn strip(text: &str, kotlin: bool) -> Stripped {
    let mut s = Stripper {
        text: text.as_bytes(),
        code: text.as_bytes().to_vec(),
        shown: text.as_bytes().to_vec(),
        kotlin,
    };
    if text.starts_with('\u{feff}') {
        s.blank(0, 3, true);
    }
    s.scan(0, 0);
    let string = |b: Vec<u8>| {
        String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
    };
    Stripped {
        code: string(s.code),
        shown: string(s.shown),
    }
}

struct Stripper<'a> {
    text: &'a [u8],
    code: Vec<u8>,
    shown: Vec<u8>,
    kotlin: bool,
}

impl Stripper<'_> {
    fn at(&self, i: usize, what: &[u8]) -> bool {
        self.text.get(i..).is_some_and(|t| t.starts_with(what))
    }

    fn blank(&mut self, from: usize, to: usize, comment: bool) {
        for i in from..to.min(self.text.len()) {
            if self.text[i] != b'\n' {
                self.code[i] = b' ';
                if comment {
                    self.shown[i] = b' ';
                }
            }
        }
    }

    /// Goes over code from `i`: to the end, or, inside `depth` strings, to
    /// the `}` that ends the interpolation.
    fn scan(&mut self, mut i: usize, depth: usize) -> usize {
        let mut braces = 0;
        while i < self.text.len() {
            match self.text[i] {
                b'/' if self.at(i, b"//") => {
                    let end = self.line_end(i);
                    self.blank(i, end, true);
                    i = end;
                }
                b'/' if self.at(i, b"/*") => {
                    let end = self.comment_end(i);
                    self.blank(i, end, true);
                    i = end;
                }
                b'"' => i = self.string(i, depth),
                b'\'' => i = self.character(i),
                b'`' if self.kotlin => i = self.quoted_name(i),
                b'}' if depth > 0 && braces == 0 => return i,
                b => {
                    match b {
                        b'{' => braces += 1,
                        b'}' => braces -= 1,
                        _ => {}
                    }
                    i += 1;
                }
            }
        }
        self.text.len()
    }

    fn line_end(&self, i: usize) -> usize {
        self.text[i..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(self.text.len(), |p| i + p)
    }

    /// Kotlin's comments nest, Java's don't.
    fn comment_end(&self, mut i: usize) -> usize {
        let mut depth = 0;
        while i < self.text.len() {
            if self.at(i, b"/*") && (self.kotlin || depth == 0) {
                depth += 1;
                i += 2;
            } else if self.at(i, b"*/") {
                depth -= 1;
                i += 2;
                if depth == 0 {
                    return i;
                }
            } else {
                i += 1;
            }
        }
        self.text.len()
    }

    /// Past the escape at `i`, which can't go over the line's end.
    fn escape_end(&self, i: usize) -> usize {
        match self.text.get(i + 1) {
            Some(b'\n') | None => i + 1,
            Some(_) => i + 2,
        }
    }

    fn character(&mut self, start: usize) -> usize {
        let mut i = start + 1;
        while i < self.text.len() && self.text[i] != b'\n' {
            match self.text[i] {
                b'\\' => i = self.escape_end(i),
                b'\'' => {
                    self.blank(start, i + 1, false);
                    self.code[start] = b'(';
                    self.code[i] = b')';
                    return i + 1;
                }
                _ => i += 1,
            }
        }
        self.blank(start, i, false);
        i
    }

    fn quoted_name(&mut self, start: usize) -> usize {
        let line = &self.text[start + 1..self.line_end(start)];
        let Some(len) = line.iter().position(|&b| b == b'`') else {
            self.blank(start, start + 1, false);
            return start + 1;
        };
        let end = start + len + 2;
        for b in &mut self.code[start..end] {
            if !is_ident_byte(*b) {
                *b = b'_';
            }
        }
        end
    }

    /// The string at `start`, over several lines with three quotes. An
    /// unclosed one ends with its line, or the file.
    fn string(&mut self, start: usize, depth: usize) -> usize {
        let long = self.at(start, b"\"\"\"");
        let quotes: &[u8] = if long { b"\"\"\"" } else { b"\"" };
        // `$$"…"` is a string where it takes two dollars to put code in.
        let marks = self.text[..start]
            .iter()
            .rev()
            .take_while(|&&b| b == b'$' && self.kotlin)
            .count();
        let mut i = start + quotes.len();
        self.blank(start - marks, i, false);
        let marks = marks.max(1);
        while i < self.text.len() {
            let b = self.text[i];
            if self.at(i, quotes) {
                let mut end = i + quotes.len();
                // Quotes just before the closing ones are the string's.
                while long && self.kotlin && self.at(end, b"\"") {
                    end += 1;
                }
                self.blank(i, end, false);
                self.code[start] = b'(';
                self.code[end - 1] = b')';
                return end;
            }
            if b == b'\n' && !long {
                return i;
            }
            let mut next = i + 1;
            if b == b'\\' && !(long && self.kotlin) {
                next = self.escape_end(i);
            } else if b == b'$' && self.kotlin {
                let dollars = self.text[i..].iter().take_while(|&&b| b == b'$').count();
                next = i + dollars;
                if dollars >= marks {
                    if self.at(next, b"{") && depth < DEEPEST {
                        self.blank(i, next + 1, false);
                        let end = self.scan(next + 1, depth + 1);
                        self.blank(end, end + 1, false);
                        i = (end + 1).min(self.text.len());
                        continue;
                    }
                    let name = self.text[next..]
                        .iter()
                        .take_while(|&&b| is_ident_byte(b))
                        .count();
                    if name > 0 && !self.text[next].is_ascii_digit() {
                        self.blank(i, next, false);
                        i = next + name;
                        continue;
                    }
                }
            }
            self.blank(i, next, false);
            i = next;
        }
        self.text.len()
    }
}
