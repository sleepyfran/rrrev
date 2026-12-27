//! Reads one Go file: what it declares, what it imports and which names
//! its code uses that aren't its own locals. It follows Go's grammar just
//! closely enough to know a local from a package's name, a field's label
//! from a value, and where each scope ends.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::scan::{Kind, Tok, closers, scan};

/// A name as written: `Open`, or `store.Open`.
pub type Name = Vec<String>;

/// What one file declares and uses.
#[derive(Debug, Default)]
pub struct Facts {
    pub package: String,
    pub imports: Vec<Import>,
    /// Its top-level names, and methods with their type, like `Store.Save`.
    pub declares: BTreeSet<String>,
    /// Whether it has an `init`, which is what importing for `_` runs.
    pub init: bool,
    /// The types of its structs' fields, by type and field, where that's a
    /// plain name. Its top-level variables are here under the type "".
    pub fields: BTreeMap<(String, String), Name>,
    /// The types embedded in its types, whose methods they get.
    pub embeds: BTreeMap<String, Vec<Name>>,
    /// The names it uses that aren't local, with what's selected from each:
    /// `store.Open`.
    pub names: BTreeSet<Name>,
    /// What it selects from locals whose type it says: for `s.db.Save` in a
    /// method of `Server`, `Server` and `db.Save`.
    pub members: BTreeSet<(Name, Vec<String>)>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Import {
    /// The name it's given here, `.` and `_` included.
    pub alias: Option<String>,
    pub path: String,
}

/// How deep brackets and blocks may nest before the rest of a file is left
/// unread, so that broken input can't run out of stack.
const DEEPEST: usize = 200;

/// A type, as far as reading a literal of it goes.
#[derive(Debug, Clone)]
enum Shape {
    /// A named type; `None` for one that's local.
    Name(Option<Name>),
    /// An array or slice.
    List(Box<Shape>),
    Map(Box<Shape>, Box<Shape>),
    Other,
}

impl Shape {
    fn name(self) -> Option<Name> {
        match self {
            Shape::Name(name) => name,
            _ => None,
        }
    }
}

struct Reader<'a> {
    text: &'a str,
    toks: Vec<Tok>,
    close: Vec<usize>,
    i: usize,
    /// The locals in each scope around, with their type when it's a name.
    scopes: Vec<HashMap<&'a str, Option<Name>>>,
    depth: usize,
    facts: Facts,
}

pub fn facts(text: &str) -> Facts {
    let toks = scan(text);
    let mut reader = Reader {
        text,
        close: closers(&toks),
        toks,
        i: 0,
        scopes: Vec::new(),
        depth: 0,
        facts: Facts::default(),
    };
    reader.file();
    reader.facts
}

/// Every method here only moves forward. The loops step over a token
/// nothing read, so odd code can't stop them.
impl<'a> Reader<'a> {
    fn kind(&self, i: usize) -> Option<Kind> {
        self.toks.get(i).map(|t| t.kind)
    }

    fn text(&self, i: usize) -> &'a str {
        self.toks
            .get(i)
            .and_then(|t| self.text.get(t.start..t.end))
            .unwrap_or("")
    }

    fn ident(&self, i: usize) -> Option<&'a str> {
        (self.kind(i) == Some(Kind::Ident)).then(|| self.text(i))
    }

    fn keyword(&self, i: usize) -> Option<&'a str> {
        (self.kind(i) == Some(Kind::Keyword)).then(|| self.text(i))
    }

    fn is(&self, i: usize, c: char) -> bool {
        self.kind(i) == Some(Kind::Op(c))
    }

    fn closer(&self, i: usize) -> usize {
        self.close.get(i).copied().unwrap_or(self.toks.len())
    }

    /// Repeats `read` up to the token `end`.
    fn each(&mut self, end: usize, mut read: impl FnMut(&mut Self)) {
        while self.i < end {
            let at = self.i;
            read(self);
            if self.i == at {
                self.i += 1;
            }
        }
    }

    /// Repeats `read` over what's in the bracket that opens here.
    fn inside(&mut self, read: impl FnMut(&mut Self)) {
        let end = self.closer(self.i);
        self.i += 1;
        self.each(end, read);
        self.i = self.i.max(end + 1);
    }

    /// Runs `read` in a scope of its own, one level deeper.
    fn scoped(&mut self, read: impl FnOnce(&mut Self)) {
        self.scopes.push(HashMap::new());
        self.deeper(read);
        self.scopes.pop();
    }

    fn deeper<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> Option<T> {
        if self.depth >= DEEPEST {
            self.i = self.toks.len();
            return None;
        }
        self.depth += 1;
        let out = read(self);
        self.depth -= 1;
        Some(out)
    }

    /// Adds a local, or at the top a name of the package's.
    fn declare(&mut self, name: &'a str, of: Option<Name>) {
        if name == "_" {
            return;
        }
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, of);
            return;
        }
        self.facts.declares.insert(name.to_string());
        if let Some(of) = of {
            let key = (String::new(), name.to_string());
            self.facts.fields.insert(key, of);
        }
    }

    /// Notes the name here, `a.b.c`, as used. The name back when it can be
    /// a type's.
    fn name(&mut self) -> Option<Name> {
        let mut parts = Vec::new();
        while let Some(part) = self.ident(self.i) {
            parts.push(part);
            self.i += 1;
            if !self.is(self.i, '.') || self.ident(self.i + 1).is_none() {
                break;
            }
            self.i += 1;
        }
        let first = *parts.first()?;
        if first == "_" {
            return None;
        }
        let name: Name = parts.iter().map(|p| p.to_string()).collect();
        if let Some(of) = self.scopes.iter().rev().find_map(|s| s.get(first)) {
            if let Some(of) = of
                && name.len() > 1
            {
                let used = (of.clone(), name[1..].to_vec());
                self.facts.members.insert(used);
            }
            return None;
        }
        self.facts.names.insert(name.clone());
        (name.len() <= 2).then_some(name)
    }

    fn file(&mut self) {
        let end = self.toks.len();
        self.each(end, |r| match r.keyword(r.i) {
            Some("package") => {
                r.facts.package = r.ident(r.i + 1).unwrap_or("").to_string();
                r.i += 2;
            }
            Some("import") => r.specs(Self::import),
            Some("func") => r.func(),
            Some("var" | "const" | "type") => r.declaration(),
            _ => r.i = r.closer(r.i) + 1,
        });
    }

    /// What follows a keyword like `var`: one declaration, or several in
    /// brackets.
    fn specs(&mut self, mut read: impl FnMut(&mut Self)) {
        self.i += 1;
        if self.is(self.i, '(') {
            self.inside(read);
        } else {
            read(self);
        }
    }

    fn import(&mut self) {
        let alias = match self.kind(self.i) {
            Some(Kind::Ident | Kind::Op('.')) => {
                self.i += 1;
                Some(self.text(self.i - 1).to_string())
            }
            _ => None,
        };
        if self.kind(self.i) == Some(Kind::Literal) {
            let path = self.text(self.i).trim_matches(['"', '`']).to_string();
            self.facts.imports.push(Import { alias, path });
            self.i += 1;
        }
    }

    fn declaration(&mut self) {
        if self.keyword(self.i) == Some("type") {
            self.specs(Self::type_spec);
        } else {
            self.specs(Self::value_spec);
        }
    }

    /// `a, b T = x, y`, after `var` or `const`.
    fn value_spec(&mut self) {
        let (names, after) = self.names(self.i);
        if names.is_empty() {
            return;
        }
        self.i = after;
        let mut of = self.type_here().and_then(Shape::name);
        if self.is(self.i, '=') {
            self.i += 1;
            if names.len() == 1 {
                of = of.or_else(|| self.made());
            }
            self.expressions(false);
        }
        // Only now: `x` in `var x = x` is another one.
        for name in names {
            self.declare(name, of.clone());
        }
    }

    /// The names of `a, b, c` from `i`, and the token after them.
    fn names(&self, mut i: usize) -> (Vec<&'a str>, usize) {
        let mut names = Vec::new();
        while let Some(name) = self.ident(i) {
            names.push(name);
            i += 1;
            if !self.is(i, ',') {
                break;
            }
            i += 1;
        }
        (names, i)
    }

    /// The type of the value coming up when that's plain to see: `T{…}` or
    /// `&T{…}`.
    fn made(&self) -> Option<Name> {
        let mut i = self.i + usize::from(self.is(self.i, '&'));
        let mut name = vec![self.ident(i)?];
        if self.is(i + 1, '.') {
            name.push(self.ident(i + 2)?);
            i += 2;
        }
        let local = self.scopes.iter().any(|s| s.contains_key(name[0]));
        let name = name.into_iter().map(str::to_string).collect();
        (self.is(i + 1, '{') && !local).then_some(name)
    }

    fn type_spec(&mut self) {
        let Some(name) = self.ident(self.i) else {
            return;
        };
        let top = self.scopes.is_empty();
        self.declare(name, None);
        self.i += 1;
        self.scoped(|r| {
            // `type A[T any] …`, but not `type A [N]int`.
            if r.is(r.i, '[')
                && r.ident(r.i + 1).is_some()
                && matches!(
                    r.kind(r.i + 2),
                    Some(Kind::Ident | Kind::Keyword | Kind::Op(',' | '[' | '~' | '*'))
                )
            {
                r.type_params();
            }
            let alias = r.is(r.i, '=');
            if alias {
                r.i += 1;
            }
            let owner = top.then_some(name);
            match r.keyword(r.i) {
                Some("struct") => r.structure(owner),
                Some("interface") => r.interface(owner),
                _ => {
                    let of = r.type_here().and_then(Shape::name);
                    if let (true, Some(owner), Some(of)) = (alias, owner, of) {
                        r.embed(owner, of);
                    }
                }
            }
        });
    }

    fn embed(&mut self, owner: &str, of: Name) {
        let embeds = &mut self.facts.embeds;
        embeds.entry(owner.to_string()).or_default().push(of);
    }

    /// `[K comparable, V any]`. The names are known in all of it.
    fn type_params(&mut self) {
        let end = self.closer(self.i);
        let mut starts = true;
        let mut j = self.i + 1;
        while j < end {
            if let (true, Some(name)) = (starts, self.ident(j)) {
                self.declare(name, None);
            }
            starts = self.is(j, ',');
            j = self.closer(j) + 1;
        }
        self.inside(|r| {
            // Past the name, when it's not what the constraint starts with.
            if r.ident(r.i).is_some() && !r.is(r.i + 1, '.') {
                r.i += 1;
            }
            r.constraint();
        });
    }

    /// `~int | Named`.
    fn constraint(&mut self) {
        loop {
            while self.is(self.i, '~') || self.is(self.i, '|') {
                self.i += 1;
            }
            if self.type_here().is_none() || !self.is(self.i, '|') {
                return;
            }
        }
    }

    /// The function or method declared here.
    fn func(&mut self) {
        self.i += 1;
        self.scoped(|r| {
            let mut owner = None;
            if r.is(r.i, '(') {
                owner = r.receiver();
            }
            let Some(name) = r.ident(r.i) else {
                return;
            };
            match owner {
                Some(owner) => {
                    r.facts.declares.insert(format!("{owner}.{name}"));
                }
                None if name == "init" => r.facts.init = true,
                None if name == "_" => {}
                None => {
                    r.facts.declares.insert(name.to_string());
                }
            }
            r.i += 1;
            if r.is(r.i, '[') {
                r.type_params();
            }
            r.signature();
            if r.is(r.i, '{') {
                r.block();
            }
        });
    }

    /// `(l *List[T])`: declares `l` and `T`, and gives `List`.
    fn receiver(&mut self) -> Option<&'a str> {
        let end = self.closer(self.i);
        let args = (self.i..end).find(|&j| self.is(j, '[')).unwrap_or(end);
        let names: Vec<&str> = (self.i..args).filter_map(|j| self.ident(j)).collect();
        for j in args..end {
            if let Some(param) = self.ident(j) {
                self.declare(param, None);
            }
        }
        self.i = end + 1;
        let of = *names.last()?;
        self.facts.names.insert(vec![of.to_string()]);
        if names.len() > 1 {
            self.declare(names[0], Some(vec![of.to_string()]));
        }
        Some(of)
    }

    /// Parameters and results, declared in the scope around.
    fn signature(&mut self) {
        let mut names = Vec::new();
        if self.is(self.i, '(') {
            names = self.params();
        }
        if self.is(self.i, '(') {
            names.extend(self.params());
        } else {
            self.type_here();
        }
        // Only now: in `store store.Store` the second one is the package.
        for (name, of) in names {
            self.declare(name, of);
        }
    }

    /// The names in `(a, b int, c ...T)`, with their types. A list has names
    /// for all or, like `(int, error)`, for none.
    fn params(&mut self) -> Vec<(&'a str, Option<Name>)> {
        let end = self.closer(self.i);
        let mut named = false;
        let mut starts = true;
        let mut j = self.i + 1;
        while j < end && !named {
            if starts && self.ident(j).is_some() && j + 1 < end {
                named = match self.kind(j + 1) {
                    Some(Kind::Op(',' | '.')) => false,
                    // `a [2]int`, but not `List[int]`.
                    Some(Kind::Op('[')) => {
                        let after = self.closer(j + 1) + 1;
                        after < end && !self.is(after, ',')
                    }
                    _ => true,
                };
            }
            starts = self.is(j, ',');
            j = self.closer(j) + 1;
        }
        let mut out = Vec::new();
        self.inside(|r| {
            let mut names = Vec::new();
            if named {
                (names, r.i) = r.names(r.i);
            }
            let many = r.kind(r.i) == Some(Kind::Dots);
            if many {
                r.i += 1;
            }
            let of = r.type_here().and_then(Shape::name).filter(|_| !many);
            out.extend(names.into_iter().map(|n| (n, of.clone())));
        });
        out
    }

    /// The type here, if there's one.
    fn type_here(&mut self) -> Option<Shape> {
        self.deeper(Self::type_inner).flatten()
    }

    fn type_inner(&mut self) -> Option<Shape> {
        let other = |s: Option<Shape>| Box::new(s.unwrap_or(Shape::Other));
        match self.kind(self.i)? {
            Kind::Ident => {
                let name = self.name();
                if self.is(self.i, '[') {
                    self.inside(|r| {
                        r.type_here();
                    });
                }
                Some(Shape::Name(name))
            }
            Kind::Op('*') => {
                self.i += 1;
                self.type_here()
            }
            Kind::Op('(') => {
                let mut of = None;
                self.inside(|r| of = r.type_here());
                of
            }
            Kind::Op('[') => {
                self.inside(|r| r.expression(false));
                Some(Shape::List(other(self.type_here())))
            }
            // `<-chan T`.
            Kind::Op('<') if self.keyword(self.i + 2) == Some("chan") => {
                self.i += 2;
                self.type_here()
            }
            Kind::Keyword => match self.text(self.i) {
                "map" => {
                    self.i += 1;
                    let mut key = None;
                    if self.is(self.i, '[') {
                        self.inside(|r| key = r.type_here());
                    }
                    Some(Shape::Map(other(key), other(self.type_here())))
                }
                "chan" => {
                    self.i += 1;
                    if self.is(self.i, '<') && self.is(self.i + 1, '-') {
                        self.i += 2;
                    }
                    self.type_here();
                    Some(Shape::Other)
                }
                "func" => {
                    self.i += 1;
                    self.scoped(Self::signature);
                    Some(Shape::Other)
                }
                "struct" => {
                    self.structure(None);
                    Some(Shape::Other)
                }
                "interface" => {
                    self.interface(None);
                    Some(Shape::Other)
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// `struct { … }`, `owner`'s when it's a top-level type's.
    fn structure(&mut self, owner: Option<&str>) {
        self.i += 1;
        if !self.is(self.i, '{') {
            return;
        }
        self.inside(|r| {
            let ends = |r: &Self, i: usize| {
                matches!(
                    r.kind(i),
                    None | Some(Kind::Semi | Kind::Literal | Kind::Op('}'))
                )
            };
            let next = r.i + 1;
            let embedded = r.is(r.i, '*')
                || r.ident(r.i).is_some()
                    && (ends(r, next)
                        || r.is(next, '.')
                        || r.is(next, '[') && ends(r, r.closer(next) + 1));
            let mut names = Vec::new();
            if !embedded {
                (names, r.i) = r.names(r.i);
            }
            let of = r.type_here().and_then(Shape::name);
            let (Some(owner), Some(of)) = (owner, of) else {
                return;
            };
            if embedded {
                names.extend(of.last().map(String::as_str));
                r.embed(owner, of.clone());
            }
            for name in names {
                let key = (owner.to_string(), name.to_string());
                r.facts.fields.insert(key, of.clone());
            }
        });
    }

    /// `interface { … }`, `owner`'s when it's a top-level type's.
    fn interface(&mut self, owner: Option<&str>) {
        self.i += 1;
        if !self.is(self.i, '{') {
            return;
        }
        self.inside(|r| {
            if let (Some(name), true) = (r.ident(r.i), r.is(r.i + 1, '(')) {
                if let Some(owner) = owner {
                    r.facts.declares.insert(format!("{owner}.{name}"));
                }
                r.i += 1;
                r.scoped(Self::signature);
            } else if let (Some(owner), Some(Shape::Name(Some(of)))) = (owner, r.type_here()) {
                r.embed(owner, of);
            }
        });
    }

    fn block(&mut self) {
        self.scoped(|r| r.inside(Self::statement));
    }

    fn statement(&mut self) {
        self.deeper(Self::statement_inner);
    }

    fn statement_inner(&mut self) {
        if self.ident(self.i).is_some() && self.is(self.i + 1, ':') {
            // A label.
            self.i += 2;
            return;
        }
        if self.is(self.i, '{') {
            return self.block();
        }
        match self.keyword(self.i) {
            Some("var" | "const" | "type") => self.declaration(),
            Some("if") => self.condition(),
            Some("for") => self.scoped(|r| {
                r.i += 1;
                r.header();
                if r.is(r.i, '{') {
                    r.block();
                }
            }),
            Some("switch" | "select") => self.scoped(|r| {
                r.i += 1;
                r.header();
                if r.is(r.i, '{') {
                    r.inside(Self::clause);
                }
            }),
            Some("break" | "continue" | "goto") => {
                self.i += 1;
                if self.ident(self.i).is_some() {
                    self.i += 1;
                }
            }
            Some("go" | "defer" | "return") => {
                self.i += 1;
                self.expressions(false);
            }
            _ => self.simple(false),
        }
    }

    /// `if … { … } else if … { … } else { … }`. What each `if` declares is
    /// there in the ones after it too.
    fn condition(&mut self) {
        let around = self.scopes.len();
        while self.keyword(self.i) == Some("if") {
            self.scopes.push(HashMap::new());
            self.i += 1;
            self.header();
            if self.is(self.i, '{') {
                self.block();
            }
            if self.keyword(self.i) != Some("else") {
                break;
            }
            self.i += 1;
            if self.is(self.i, '{') {
                self.block();
                break;
            }
        }
        self.scopes.truncate(around);
    }

    /// What's between `if`, `for` or `switch` and its `{`.
    fn header(&mut self) {
        while self.i < self.toks.len() && !self.is(self.i, '{') && !self.is(self.i, '}') {
            let at = self.i;
            self.simple(true);
            if self.i == at {
                self.i += 1;
            }
        }
    }

    /// One `case …:` or `default:` of a `switch` or `select`, with its body.
    fn clause(&mut self) {
        if !matches!(self.keyword(self.i), Some("case" | "default")) {
            return;
        }
        self.i += 1;
        self.scoped(|r| {
            r.simple(false);
            while r.i < r.toks.len()
                && !r.is(r.i, '}')
                && !matches!(r.keyword(r.i), Some("case" | "default"))
            {
                let at = r.i;
                if r.is(r.i, ':') {
                    r.i += 1;
                } else {
                    r.statement();
                }
                if r.i == at {
                    r.i += 1;
                }
            }
        });
    }

    /// `a, b := x, y`, an assignment or an expression. In a `header`, a `{`
    /// after a name opens the block.
    fn simple(&mut self, header: bool) {
        let (names, after) = self.names(self.i);
        if names.is_empty() || self.kind(after) != Some(Kind::Define) {
            return self.expressions(header);
        }
        self.i = after + 1;
        let of = if names.len() == 1 { self.made() } else { None };
        self.expressions(header);
        // Only now: `store := store.New()` calls the package's.
        for name in names {
            self.declare(name, of.clone());
        }
    }

    fn expressions(&mut self, header: bool) {
        self.expression(header);
        while self.is(self.i, ',') {
            self.i += 1;
            self.expression(header);
        }
    }

    /// One expression, or a type where one can be, up to what can't be in it.
    fn expression(&mut self, header: bool) {
        self.deeper(|r| r.expression_inner(header));
    }

    fn expression_inner(&mut self, header: bool) {
        // Whether a value comes just before, so `[` indexes it.
        let mut value = false;
        // The type a `{` here would make a literal of.
        let mut literal: Option<Shape> = None;
        while let Some(kind) = self.kind(self.i) {
            match kind {
                Kind::Ident if !value => {
                    let name = self.name();
                    literal = (!header).then_some(Shape::Name(name));
                    value = true;
                }
                Kind::Literal if !value => {
                    self.i += 1;
                    value = true;
                }
                Kind::Op('.') => {
                    self.i += 1;
                    literal = None;
                    if self.is(self.i, '(') {
                        // `x.(T)`, or `x.(type)`.
                        self.inside(|r| {
                            r.type_here();
                        });
                    } else if self.ident(self.i).is_some() {
                        self.i += 1;
                    }
                }
                Kind::Op('(') => {
                    self.inside(|r| r.expression(false));
                    literal = None;
                    value = true;
                }
                Kind::Op('[') if value => self.inside(|r| r.expression(false)),
                Kind::Op('{') => match literal.take() {
                    Some(shape) => self.literal(&shape),
                    None => return,
                },
                Kind::Op('[') => {
                    literal = self.type_here();
                    value = true;
                    if !self.is(self.i, '{') {
                        literal = None;
                    }
                }
                Kind::Keyword => match self.text(self.i) {
                    "range" => self.i += 1,
                    "func" => {
                        self.i += 1;
                        self.scoped(|r| {
                            r.signature();
                            if r.is(r.i, '{') {
                                r.block();
                            }
                        });
                        value = true;
                    }
                    "map" | "struct" | "chan" | "interface" => {
                        literal = self.type_here();
                        value = true;
                        if !self.is(self.i, '{') {
                            literal = None;
                        }
                    }
                    _ => return,
                },
                Kind::Dots => self.i += 1,
                Kind::Op(',' | ':' | ')' | ']' | '}')
                | Kind::Semi
                | Kind::Define
                | Kind::Ident
                | Kind::Literal => return,
                Kind::Op(_) => {
                    self.i += 1;
                    value = false;
                    literal = None;
                }
            }
        }
    }

    /// The `{ … }` of a literal. In a struct's, `Name:` is a field's label;
    /// in a map's or a list's, what's before the colon is a value.
    fn literal(&mut self, shape: &Shape) {
        self.deeper(|r| {
            r.inside(|r| {
                if r.is(r.i, '{') {
                    // The type is left out: it's the element's.
                    let is_key = r.is(r.closer(r.i) + 1, ':');
                    r.literal(match shape {
                        Shape::Map(key, _) if is_key => key,
                        Shape::List(of) | Shape::Map(_, of) => of,
                        _ => &Shape::Other,
                    });
                } else if matches!(shape, Shape::Name(_) | Shape::Other)
                    && r.ident(r.i).is_some()
                    && r.is(r.i + 1, ':')
                {
                    r.i += 2;
                } else {
                    r.expression(false);
                }
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names a function with this body uses, dotted.
    fn names(body: &str) -> Vec<String> {
        let f = facts(&format!("package p\nfunc f() {{\n{body}\n}}\n"));
        f.names.iter().map(|n| n.join(".")).collect()
    }

    #[test]
    fn reads_what_a_file_declares() {
        let f = facts(
            r#"
// Package store keeps things.
package store

import "fmt"
import (
	_ "embed"
	. "math"
	sql "database/sql" // aliased
	`strings`
)

const A, B = 1, 2
const (
	C = iota
	D
)
var x, _ int
var (
	db *sql.DB
	table = map[string]int{"a": C}
)
type (
	Store struct { *sql.DB; name, path string; log Logger `json:"log"`; List[int] }
	Logger interface { Log(msg string) (n int, err error); fmt.Stringer }
)
type List[T any] []T
type Alias = Store
func init() {}
func Open[T any](path string) (*Store, error) { type hidden int; var inner int; return nil, nil }
func (s *Store) Save() {}
func (l List[T]) Len() int { return len(l) }
func (Store) Close() {}
"#,
        );
        assert_eq!(f.package, "store");
        let imports: Vec<_> = f
            .imports
            .iter()
            .map(|i| (i.alias.as_deref(), i.path.as_str()))
            .collect();
        assert_eq!(
            imports,
            [
                (None, "fmt"),
                (Some("_"), "embed"),
                (Some("."), "math"),
                (Some("sql"), "database/sql"),
                (None, "strings"),
            ]
        );
        let declares: Vec<_> = f.declares.iter().map(String::as_str).collect();
        assert_eq!(
            declares,
            [
                "A",
                "Alias",
                "B",
                "C",
                "D",
                "List",
                "List.Len",
                "Logger",
                "Logger.Log",
                "Open",
                "Store",
                "Store.Close",
                "Store.Save",
                "db",
                "table",
                "x",
            ]
        );
        assert!(f.init);
        let fields: Vec<_> = f
            .fields
            .iter()
            .map(|((of, field), t)| format!("{of}.{field} {}", t.join(".")))
            .collect();
        assert_eq!(
            fields,
            [
                ".db sql.DB",
                ".x int",
                "Store.DB sql.DB",
                "Store.List List",
                "Store.log Logger",
                "Store.name string",
                "Store.path string",
            ]
        );
        assert_eq!(f.embeds["Alias"], [["Store"]]);
        assert_eq!(f.embeds["Logger"], [["fmt", "Stringer"]]);
    }

    #[test]
    fn locals_are_not_uses() {
        for (body, used) in [
            // The right side is read before the left is declared.
            ("store := store.New()\nstore.Save()", vec!["store.New"]),
            ("var x = x\nx()", vec!["x"]),
            ("a, err := F()\na(err)", vec!["F"]),
            // Declared in a block, gone after it.
            ("{ A := 1; _ = A }\nA()", vec!["A"]),
            (
                "if v, ok := M[K]; ok { v() } else if w := v; w { ok() }\nv()",
                vec!["K", "M", "v"],
            ),
            ("for i, v := range Xs { i(v) }", vec!["Xs"]),
            ("for i := 0; i < N; i++ { i() }", vec!["N"]),
            (
                "switch v := X.(type) { case *T, []U: v(); case nil: }",
                vec!["T", "U", "X", "nil"],
            ),
            (
                "select { case v, ok := <-C: v(ok)\ndefault: v() }",
                vec!["C", "v"],
            ),
            (
                "f := func(a, b A, c ...C) (d D) { a(b, c, d) }\nf()",
                vec!["A", "C", "D"],
            ),
            // Without names, they're types.
            (
                "var f func(A, L[int], ...C) (D, error)",
                vec!["A", "C", "D", "L", "error", "int"],
            ),
            ("type T struct { A B; C }\nvar t T", vec!["B", "C"]),
            // Labels.
            ("Out:\nfor { continue Out; break Out }", vec![]),
        ] {
            assert_eq!(names(body), used, "{body}");
        }
    }

    #[test]
    fn labels_of_fields_are_not_uses() {
        for (body, used) in [
            ("x(T{Name: V, Other: T{Name: 1}})", vec!["T", "V", "x"]),
            ("x(&p.T[I]{Name: V})", vec!["I", "V", "p.T", "x"]),
            ("x([]T{{Name: V}, {W}})", vec!["T", "V", "W", "x"]),
            (
                "x(map[K]*T{KeyA: {Name: V}})",
                vec!["K", "KeyA", "T", "V", "x"],
            ),
            ("x([...]string{KeyA: V})", vec!["KeyA", "V", "string", "x"]),
            (
                "x(map[T]V{{Name: A}: {Name: B}})",
                vec!["A", "B", "T", "V", "x"],
            ),
            (
                "for _, c := range []struct{ Name string }{{Name: V}} { c.Name() }",
                vec!["V", "string"],
            ),
            // The block's `{`, not a literal's.
            ("if x == T { Name: y() }", vec!["T", "x", "y"]),
            ("a.B.C(d.E().F)", vec!["a.B.C", "d.E"]),
        ] {
            assert_eq!(names(body), used, "{body}");
        }
    }

    #[test]
    fn strings_and_comments_are_not_uses() {
        let body =
            "a(`\\`, B, \"\\\"C\", '\\'', '\"', D) // E\n/* F\n*/ G(1.5e+3, 0xE+H, \"é\", ü)";
        assert_eq!(names(body), ["B", "D", "G", "H", "a", "ü"]);
    }

    #[test]
    fn odd_input_is_fine() {
        let whole = "package p\nimport (a \"b\")\ntype T[K any] struct { A []K `x` }\nfunc (t *T[K]) F(a, b int) (c C) {\nif x := T{A: 1}; x { for é := range y { switch { case 'a': go f(func() {}) } } } else { z[1:2] <- `é` }\n}\n";
        for end in 0..=whole.len() {
            if let (Some(a), Some(b)) = (whole.get(..end), whole.get(end..)) {
                facts(a);
                facts(b);
            }
        }
        for piece in [
            "(", "[", "{", "func(", "if ", "T{", "[]", "*", "x.(", "}", "else if ",
        ] {
            facts(&format!("func f() {{ {}", piece.repeat(5000)));
            facts(&piece.repeat(5000));
        }
    }
}
