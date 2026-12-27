//! Splits Ruby into tokens. Ruby needs more than the shared lexing: whether
//! `/`, `%`, `?` and `<<` start a literal depends on what comes before them,
//! heredocs put a string's text on the lines below it, and the code in
//! `"#{…}"` is still code.

use std::collections::HashSet;

use crate::arch::lex::is_ident_byte;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A method or a variable: `save!`, and after `def` also `name=` and `<=>`.
    Name,
    Const,
    Keyword,
    /// `to:`, without the colon.
    Label,
    /// `:to`, colon and all.
    Symbol,
    /// A string with no code in it, quotes and all.
    Str,
    /// Numbers, other strings, regular expressions, `@name` and `$name`.
    Literal,
    Op,
    /// A statement's end: a line break that doesn't carry on, or `;`. It's
    /// placed right after the code, or after the heredocs opened in it.
    Newline,
}

#[derive(Debug, Clone, Copy)]
pub struct Tok<'a> {
    pub kind: Kind,
    /// As written, but `(` and `)` for the `#{` and `}` around code in a
    /// string.
    pub text: &'a str,
    pub start: usize,
    pub end: usize,
    /// Whether an expression starts here, rather than going on: where `if`
    /// opens a block instead of following a statement.
    pub begins: bool,
}

/// What the tokens so far make of the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    /// A value has to come.
    Operator,
    /// A value just ended, so an operator comes.
    Value,
    /// A method's name, perhaps: its first argument or an operator.
    Call,
    /// `def` and the like: a method's name comes.
    Def,
    /// `.`: a method's name comes too.
    Dot,
}

struct Heredoc<'a> {
    id: &'a str,
    /// Whether `#{…}` in it is code.
    code: bool,
    /// Whether the closing line can be indented.
    indented: bool,
}

struct Lexer<'a> {
    text: &'a str,
    bytes: &'a [u8],
    i: usize,
    /// Where to stop: the text's end, or the heredoc's being read.
    limit: usize,
    toks: Vec<Tok<'a>>,
    /// Where the last token ends, which isn't the last of `toks` when that
    /// is code in a string.
    end: usize,
    after: After,
    /// How many names are still to come after `def`, `undef` or `alias`.
    names: u8,
    /// Whether a `def`'s name is coming, which can end in `=`.
    defining: bool,
    /// How many brackets are open in a `def`'s parameters, while in them.
    params: Option<usize>,
    /// The heredocs whose text starts on the next line.
    heredocs: Vec<Heredoc<'a>>,
    /// Names assigned so far: variables, which take no arguments.
    variables: HashSet<&'a str>,
    /// How many `#{` it's in.
    depth: usize,
}

const KEYWORDS: &[&str] = &[
    "BEGIN", "END", "alias", "and", "begin", "break", "case", "class", "def", "do", "else",
    "elsif", "end", "ensure", "false", "for", "if", "in", "module", "next", "nil", "not", "or",
    "redo", "rescue", "retry", "return", "self", "then", "true", "undef", "unless", "until",
    "when", "while",
];

/// Methods named with punctuation, longest first.
const OPERATOR_METHODS: &[&str] = &[
    "[]=", "<=>", "===", "[]", "**", "==", "=~", "!~", "!=", "<<", ">>", "<=", ">=", "+@", "-@",
    "~@", "!@", "+", "-", "*", "/", "%", "<", ">", "&", "|", "^", "~", "`", "!",
];

const OPERATORS: &[&str] = &[
    "**=", "<=>", "===", "...", "<<=", ">>=", "&&=", "||=", "**", "==", "=~", "=>", "!=", "!~",
    "<<", ">>", "<=", ">=", "&&", "||", "&.", "..", "::", "->", "+=", "-=", "*=", "/=", "%=", "|=",
    "&=", "^=",
];

/// How many `#{` inside each other are read: more is no real code, and each
/// one is a call deeper.
const MAX_DEPTH: usize = 40;

pub fn tokens(text: &str) -> Vec<Tok<'_>> {
    let mut lexer = Lexer {
        text,
        bytes: text.as_bytes(),
        i: 0,
        limit: text.len(),
        toks: Vec::new(),
        end: 0,
        after: After::Operator,
        names: 0,
        defining: false,
        params: None,
        heredocs: Vec::new(),
        variables: HashSet::new(),
        depth: 0,
    };
    lexer.code();
    lexer.toks
}

impl<'a> Lexer<'a> {
    fn at(&self, i: usize) -> u8 {
        if i < self.limit { self.bytes[i] } else { 0 }
    }

    fn rest(&self) -> &'a [u8] {
        self.bytes.get(self.i..self.limit).unwrap_or(&[])
    }

    fn push(&mut self, kind: Kind, start: usize, end: usize) {
        self.end = end;
        self.toks.push(Tok {
            kind,
            text: self.text.get(start..end).unwrap_or(""),
            start,
            end,
            begins: self.after == After::Operator,
        });
    }

    /// Whether there's white space before where it is.
    fn spaced(&self) -> bool {
        self.i == 0 || self.at(self.i - 1).is_ascii_whitespace()
    }

    /// Whether what's here can start a literal: always where a value has to
    /// come, and in `puts /x/`, but not in `a / b` or `a/b`.
    fn literal_can_start(&self) -> bool {
        match self.after {
            After::Operator => true,
            After::Call => self.spaced() && !self.at(self.i + 1).is_ascii_whitespace(),
            _ => false,
        }
    }

    fn line_start(&self) -> bool {
        self.i == 0 || self.bytes[self.i - 1] == b'\n'
    }

    /// Where the line that `i` is on ends, before its line break.
    fn line_end(&self, i: usize) -> usize {
        self.bytes[i.min(self.limit)..self.limit]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(self.limit, |p| i + p)
    }

    /// Reads code up to the end, or to the `}` that closes a `#{`.
    fn code(&mut self) {
        let mut braces = 0;
        while self.i < self.limit {
            let b = self.at(self.i);
            let next = self.at(self.i + 1);
            match b {
                b'\n' => self.line_break(),
                b'\\' if matches!(next, b'\n' | b'\r') => {
                    self.i = self.line_end(self.i) + 1;
                    self.heredoc_texts();
                }
                b'#' => self.i = self.line_end(self.i),
                b'=' if self.line_start() && self.rest().starts_with(b"=begin") => {
                    while self.i < self.limit && !self.rest().starts_with(b"=end") {
                        self.i = self.line_end(self.i) + 1;
                    }
                    self.i = self.line_end(self.i);
                }
                b'_' if self.line_start()
                    && self
                        .text
                        .get(self.i..self.line_end(self.i))
                        .map(str::trim_end)
                        == Some("__END__") =>
                {
                    self.i = self.limit
                }
                b'0'..=b'9' => self.number(),
                b'"' | b'\'' => self.string(1, b, b != b'\''),
                b'`' if !matches!(self.after, After::Def | After::Dot) => self.string(1, b, true),
                b'@' | b'$' => self.variable(),
                b':' => self.colon(),
                b'/' if self.literal_can_start()
                    && (self.after == After::Operator || self.regex_closes()) =>
                {
                    self.string(1, b, true)
                }
                b'%' if self.literal_can_start() && self.percent() => {}
                b'?' if self.literal_can_start() && self.character() => {}
                b'<' if next == b'<' && self.literal_can_start() && self.heredoc() => {}
                b';' => {
                    self.push(Kind::Newline, self.i, self.i + 1);
                    self.after = After::Operator;
                    self.i += 1;
                }
                _ if is_ident_byte(b) => self.word(),
                b'}' if self.depth > 0 && braces == 0 => return,
                _ if b.is_ascii_punctuation() => {
                    match b {
                        b'{' => braces += 1,
                        b'}' => braces -= 1,
                        _ => {}
                    }
                    self.operator();
                }
                _ => self.i += 1,
            }
        }
    }

    fn line_break(&mut self) {
        let last = self.toks.last().copied();
        let mut end = self.end;
        self.i += 1;
        if !self.heredocs.is_empty() {
            self.heredoc_texts();
            end = self.i.min(self.limit);
        }
        let carries_on = last.is_none_or(|t| match t.kind {
            Kind::Op => !matches!(t.text, ")" | "]" | "}" | "|" | ".." | "..."),
            Kind::Keyword => matches!(t.text, "and" | "or" | "not"),
            _ => false,
        });
        // A line can also go on with the next one's `.method`.
        let mut i = self.i;
        let chained = loop {
            while i < self.limit && self.at(i).is_ascii_whitespace() {
                i += 1;
            }
            if self.at(i) != b'#' {
                break match self.at(i) {
                    b'.' => self.at(i + 1) != b'.',
                    b'&' => self.at(i + 1) == b'.',
                    _ => false,
                };
            }
            i = self.line_end(i);
        };
        if !carries_on && !chained {
            self.push(Kind::Newline, end, end);
            self.after = After::Operator;
            self.names = 0;
            self.defining = false;
        }
    }

    /// Past the texts of the heredocs opened on the line before, reading
    /// the code in them.
    fn heredoc_texts(&mut self) {
        for heredoc in std::mem::take(&mut self.heredocs) {
            let Some((close, after)) = self.heredoc_close(self.i, &heredoc) else {
                continue;
            };
            if heredoc.code {
                let limit = std::mem::replace(&mut self.limit, close);
                while self.i < close {
                    match self.at(self.i) {
                        b'\\' => self.i += 2,
                        b'#' if self.at(self.i + 1) == b'{' => self.interpolation(),
                        _ => self.i += 1,
                    }
                }
                self.limit = limit;
            }
            self.i = after;
        }
    }

    /// Where the closing line of `heredoc` starts, and the line after it.
    fn heredoc_close(&self, from: usize, heredoc: &Heredoc) -> Option<(usize, usize)> {
        let mut start = from;
        while start < self.limit {
            let end = self.line_end(start);
            let mut line = &self.bytes[start..end];
            line = line.strip_suffix(b"\r").unwrap_or(line);
            if heredoc.indented {
                line = line.trim_ascii_start();
            }
            if line == heredoc.id.as_bytes() {
                return Some((start, (end + 1).min(self.limit)));
            }
            start = end + 1;
        }
        None
    }

    /// `<<~SQL`, `<<-SQL`, `<<SQL` or `<<~"SQL"`, when its text is below.
    fn heredoc(&mut self) -> bool {
        if self.toks.last().is_some_and(|t| t.text == "class") {
            return false;
        }
        let mut i = self.i + 2;
        let indented = matches!(self.at(i), b'~' | b'-');
        if indented {
            i += 1;
        }
        let quote = self.at(i);
        let (id, end) = if matches!(quote, b'"' | b'\'' | b'`') {
            let from = i + 1;
            let line = &self.bytes[from.min(self.limit)..self.line_end(from)];
            let Some(len) = line.iter().position(|&b| b == quote) else {
                return false;
            };
            (from..from + len, from + len + 1)
        } else {
            let mut end = i;
            while is_ident_byte(self.at(end)) {
                end += 1;
            }
            if end == i || quote.is_ascii_digit() {
                return false;
            }
            (i..end, end)
        };
        let heredoc = Heredoc {
            id: self.text.get(id).unwrap_or(""),
            code: quote != b'\'',
            indented,
        };
        if self
            .heredoc_close(self.line_end(end) + 1, &heredoc)
            .is_none()
        {
            return false;
        }
        self.heredocs.push(heredoc);
        self.push(Kind::Literal, self.i, end);
        self.after = After::Value;
        self.i = end;
        true
    }

    fn number(&mut self) {
        let start = self.i;
        while is_ident_byte(self.at(self.i))
            || self.at(self.i) == b'.' && self.at(self.i + 1).is_ascii_digit()
        {
            self.i += 1;
        }
        self.push(Kind::Literal, start, self.i);
        self.after = After::Value;
    }

    /// `@name`, `@@name`, `$name` and the likes of `$1` and `$/`.
    fn variable(&mut self) {
        let start = self.i;
        self.i += 1;
        if self.bytes[start] == b'@' {
            while self.at(self.i) == b'@' {
                self.i += 1;
            }
        } else if self.at(self.i) == b'-' || self.at(self.i).is_ascii_punctuation() {
            self.i += if self.at(self.i) == b'-' { 2 } else { 1 };
            if self.at(self.i - 1) != b'_' {
                self.i = self.i.min(self.limit);
                self.push(Kind::Literal, start, self.i);
                self.after = After::Value;
                return;
            }
        }
        while is_ident_byte(self.at(self.i)) {
            self.i += 1;
        }
        self.push(Kind::Literal, start, self.i);
        self.after = After::Value;
    }

    /// `::`, a symbol, or the `:` of `a ? b : c`.
    fn colon(&mut self) {
        let start = self.i;
        let next = self.at(start + 1);
        if next == b':' {
            self.push(Kind::Op, start, start + 2);
            self.after = After::Dot;
            self.i += 2;
            return;
        }
        if matches!(next, b'"' | b'\'') {
            self.string(2, next, next == b'"');
            return;
        }
        let mut end = start + 1;
        if is_ident_byte(next) && !next.is_ascii_digit() || matches!(next, b'@' | b'$') {
            while is_ident_byte(self.at(end)) || matches!(self.at(end), b'@' | b'$') {
                end += 1;
            }
            end += usize::from(self.marked(end) || self.assigns(end));
        } else if self.after != After::Value
            && let Some(op) = OPERATOR_METHODS
                .iter()
                .find(|op| self.bytes[end..self.limit].starts_with(op.as_bytes()))
        {
            end += op.len();
        }
        if end == start + 1 {
            self.push(Kind::Op, start, end);
            self.after = After::Operator;
        } else {
            self.push(Kind::Symbol, start, end);
            self.after = After::Value;
            self.name_read();
        }
        self.i = end;
    }

    /// Whether a name ending at `i` goes on with `?` or `!`, as in `save!`
    /// but not in `a!=b`.
    fn marked(&self, i: usize) -> bool {
        matches!(self.at(i), b'?' | b'!')
            && (self.at(i + 1) != b'=' || matches!(self.at(i + 2), b'=' | b'~' | b'>'))
    }

    /// Whether there's an `=` at `i` that isn't part of `==`, `=~` or `=>`.
    fn assigns(&self, i: usize) -> bool {
        self.at(i) == b'=' && !matches!(self.at(i + 1), b'=' | b'~' | b'>')
    }

    /// Counts a name after `def`, `undef` or `alias`, which takes two.
    fn name_read(&mut self) {
        self.names = self.names.saturating_sub(1);
        if self.names > 0 {
            self.after = After::Def;
        }
    }

    fn word(&mut self) {
        let start = self.i;
        let mut end = start;
        while is_ident_byte(self.at(end)) {
            end += 1;
        }
        let word = self.text.get(start..end).unwrap_or("");
        let constant = word.chars().next().is_some_and(char::is_uppercase);
        // After `def` and `.`, a keyword is a name like any other.
        let named = matches!(self.after, After::Def | After::Dot);
        let marked = self.marked(end) && (named || !constant);
        if marked {
            end += 1;
        }
        if self.at(end) == b':'
            && self.at(end + 1) != b':'
            && self.after != After::Dot
            && !self.defining
        {
            self.push(Kind::Label, start, end);
            self.after = After::Operator;
            self.i = end + 1;
            return;
        }
        if named {
            if self.defining {
                // `def self.name=(value)`
                self.defining = self.at(end) == b'.';
                if !self.defining && !marked && self.assigns(end) {
                    end += 1;
                }
                self.params = (!self.defining && self.at(end) == b'(').then_some(0);
            }
            let of_a_constant = self.toks.last().is_some_and(|t| t.text == "::");
            let constant = constant && !marked && (of_a_constant || self.at(end) == b'.');
            self.push(if constant { Kind::Const } else { Kind::Name }, start, end);
            let def = self.after == After::Def;
            self.after = if constant { After::Value } else { After::Call };
            if def {
                self.name_read();
            }
        } else if !marked && KEYWORDS.contains(&word) {
            self.push(Kind::Keyword, start, end);
            self.after = match word {
                "def" | "undef" | "alias" => {
                    self.names = if word == "alias" { 2 } else { 1 };
                    self.defining = word == "def";
                    After::Def
                }
                "end" | "self" | "true" | "false" | "nil" | "redo" | "retry" => After::Value,
                _ => After::Operator,
            };
        } else if constant {
            self.push(Kind::Const, start, end);
            self.after = After::Value;
        } else {
            self.push(Kind::Name, start, end);
            let mut next = end;
            while matches!(self.at(next), b' ' | b'\t') {
                next += 1;
            }
            if self.assigns(next) {
                self.variables.insert(word);
            }
            self.after = if self.variables.contains(word) {
                After::Value
            } else {
                After::Call
            };
        }
        self.i = end;
    }

    fn operator(&mut self) {
        let rest = self.rest();
        let start = self.i;
        if (self.after == After::Def || self.after == After::Dot && self.defining)
            && let Some(op) = OPERATOR_METHODS
                .iter()
                .find(|op| rest.starts_with(op.as_bytes()))
        {
            self.push(Kind::Name, start, start + op.len());
            self.i += op.len();
            self.after = After::Value;
            self.defining = false;
            self.name_read();
            return;
        }
        let len = OPERATORS
            .iter()
            .find(|op| rest.starts_with(op.as_bytes()))
            .map_or(1, |op| op.len());
        self.push(Kind::Op, start, start + len);
        self.after = match &rest[..len] {
            b")" | b"]" | b"}" => After::Value,
            b"." | b"&." => After::Dot,
            _ => After::Operator,
        };
        self.i += len;
        // A method's body can start right after its parameters.
        match (&mut self.params, rest[0]) {
            (Some(open), b'(') => *open += 1,
            (Some(1), b')') => {
                self.params = None;
                self.after = After::Operator;
            }
            (Some(open), b')') => *open = open.saturating_sub(1),
            _ => {}
        }
    }

    /// Whether the `/` here has another on its line, so `a /b` is no regex.
    fn regex_closes(&self) -> bool {
        self.bytes[self.i + 1..self.line_end(self.i)].contains(&b'/')
    }

    /// `%w[…]`, `%(…)` and the rest of them.
    fn percent(&mut self) -> bool {
        let letter = self.at(self.i + 1);
        let (open, len, code) = if letter.is_ascii_alphabetic() {
            if !b"wWiIqQrxs".contains(&letter) {
                return false;
            }
            (self.at(self.i + 2), 3, !b"wiqs".contains(&letter))
        } else {
            (letter, 2, true)
        };
        if !open.is_ascii_punctuation() {
            return false;
        }
        self.string(len, open, code);
        true
    }

    /// `?a` or `?\n`, unless it's the `?` of `a ?b : c`.
    fn character(&mut self) -> bool {
        let line = self.text.get(self.i + 1..self.line_end(self.i));
        let Some(first) = line.and_then(|l| l.chars().next()) else {
            return false;
        };
        let mut end = self.i + 1 + first.len_utf8();
        if first == '\\' {
            end += 1;
            while is_ident_byte(self.at(end)) || self.at(end) == b'-' {
                end += 1;
            }
        } else if first.is_ascii_whitespace() || is_ident_byte(self.at(end)) {
            return false;
        }
        if self.after == After::Call && self.bytes[self.i..self.line_end(self.i)].contains(&b':') {
            return false;
        }
        let end = end.min(self.limit);
        self.push(Kind::Literal, self.i, end);
        self.after = After::Value;
        self.i = end;
        true
    }

    /// The string, symbol or regular expression here, opened by `len`
    /// bytes, the last of them `open`. The `#{…}` in it is read when `code`.
    fn string(&mut self, len: usize, open: u8, code: bool) {
        let start = self.i;
        let at = self.toks.len();
        let quoted = len == 1 && matches!(open, b'"' | b'\'');
        self.push(if quoted { Kind::Str } else { Kind::Literal }, start, start);
        let close = match open {
            b'(' => b')',
            b'[' => b']',
            b'{' => b'}',
            b'<' => b'>',
            _ => open,
        };
        let mut depth = 0;
        self.i += len;
        while self.i < self.limit {
            let b = self.at(self.i);
            if b == b'\\' {
                self.i += 2;
            } else if b == close && depth == 0 {
                self.i += 1;
                break;
            } else if code && b == b'#' && self.at(self.i + 1) == b'{' {
                self.toks[at].kind = Kind::Literal;
                self.interpolation();
            } else {
                if b == close {
                    depth -= 1;
                } else if b == open {
                    depth += 1;
                }
                self.i += 1;
                if b == b'\n' {
                    self.heredoc_texts();
                }
            }
        }
        if open == b'/' || self.text[start..].starts_with("%r") {
            while self.at(self.i).is_ascii_alphabetic() {
                self.i += 1;
            }
        }
        self.i = self.i.min(self.limit);
        self.toks[at].end = self.i;
        self.end = self.i;
        self.toks[at].text = self.text.get(start..self.i).unwrap_or("");
        self.after = After::Value;
        // `"key": value`
        if quoted && self.at(self.i) == b':' && self.at(self.i + 1) != b':' {
            self.toks[at].kind = Kind::Label;
            self.after = After::Operator;
            self.i += 1;
        }
    }

    /// The `#{…}` here, as if it were `(…)`.
    fn interpolation(&mut self) {
        if self.depth >= MAX_DEPTH {
            self.i += 2;
            return;
        }
        let bracket = |text, start, end| Tok {
            kind: Kind::Op,
            text,
            start,
            end,
            begins: true,
        };
        self.toks.push(bracket("(", self.i, self.i + 2));
        self.i += 2;
        let after = std::mem::replace(&mut self.after, After::Operator);
        self.depth += 1;
        self.code();
        self.depth -= 1;
        self.after = after;
        let end = (self.i + 1).min(self.limit);
        self.toks.push(bracket(")", end.min(self.i), end));
        self.i = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names, constants and keywords left once strings are out.
    fn words(text: &str) -> String {
        tokens(text)
            .iter()
            .filter(|t| matches!(t.kind, Kind::Name | Kind::Const | Kind::Keyword))
            .map(|t| t.text)
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn strings_and_comments_are_no_code() {
        assert_eq!(words("a # B\n=begin\nC\n=end\nd"), "a d");
        assert_eq!(words("a \"B \\\" #{c \"D #{e}\"} F\" g"), "a c e g");
        assert_eq!(words("a '#{B}' g"), "a g");
        assert_eq!(words("%w[A #{B} [C]] + %(D #{e} (F)) + g"), "e g");
        assert_eq!(words("a :B, :b?, :[]=, :\"C #{d}\", e: 1, \"F\": 2"), "a d");
        assert_eq!(words("a `B #{c}`, $D, @e, @@f, $/, g"), "a c g");
        assert_eq!(words("a\n__END__\nB"), "a");
    }

    #[test]
    fn heredocs_hide_the_lines_below() {
        let text = "a(<<~ONE, <<-'TWO').b\n  C #{d}\n  ONE\n  E #{F}\n  TWO\ng <<H\nI\n  H\nH\nj";
        assert_eq!(words(text), "a b d g j");
        // Shifts and `class <<self` aren't heredocs.
        assert_eq!(words("a <<B\nc"), "a B c");
        assert_eq!(words("class <<self\nself\nend"), "class self self end");
    }

    #[test]
    fn slashes_and_the_like_are_told_apart() {
        assert_eq!(words("a = b / C / d"), "a b C d");
        assert_eq!(words("a = b/C/d"), "a b C d");
        assert_eq!(words("a /B/, c"), "a c");
        assert_eq!(words("a if b =~ /C #{d}\\/ E/i"), "a if b d");
        assert_eq!(words("n = 1\nn /2; B / 3"), "n n B");
        assert_eq!(words("a = b % C"), "a b C");
        assert_eq!(words("a = [?B, ?\\n, ?\", c ? D : E]"), "a c D E");
        assert_eq!(words("a ?b : C"), "a b C");
        assert_eq!(words("def a(b = (1)) /C/ end; d"), "def a b end d");
        assert_eq!(words("def /(o) = o\ndef `(c) = D"), "def / o o def ` c D");
    }

    #[test]
    fn names_keep_their_marks() {
        assert_eq!(words("a.b? && c! != d!=e"), "a b? c! d e");
        assert_eq!(words("def self.x=(v)\nend"), "def self x= v end");
        assert_eq!(words("alias end if\nx.class"), "alias end if x class");
    }

    #[test]
    fn odd_input_is_fine() {
        let whole = "é = <<~É\n #{ü ? \"ñ#{?é}\" : %w(ö)}\nÉ\ndef ß=(x) /é/ end $- :é? \\";
        for (at, _) in whole.char_indices() {
            tokens(&whole[..at]);
            tokens(&whole[at..]);
        }
        for text in [
            "", "\\", "\"\\", "%", "%w", "?", "?\\", ":", "$", "<<~", "<<~\"", "\"#{", "}",
        ] {
            tokens(text);
        }
        tokens(&"\"#{".repeat(100_000));
    }
}
