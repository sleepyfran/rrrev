//! C#'s comments, strings and preprocessor lines blanked out, keeping every
//! byte's place. C# has too many kinds of string for the shared lexer, and
//! the code inside `$"…{code}…"` is still code.

/// How deep strings inside strings' code are followed; past it they're
/// blanked whole.
const MAX_DEPTH: usize = 32;

/// `text` with comments, preprocessor lines and (unless `keep_strings`)
/// strings turned into spaces. The code in an interpolated string stays, in
/// parentheses where its braces were, so it can't be taken for a block.
pub fn strip(text: &str, keep_strings: bool) -> String {
    let mut s = Stripper {
        text: text.as_bytes(),
        out: Vec::with_capacity(text.len()),
        keep_strings,
        directives: Vec::new(),
    };
    let mut i = 0;
    while i < s.text.len() {
        i = s.step(i, 0);
    }
    s.drop_unbalanced_branches();
    String::from_utf8(s.out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

struct Stripper<'a> {
    text: &'a [u8],
    out: Vec<u8>,
    keep_strings: bool,
    /// The `#if`, `#elif`, `#else` and `#endif` lines: which, and where
    /// each starts and ends.
    directives: Vec<(Directive, usize, usize)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Directive {
    If,
    Else,
    End,
}

impl Stripper<'_> {
    fn blank(&mut self, to: usize) {
        let from = self.out.len();
        let line_break = |&b: &u8| if b == b'\n' { b'\n' } else { b' ' };
        self.out.extend(self.text[from..to].iter().map(line_break));
    }

    /// Blanks up to `to`, part of a string, unless strings are kept.
    fn string(&mut self, to: usize) {
        if self.keep_strings {
            let from = self.out.len();
            self.out.extend_from_slice(&self.text[from..to]);
        } else {
            self.blank(to);
        }
    }

    fn line_end(&self, i: usize) -> usize {
        let rest = &self.text[i..];
        i + rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len())
    }

    /// Reads the comment, string or byte of code at `i`, and says where the
    /// next one starts. `out` always reaches as far as what's been read.
    fn step(&mut self, i: usize, depth: usize) -> usize {
        let rest = &self.text[i..];
        let end = if rest.starts_with(b"//") {
            self.line_end(i)
        } else if rest.starts_with(b"/*") {
            rest[2..]
                .windows(2)
                .position(|w| w == b"*/")
                .map_or(self.text.len(), |p| i + p + 4)
        } else if rest[0] == b'#' && depth == 0 && self.starts_line(i) {
            let end = self.line_end(i);
            self.directive(i, end);
            end
        } else if let Some(end) = char_end(rest) {
            self.string(i + end);
            return i + end;
        } else if let Some(open) = Open::at(rest) {
            return self.string_at(i, &open, depth);
        } else {
            self.out.push(rest[0]);
            return i + 1;
        };
        self.blank(end);
        end
    }

    fn starts_line(&self, i: usize) -> bool {
        self.text[..i]
            .iter()
            .rev()
            .take_while(|&&b| b != b'\n')
            // A byte order mark can come before the first line.
            .all(|&b| b.is_ascii_whitespace() || b >= 0x80)
    }

    fn directive(&mut self, start: usize, end: usize) {
        let line = &self.text[start + 1..end];
        let word: Vec<u8> = line
            .iter()
            .copied()
            .skip_while(u8::is_ascii_whitespace)
            .take_while(u8::is_ascii_alphabetic)
            .collect();
        let kind = match word.as_slice() {
            b"if" => Directive::If,
            b"elif" | b"else" => Directive::Else,
            b"endif" => Directive::End,
            _ => return,
        };
        self.directives.push((kind, start, end));
    }

    /// The string at `i`, opened by `open`.
    fn string_at(&mut self, i: usize, open: &Open, depth: usize) -> usize {
        let mut i = i + open.len;
        self.string(i);
        while i < self.text.len() {
            let rest = &self.text[i..];
            if rest[0] == b'"' {
                let quotes = run(rest, b'"');
                if open.verbatim && quotes >= 2 {
                    // `""` is a quote.
                    i += 2;
                } else if quotes >= open.quotes {
                    // A raw string can end with quotes of its own.
                    let len = if open.quotes >= 3 { quotes } else { 1 };
                    self.string(i + len);
                    return i + len;
                } else {
                    i += quotes;
                }
            } else if rest[0] == b'\\' && open.escapes() {
                i = (i + 2).min(self.text.len());
            } else if rest[0] == b'\n' && open.escapes() {
                // An unclosed one-line string ends with its line.
                return i;
            } else if rest[0] == b'{' && open.dollars > 0 {
                let braces = run(rest, b'{');
                let opens = if open.quotes >= 3 {
                    braces >= open.dollars
                } else {
                    // `{{` is a brace.
                    braces % 2 == 1
                };
                i += braces;
                self.string(i);
                if opens && depth < MAX_DEPTH {
                    i = self.hole(i, open, depth);
                }
                continue;
            } else {
                i += 1;
            }
            self.string(i);
        }
        i
    }

    /// The code from `i` to the `}` that ends it.
    fn hole(&mut self, mut i: usize, open: &Open, depth: usize) -> usize {
        self.parenthesis(b'(');
        let mut nested = 0i32;
        while i < self.text.len() {
            match self.text[i] {
                b'(' | b'[' | b'{' => nested += 1,
                b')' | b']' => nested -= 1,
                b'}' if nested <= 0 => {
                    let closes = if open.quotes >= 3 { open.dollars } else { 1 };
                    i += run(&self.text[i..], b'}').min(closes);
                    self.string(i);
                    self.parenthesis(b')');
                    return i;
                }
                b'}' => nested -= 1,
                b':' if nested <= 0 => {
                    // A format, like `:yyyy-MM-dd`.
                    let rest = &self.text[i..];
                    let end = rest
                        .iter()
                        .position(|&b| matches!(b, b'}' | b'"' | b'\n'))
                        .unwrap_or(rest.len());
                    i += end;
                    self.string(i);
                    if self.text.get(i) != Some(&b'}') {
                        return i;
                    }
                    continue;
                }
                // The string's end where the code has none: it's cut off.
                b'\n' if open.escapes() && nested <= 0 && !self.closes_later(i) => return i,
                _ => {}
            }
            i = self.step(i, depth + 1);
        }
        i
    }

    /// Whether a `}` comes before the next `;`.
    fn closes_later(&self, i: usize) -> bool {
        self.text[i..].iter().find(|b| matches!(b, b'}' | b';')) == Some(&b'}')
    }

    /// Turns the last byte written, a brace, into `with`.
    fn parenthesis(&mut self, with: u8) {
        if !self.keep_strings
            && let Some(last) = self.out.last_mut()
        {
            *last = with;
        }
    }

    /// `#if` and `#else` can each open the same block, which would leave
    /// one of them open: blanks the later branches whose brackets don't
    /// pair up.
    fn drop_unbalanced_branches(&mut self) {
        // Per `#if` around, where the branch being read starts, when it
        // isn't the first.
        let mut groups: Vec<Option<usize>> = Vec::new();
        for &(kind, start, end) in &self.directives {
            if kind == Directive::If {
                groups.push(None);
                continue;
            }
            let Some(branch) = groups.last_mut() else {
                continue;
            };
            if let Some(from) = *branch {
                let (mut depth, mut lowest) = (0i32, 0);
                for b in &self.out[from..start] {
                    match b {
                        b'(' | b'[' | b'{' => depth += 1,
                        b')' | b']' | b'}' => depth -= 1,
                        _ => {}
                    }
                    lowest = lowest.min(depth);
                }
                if depth != 0 || lowest < 0 {
                    for b in &mut self.out[from..start] {
                        if *b != b'\n' {
                            *b = b' ';
                        }
                    }
                }
            }
            if kind == Directive::Else {
                *branch = Some(end);
            } else {
                groups.pop();
            }
        }
    }
}

/// How a string starts.
struct Open {
    /// The `$`s before it: how many braces open code in a raw string.
    dollars: usize,
    /// `@"…"`, with no escapes but `""`.
    verbatim: bool,
    /// Three or more in a raw string.
    quotes: usize,
    /// Everything up to its text.
    len: usize,
}

impl Open {
    fn at(text: &[u8]) -> Option<Open> {
        let marks = text.iter().take_while(|b| matches!(b, b'$' | b'@')).count();
        let quotes = run(&text[marks..], b'"');
        if quotes == 0 {
            return None;
        }
        let verbatim = text[..marks].contains(&b'@');
        // `""` is an empty string.
        let quotes = if verbatim || quotes < 3 { 1 } else { quotes };
        Some(Open {
            dollars: text[..marks].iter().filter(|&&b| b == b'$').count(),
            verbatim,
            quotes,
            len: marks + quotes,
        })
    }

    /// Whether it's an ordinary string: one line, with backslash escapes.
    fn escapes(&self) -> bool {
        !self.verbatim && self.quotes == 1
    }
}

/// How many `byte`s `text` starts with.
fn run(text: &[u8], byte: u8) -> usize {
    text.iter().take_while(|&&b| b == byte).count()
}

/// The length of the character literal at the start of `text`.
fn char_end(text: &[u8]) -> Option<usize> {
    if text[0] != b'\'' {
        return None;
    }
    // The first character can be a quote, after a backslash.
    let from = if text.get(1) == Some(&b'\\') { 3 } else { 2 };
    // The longest is `'\U0001F600'`; one character takes four bytes at most.
    text.iter()
        .enumerate()
        .take(12)
        .skip(from)
        .take_while(|(_, b)| **b != b'\n')
        .find(|(_, b)| **b == b'\'')
        .map(|(i, _)| i + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(code: &str) -> String {
        let stripped = strip(code, false);
        assert_eq!(stripped.len(), code.len(), "{code}");
        assert_eq!(strip(code, true).len(), code.len(), "{code}");
        assert_eq!(
            stripped.matches('\n').count(),
            code.matches('\n').count(),
            "{code}"
        );
        stripped.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn blanks_comments_and_every_kind_of_string() {
        for (code, left) in [
            ("a // b \"\nc /* d ' */ e", "a c e"),
            (r#"a("x \" y") b"#, "a( ) b"),
            (r#"a @"c:\" b"#, "a b"),
            (r#"a @"say ""hi"" {b}" c"#, "a c"),
            ("a @\"one\ntwo\" b", "a b"),
            (r#"a '"' b '\'' c '\\' d 'é' e"#, "a b c d e"),
            ("a \"open {\nb", "a b"),
            ("a \"\" b", "a b"),
            ("a \"\"\"say \"hi\" {b}\"\"\" c", "a c"),
            ("a \"\"\"\"\n\"\"\" b\n\"\"\"\" c", "a c"),
            ("@class", "@class"),
        ] {
            assert_eq!(words(code), left, "{code}");
        }
    }

    #[test]
    fn keeps_the_code_in_interpolated_strings() {
        for (code, left) in [
            (r#"a $"x {b.C("y", d):N2} z" e"#, "a (b.C( , d) ) e"),
            (r#"$"{{no}} {{{yes}}} {a}{b}""#, "(yes) (a)(b)"),
            (r#"$@"c:\{a}\""b{c}" d"#, "(a) (c) d"),
            (r#"@$"{a}" b"#, "(a) b"),
            (r#"$"{(a ? "b" : $"{c}")}" d"#, "((a ? : (c) )) d"),
            ("$\"\"\"{a} \"b\" {{c}}\"\"\" d", "(a) (c) d"),
            ("$$\"\"\"{a} {{b}}\"\"\" d", "(b ) d"),
            ("$\"{a\nb; c", "(a b; c"),
        ] {
            assert_eq!(words(code), left, "{code}");
        }
    }

    #[test]
    fn preprocessor_lines_go_and_branches_stay_balanced() {
        assert_eq!(words("#region Don't \"\na\n  #endregion\nb"), "a b");
        assert_eq!(words("#if A\na();\n#else\nb();\n#endif\nc"), "a(); b(); c");
        assert_eq!(
            words("#if A\nclass A {\n#elif B\nclass B {\n#else\nclass C {\n#endif\n}"),
            "class A { }"
        );
        assert_eq!(words("#endif\n#else\n#if"), "");
    }

    #[test]
    fn odd_input_is_fine() {
        for code in [
            "",
            "'",
            "'\\",
            "\"",
            "\"\\",
            "$",
            "$\"{",
            "$\"{a:",
            "@\"",
            "$$\"\"\"{{",
            "/*",
            "/",
            "#",
            "é'é",
            "\"é",
        ] {
            words(code);
        }
        words(&"$\"{".repeat(5000));
    }
}
