//! What one Ruby file has: the classes, modules and constants it declares,
//! the ones it names, the files it requires and the methods it defines.
//! Only the file's own text is read here; `ruby.rs` puts files together.

use std::collections::BTreeSet;

use super::lexer::{Kind, Tok, tokens};
use crate::arch::functions::Def;

/// `Foo::Bar`, or `::Foo::Bar` when `rooted`, as written in `scope`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Name {
    /// The class or module around, by index.
    pub scope: Option<usize>,
    pub rooted: bool,
    pub path: Vec<String>,
}

/// A `class` or `module` body.
#[derive(Debug)]
pub struct Scope {
    pub name: Name,
    pub class: bool,
    pub superclass: Option<Name>,
    /// What it includes and prepends, whose constants it can name.
    pub mixins: Vec<Name>,
    /// Whether it has code of its own, like methods.
    pub body: bool,
    pub constants: bool,
    /// Whether it has other classes or modules in it.
    pub nested: bool,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Require {
    pub path: String,
    pub relative: bool,
}

#[derive(Debug, Default)]
pub struct File {
    /// Outer ones first.
    pub scopes: Vec<Scope>,
    /// Constants given a value.
    pub constants: BTreeSet<Name>,
    pub names: BTreeSet<Name>,
    pub requires: BTreeSet<Require>,
    pub defs: Vec<Def>,
}

/// What an `end` closes.
#[derive(Debug)]
enum Block {
    Scope(usize),
    /// `class << self`
    Singleton,
    /// The block of `Point = Struct.new(:x) do`, whose methods are Point's.
    Value(String),
    /// A method, by its place in `defs`; none for one in another.
    Method(Option<usize>),
    /// `if`, `begin`, `do` and the rest.
    Code,
}

/// How deep the reader is, to tell where a statement ends.
type Depth = (usize, usize);

struct Reader<'a> {
    text: &'a str,
    toks: Vec<Tok<'a>>,
    file: File,
    blocks: Vec<Block>,
    /// How many brackets are open.
    brackets: usize,
    /// The methods found, and whether each one's end was.
    defs: Vec<(Def, bool)>,
    /// A `while` or `for` whose own `do` may still come.
    looping: Option<Depth>,
    /// A constant's name, while its value may still open a block.
    value: Option<(String, Depth)>,
    /// A class's first line or a constant's value, which don't count as
    /// the body of what's around.
    quiet: Option<Depth>,
    /// The `def x = …` methods being read, which end with their statement.
    endless: Vec<Depth>,
}

pub fn read(text: &str) -> File {
    let mut reader = Reader {
        text,
        toks: tokens(text),
        file: File::default(),
        blocks: Vec::new(),
        brackets: 0,
        defs: Vec::new(),
        looping: None,
        value: None,
        quiet: None,
        endless: Vec::new(),
    };
    reader.read();
    reader.file
}

/// The names `text` mentions in code. `mail.to = x` calls `to=`, and both
/// `map(&:to)` and `send(to:)` call `to`.
pub fn idents(text: &str) -> BTreeSet<String> {
    let toks = tokens(text);
    let mut names = BTreeSet::new();
    // Whether it's in a `def`'s parameters, whose labels call nothing.
    let mut params = false;
    for (i, t) in toks.iter().enumerate() {
        let before = i.checked_sub(1).map_or("", |p| toks[p].text);
        match t.kind {
            Kind::Name | Kind::Const => {
                names.insert(t.text.to_string());
                if matches!(before, "." | "&.")
                    && toks
                        .get(i + 1)
                        .is_some_and(|n| n.kind == Kind::Op && sets(n.text))
                {
                    names.insert(format!("{}=", t.text));
                }
            }
            Kind::Symbol if before == "&" => {
                names.insert(t.text.trim_start_matches(':').to_string());
            }
            Kind::Keyword if t.text == "def" => params = true,
            Kind::Newline => params = false,
            Kind::Op if t.text == ")" => params = false,
            // `send(to:)` is short for `send(to: to)`.
            Kind::Label
                if !params
                    && toks
                        .get(i + 1)
                        .is_none_or(|n| matches!(n.text, "," | ")" | "}")) =>
            {
                names.insert(t.text.to_string());
            }
            _ => {}
        }
    }
    names
}

/// `=`, `+=`, `||=` and the like.
fn sets(op: &str) -> bool {
    op.ends_with('=') && !matches!(op, "==" | "===" | "!=" | "<=" | ">=")
}

impl<'a> Reader<'a> {
    fn text(&self, i: usize) -> &'a str {
        self.toks.get(i).map_or("", |t| t.text)
    }

    fn kind(&self, i: usize) -> Option<Kind> {
        self.toks.get(i).map(|t| t.kind)
    }

    fn is_op(&self, i: usize, op: &str) -> bool {
        self.kind(i) == Some(Kind::Op) && self.text(i) == op
    }

    /// Whether nothing is between tokens `i` and `i + 1`.
    fn joined(&self, i: usize) -> bool {
        match (self.toks.get(i), self.toks.get(i + 1)) {
            (Some(a), Some(b)) => a.end == b.start,
            _ => false,
        }
    }

    fn depth(&self) -> Depth {
        (self.blocks.len(), self.brackets)
    }

    fn scope(&self) -> Option<usize> {
        self.blocks.iter().rev().find_map(|b| match b {
            Block::Scope(s) => Some(*s),
            _ => None,
        })
    }

    /// The constant path at `i`, like `Foo::Bar` or `::Foo`, and the token
    /// after it. The last part isn't a constant in `Foo::Bar(x)`.
    fn path(&self, mut i: usize) -> Option<(Name, usize)> {
        let rooted = self.is_op(i, "::");
        if rooted {
            i += 1;
        }
        let mut path = Vec::new();
        while self.kind(i) == Some(Kind::Const) {
            path.push(self.text(i).to_string());
            i += 1;
            let more =
                self.joined(i - 1) && self.is_op(i, "::") && self.kind(i + 1) == Some(Kind::Const);
            if !more {
                break;
            }
            i += 1;
        }
        let matched = i.checked_sub(path.len() * 2);
        if self.is_op(i, "(")
            && self.joined(i - 1)
            && matched.is_none_or(|before| self.text(before) != "in")
        {
            path.pop();
        }
        let name = Name {
            scope: self.scope(),
            rooted,
            path,
        };
        (!name.path.is_empty()).then_some((name, i))
    }

    fn read(&mut self) {
        let mut i = 0;
        while i < self.toks.len() {
            i = self.token(i).max(i + 1);
        }
        self.end_statement(self.text.len());
        self.file.defs = std::mem::take(&mut self.defs)
            .into_iter()
            .filter_map(|(def, ended)| ended.then_some(def))
            .collect();
    }

    /// Reads what's at `i`, and gives where to go on.
    fn token(&mut self, i: usize) -> usize {
        let t = self.toks[i];
        if t.kind == Kind::Newline {
            self.end_statement(t.start);
            return i + 1;
        }
        if t.kind == Kind::Keyword
            && let Some(next) = self.keyword(i)
        {
            return next;
        }
        let constant = t.kind == Kind::Const
            || self.is_op(i, "::") && (t.begins || i > 0 && !self.joined(i - 1));
        if constant
            && !matches!(self.kind(i.wrapping_sub(1)), Some(Kind::Op) if matches!(self.text(i - 1), "." | "&." | "::"))
        {
            if let Some(next) = self.assignment(i) {
                return next;
            }
            self.mark_body();
            let Some((name, next)) = self.path(i) else {
                return i + 1;
            };
            self.file.names.insert(name);
            return next;
        }
        if self.text(i) == "private_constant" && self.quiet.is_none() {
            self.quiet = Some(self.depth());
        }
        self.mark_body();
        match t.kind {
            Kind::Op => match t.text {
                "(" | "[" | "{" => self.brackets += 1,
                ")" | "]" | "}" => self.brackets = self.brackets.saturating_sub(1),
                _ => {}
            },
            Kind::Name if i == 0 || !self.is_op(i - 1, ".") => self.call(i),
            _ => {}
        }
        i + 1
    }

    /// Notes that the class or module directly around has code of its own.
    fn mark_body(&mut self) {
        if self.quiet.is_none()
            && let Some(Block::Scope(s)) = self.blocks.last()
        {
            self.file.scopes[*s].body = true;
        }
    }

    /// Closes what ends with its statement, at the byte `at`.
    fn end_statement(&mut self, at: usize) {
        while let Some(&depth) = self.endless.last()
            && depth >= self.depth()
        {
            self.endless.pop();
            self.close(at);
        }
        let depth = Some(self.depth());
        if self.looping == depth {
            self.looping = None;
        }
        if self.quiet >= depth {
            self.quiet = None;
        }
        if self.value.as_ref().is_some_and(|(_, d)| Some(*d) >= depth) {
            self.value = None;
        }
    }

    /// Closes the innermost block, which ends at the byte `at`.
    fn close(&mut self, at: usize) {
        if let Some(Block::Method(Some(def))) = self.blocks.pop() {
            let (def, ended) = &mut self.defs[def];
            def.text = self.text.get(def.start..at).unwrap_or("").trim_end().into();
            *ended = true;
        }
    }

    fn keyword(&mut self, i: usize) -> Option<usize> {
        let t = self.toks[i];
        match t.text {
            "end" => {
                self.close(t.end);
                // Without a line break since, as in `def x = y end`.
                while self.endless.last().is_some_and(|d| *d > self.depth()) {
                    self.endless.pop();
                }
            }
            "class" | "module" => return Some(self.scope_starts(i)),
            "def" => return Some(self.method_starts(i)),
            "if" | "unless" | "while" | "until" => {
                let jumped = i > 0 && matches!(self.text(i - 1), "return" | "break" | "next");
                if !t.begins || jumped && self.kind(i - 1) == Some(Kind::Keyword) {
                    return None;
                }
                self.mark_body();
                if matches!(t.text, "while" | "until") {
                    self.looping = Some(self.depth_inside());
                }
                self.blocks.push(Block::Code);
            }
            "for" => {
                self.mark_body();
                self.looping = Some(self.depth_inside());
                self.blocks.push(Block::Code);
            }
            "begin" | "case" => {
                self.mark_body();
                self.blocks.push(Block::Code);
            }
            "do" if self.looping == Some(self.depth()) => self.looping = None,
            "do" => {
                self.mark_body();
                let of_value = self
                    .value
                    .take_if(|(_, d)| *d == (self.blocks.len(), self.brackets));
                self.blocks.push(match of_value {
                    Some((name, _)) => Block::Value(name),
                    None => Block::Code,
                });
            }
            _ => return None,
        }
        Some(i + 1)
    }

    /// The depth in the block about to be opened.
    fn depth_inside(&self) -> Depth {
        (self.blocks.len() + 1, self.brackets)
    }

    /// The `class` or `module` at `i`.
    fn scope_starts(&mut self, i: usize) -> usize {
        if self.is_op(i + 1, "<<") {
            self.mark_body();
            self.blocks.push(Block::Singleton);
            return i + 2;
        }
        let Some((name, mut next)) = self.path(i + 1) else {
            self.blocks.push(Block::Code);
            return i + 1;
        };
        if let Some(Block::Scope(s)) = self.blocks.last() {
            self.file.scopes[*s].nested = true;
        }
        let class = self.text(i) == "class";
        let mut superclass = None;
        let inherits = class && self.is_op(next, "<");
        if inherits {
            next += 1;
            // Read out here: `class Mail < Mail` names the one outside.
            if let Some((name, after)) = self.path(next) {
                self.file.names.insert(name.clone());
                superclass = Some(name);
                next = after;
            }
        }
        self.blocks.push(Block::Scope(self.file.scopes.len()));
        self.file.scopes.push(Scope {
            name,
            class,
            // `class Point < Struct.new(:x)` is no less a class of its own.
            body: inherits,
            superclass,
            mixins: Vec::new(),
            constants: false,
            nested: false,
        });
        self.quiet = Some(self.depth());
        next
    }

    /// `LIMIT = 3`, `Foo::LIMIT ||= 3` or `A, B = 1, 2` at `i`.
    fn assignment(&mut self, i: usize) -> Option<usize> {
        let mut names = Vec::new();
        let mut next = i;
        loop {
            let (name, after) = self.path(next)?;
            names.push(name);
            next = after;
            if !(self.toks[i].begins && self.is_op(next, ",")) {
                break;
            }
            next += 1;
        }
        if !self.is_op(next, "=") && !self.is_op(next, "||=") {
            return None;
        }
        if self.quiet.is_none() {
            if let Some(Block::Scope(s)) = self.blocks.last() {
                self.file.scopes[*s].constants = true;
            }
            self.quiet = Some(self.depth());
        }
        if let ([name], "Struct" | "Class" | "Module" | "Data") =
            (names.as_slice(), self.text(next + 1))
            && let Some(last) = name.path.last()
        {
            self.value = Some((last.clone(), self.depth()));
        }
        self.file.constants.extend(names);
        Some(next + 1)
    }

    /// The calls that say something about other files or this scope.
    fn call(&mut self, i: usize) {
        let mut arg = i + 1;
        if self.is_op(arg, "(") {
            arg += 1;
        }
        match self.text(i) {
            call @ ("require" | "require_relative" | "autoload") => {
                if call == "autoload" {
                    arg += 2;
                }
                if self.kind(arg) == Some(Kind::Str) {
                    let text = self.text(arg);
                    self.file.requires.insert(Require {
                        path: text.trim_matches(['"', '\'']).to_string(),
                        relative: call == "require_relative",
                    });
                }
            }
            "include" | "prepend" => {
                let Some(Block::Scope(s)) = self.blocks.last() else {
                    return;
                };
                let s = *s;
                while let Some((name, next)) = self.path(arg) {
                    self.file.scopes[s].mixins.push(name);
                    if !self.is_op(next, ",") {
                        break;
                    }
                    arg = next + 1;
                }
            }
            _ => {}
        }
    }

    /// The type whose methods are being read, as it's shown: with the
    /// classes it's in, but not the modules, which are mostly the same for
    /// the whole file. And whether it's a class.
    fn owner(&self) -> Option<(String, bool)> {
        let mut parts: Vec<(String, bool)> = Vec::new();
        for block in &self.blocks {
            match block {
                Block::Scope(s) => {
                    let scope = &self.file.scopes[*s];
                    parts.push((scope.name.path.join("::"), scope.class));
                }
                Block::Value(name) => parts.push((name.clone(), true)),
                _ => {}
            }
        }
        let class = parts.last()?.1;
        let from = parts
            .iter()
            .position(|(_, class)| *class)
            .unwrap_or(parts.len() - 1);
        let names: Vec<String> = parts.drain(from..).map(|(name, _)| name).collect();
        Some((names.join("::"), class))
    }

    /// The `def` at `i`.
    fn method_starts(&mut self, i: usize) -> usize {
        self.mark_body();
        let nested = self.blocks.iter().any(|b| matches!(b, Block::Method(_)));
        let singleton = matches!(self.blocks.last(), Some(Block::Singleton));
        let mut at = i + 1;
        let mut receiver = None;
        if self.is_op(at + 1, ".") {
            receiver = Some(self.text(at));
            at += 2;
        }
        if !matches!(self.kind(at), Some(Kind::Name | Kind::Const)) {
            self.blocks.push(Block::Method(None));
            return i + 1;
        }
        let written = self.text(at);
        let (params, after) = self.params(at + 1);
        let endless = self.is_op(after, "=");
        let slot = (!nested).then_some(self.defs.len());
        if !nested {
            let owner = self.owner();
            let of_type = singleton || receiver.is_some();
            let builds = written == "initialize"
                && !of_type
                && owner.as_ref().is_some_and(|(_, class)| *class);
            let owner = match (receiver, owner) {
                (None | Some("self"), Some((owner, _))) => Some(owner),
                // `def Mail.build` in `class Mail`.
                (Some(r), Some((owner, _))) if owner.rsplit("::").next() == Some(r) => Some(owner),
                (Some(r), _) => Some(r.to_string()),
                (None, None) => None,
            };
            let mark = if of_type { "." } else { "#" };
            let qualified = match &owner {
                Some(owner) => format!("{owner}{mark}{written}"),
                None => written.to_string(),
            };
            let (name, shown) = match &owner {
                // A constructor is called as `Mail.new`.
                Some(owner) if builds => (
                    owner.rsplit("::").next().unwrap_or(owner).to_string(),
                    format!("{owner}.new"),
                ),
                _ => (written.to_string(), qualified.clone()),
            };
            let signature = if params.is_empty() {
                shown
            } else {
                format!("{shown}({params})")
            };
            self.defs.push((
                Def {
                    name,
                    qualified,
                    signature,
                    text: String::new(),
                    name_at: self.toks[at].start,
                    start: self.toks[i].start,
                },
                false,
            ));
        }
        self.blocks.push(Block::Method(slot));
        if endless {
            self.endless.push(self.depth());
        }
        at + 1
    }

    /// The parameters at `i`, in brackets or up to the line's end, on one
    /// line; and the token after them.
    fn params(&self, i: usize) -> (String, usize) {
        let bracketed = self.is_op(i, "(");
        if !bracketed && self.is_op(i, "=") {
            return (String::new(), i);
        }
        let from = i + usize::from(bracketed);
        let mut depth = 0usize;
        let mut to = from;
        while let Some(t) = self.toks.get(to) {
            match (t.kind, t.text) {
                (Kind::Newline, _) if !bracketed && depth == 0 => break,
                (Kind::Op, ")") if bracketed && depth == 0 => break,
                (Kind::Op, "(" | "[" | "{") => depth += 1,
                (Kind::Op, ")" | "]" | "}") => depth = depth.saturating_sub(1),
                _ => {}
            }
            to += 1;
        }
        if bracketed && to >= self.toks.len() {
            // Never closed.
            return (String::new(), i);
        }
        let mut out = String::new();
        let mut end = self.toks.get(from).map_or(0, |t| t.start);
        for t in &self.toks[from.min(to)..to] {
            // Code in a string comes with the string.
            if t.kind == Kind::Newline || t.start < end {
                continue;
            }
            if t.start > end && !out.ends_with(['(', '[']) && !matches!(t.text, ")" | "]" | ",") {
                out.push(' ');
            }
            out.push_str(t.text);
            end = t.end;
            if t.kind == Kind::Label {
                out.push(':');
                end += 1;
            }
        }
        let params = out.split_whitespace().collect::<Vec<_>>().join(" ");
        (params, to + usize::from(bracketed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signatures(text: &str) -> Vec<String> {
        read(text).defs.into_iter().map(|d| d.signature).collect()
    }

    #[test]
    fn reads_methods() {
        let text = r##"
module Post
  class Mail < Base
    LIMIT = 3
    Entry = Struct.new(:to) do
      def short? = to.size < 3
    end
    def greeting = "Hi #{to}!" # :nodoc:
    attr_reader :to

    def initialize(to, subject: "#{x} def y", # who
                   retries: [1, 2], **rest, &block)
      @to = to if to
    end

    def self.build(...) = new(...)
    def to=(value) @to = value end
    def ==(other)
      return false unless other
      while other.next? or
            other.last? do other = other.next end
      other.each do |o| def hidden; end end
    end
    def [] key, default = nil
      x = if key then 1 else 2 end
      begin; x; end while x
    end

    class << self
      private def open!
        <<~TEXT
          def no; end end
        TEXT
      end
    end
    def Mail.make; end
    def size = [ # :nodoc:
      1,
    ].sum do |x|
      x
    end
    def last; :end end
  end
  def helper(*) = "end"
  def self.go = <<~TEXT
    said #{x}
  TEXT
end
def main; Mail.new(1).class end
"##;
        assert_eq!(
            signatures(text),
            [
                "Mail::Entry#short?",
                "Mail#greeting",
                "Mail.new(to, subject: \"#{x} def y\", retries: [1, 2], **rest, &block)",
                "Mail.build(...)",
                "Mail#to=(value)",
                "Mail#==(other)",
                "Mail#[](key, default = nil)",
                "Mail.open!",
                "Mail.make",
                "Mail#size",
                "Mail#last",
                "Post#helper(*)",
                "Post.go",
                "main",
            ]
        );
        let defs = read(text).defs;
        for def in &defs {
            assert!(
                text[def.start..].starts_with(&def.text),
                "{}",
                def.signature
            );
            assert!(def.text.starts_with("def "), "{}", def.signature);
        }
        let new = &defs[2];
        assert_eq!(new.name, "Mail", "called by its class's name");
        assert_eq!(new.qualified, "Mail#initialize");
        assert!(text[new.name_at..].starts_with("initialize("));
        assert!(new.text.ends_with("@to = to if to\n    end"));
        assert!(defs[1].text.ends_with("!\""), "{}", defs[1].text);
        assert_eq!(defs[3].text, "def self.build(...) = new(...)");
        assert!(defs[9].text.ends_with("x\n    end"), "{}", defs[9].text);
        assert!(defs[12].text.ends_with("\n  TEXT"), "a heredoc counts");
        assert_eq!(defs[13].text, "def main; Mail.new(1).class end");
    }

    #[test]
    fn names_the_methods_called() {
        let names = idents(
            "a.to = 1; b == 2; c.d == 3; e(&:f!); :g; g: 1; h.i ||= \"j #{k}\" # l\ndef m(n:) o(p:, q: 1) end",
        );
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        assert_eq!(
            names,
            [
                "a", "b", "c", "d", "e", "f!", "h", "i", "i=", "k", "m", "o", "p", "to", "to="
            ]
        );
    }

    #[test]
    fn cut_off_input_is_fine() {
        let whole = "module É\n A, B = 1, 2\n class ::X::Y < Z(1); include A, ::B\n def ü.x=(a, b: \"é#{1}\") = (é)\n def y(a\n end\n while x do end end\nautoload :A, 'b'\nrequire(\"c\")";
        for (at, _) in whole.char_indices() {
            read(&whole[..at]);
            read(&whole[at..]);
        }
        for text in [
            "end end", "def", "def x.", "class", "class <<", "::", "autoload", "A,", ")",
        ] {
            read(text);
        }
        assert!(signatures("def a(b").is_empty());
    }
}
