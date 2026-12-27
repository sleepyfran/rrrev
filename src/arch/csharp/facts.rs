//! What one C# file declares, and the names it uses with where each one is:
//! what a name means depends on the types, namespaces and `using`s around.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::super::functions::Kind;
use super::syntax::{Source, with_arity};
use super::text::strip;

#[derive(Debug, Default)]
pub struct Facts {
    /// The file itself first, then every namespace and type in it.
    pub scopes: Vec<Scope>,
    pub uses: BTreeSet<Use>,
    pub calls: BTreeSet<Call>,
    /// The file's `global using`s, which its whole project sees.
    pub globals: Usings,
}

#[derive(Debug, Default)]
pub struct Scope {
    /// Its full name, like ``App.Vault`1.Item``; empty for the file.
    pub full: String,
    /// The scope around it, by index; the file is its own.
    pub parent: usize,
    /// `None` for the file and namespaces.
    pub kind: Option<TypeKind>,
    pub usings: Usings,
    /// The names of what's declared inside: members, parameters, locals.
    pub members: BTreeSet<String>,
    /// Its type parameters, and its methods'.
    pub parameters: BTreeSet<String>,
    pub bases: Vec<Vec<String>>,
    /// Its methods, by whether they extend another type.
    pub methods: BTreeSet<String>,
    pub extensions: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypeKind {
    /// One of several parts that make up the type.
    pub partial: bool,
    /// Only its own file sees it.
    pub file_only: bool,
}

#[derive(Debug, Default, Clone)]
pub struct Usings {
    pub namespaces: BTreeSet<String>,
    /// Types whose members go by their own name: `using static`.
    pub types: BTreeSet<Vec<String>>,
    pub aliases: BTreeMap<String, Vec<String>>,
}

/// A name in the code that can be a type's.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Use {
    pub scope: usize,
    pub path: Vec<String>,
    /// Whether it can only be a type, as in `new Vault()`. If not, a
    /// property called `Vault` comes first.
    pub is_type: bool,
    /// `global::App.Vault`.
    pub absolute: bool,
    /// An attribute, whose type can have `Attribute` after its name.
    pub attribute: bool,
}

/// A method called on something: `vault.Close()`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Call {
    pub scope: usize,
    pub name: String,
    /// What it's called on, when that's just a name.
    pub on: Option<String>,
}

/// What a `{` opened, with its scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    Namespace(usize),
    Type(usize),
    Enum(usize),
    /// `extension(Vault vault) {…}` in a type.
    Extension(usize),
    /// A method's body, a property's accessors, a lambda.
    Code,
}

impl Block {
    fn scope(self) -> Option<usize> {
        match self {
            Block::Namespace(s) | Block::Type(s) | Block::Enum(s) | Block::Extension(s) => Some(s),
            Block::Code => None,
        }
    }
}

pub fn read(text: &str) -> Facts {
    let code = strip(text, false);
    let mut reader = Reader::new(Source::new(&code));
    let mut i = 0;
    while i < reader.s.c.toks.len() {
        i = reader.step(i).max(i + 1);
    }
    reader.facts
}

struct Reader<'a> {
    s: Source<'a>,
    facts: Facts,
    blocks: Vec<Block>,
    /// What the `{` coming up opens.
    pending: Option<Block>,
    /// The scope outside every block: the file, or its `namespace A;`.
    outer: usize,
    /// The brackets around, by token.
    brackets: Vec<usize>,
    /// Where the bracket that a `]` or `)` closes is, when it's a pair.
    pairs: BTreeMap<usize, usize>,
    /// Tokens inside type arguments, and base types: names there are types.
    types: HashSet<usize>,
    /// Names already read, like a declaration's.
    done: HashSet<usize>,
}

impl<'a> Reader<'a> {
    fn new(s: Source<'a>) -> Self {
        let mut types = HashSet::new();
        for (open, close) in s.closes() {
            // Nested ones are inside the outermost, but short enough.
            types.extend(open + 1..close);
        }
        Reader {
            s,
            facts: Facts {
                scopes: vec![Scope::default()],
                ..Facts::default()
            },
            blocks: Vec::new(),
            pending: None,
            outer: 0,
            brackets: Vec::new(),
            pairs: BTreeMap::new(),
            types,
            done: HashSet::new(),
        }
    }

    fn scope(&self) -> usize {
        self.pending
            .iter()
            .chain(self.blocks.iter().rev())
            .find_map(|b| b.scope())
            .unwrap_or(self.outer)
    }

    /// Whether what's around is a type, a namespace or the file, rather
    /// than code or parentheses.
    fn declaring(&self) -> bool {
        self.blocks.last() != Some(&Block::Code) && !self.in_parentheses()
    }

    fn in_parentheses(&self) -> bool {
        self.brackets.last().is_some_and(|&b| !self.s.c.is(b, '{'))
    }

    fn step(&mut self, i: usize) -> usize {
        match self.s.c.toks[i].kind {
            Kind::Punct(p) => {
                self.punctuation(i, p);
                i + 1
            }
            Kind::Ident => self.ident(i),
        }
    }

    fn punctuation(&mut self, i: usize, p: char) {
        match p {
            '(' | '[' => self.brackets.push(i),
            '{' => {
                let opened = if self.in_parentheses() {
                    None
                } else {
                    self.pending.take()
                };
                self.blocks.push(opened.unwrap_or(Block::Code));
                self.brackets.push(i);
            }
            ')' | ']' => {
                let open = if p == ')' { '(' } else { '[' };
                if self.brackets.last().is_some_and(|&b| self.s.c.is(b, open))
                    && let Some(at) = self.brackets.pop()
                {
                    self.pairs.insert(i, at);
                }
            }
            '}' => {
                // Past anything left open inside.
                while let Some(b) = self.brackets.pop() {
                    if self.s.c.is(b, '{') {
                        break;
                    }
                }
                self.blocks.pop();
                self.pending = None;
            }
            ';' if !self.in_parentheses() => self.pending = None,
            _ => {}
        }
    }

    fn ident(&mut self, i: usize) -> usize {
        if self.done.contains(&i) || self.s.word(i).is_none() {
            return i + 1;
        }
        if self.is_member(i) {
            self.call(i);
            return i + 1;
        }
        if self.declaring()
            && let Some(next) = self.declaration(i)
        {
            return next;
        }
        if self.s.keyword(i) == Some("global") && self.s.c.pair(i + 1, ':', ':') {
            let (path, end) = self.s.path(i + 3);
            self.done.insert(i + 3);
            self.name(i, path, end, true);
            return i + 1;
        }
        if self.s.name(i).is_none() || self.s.is_contextual(i) {
            return i + 1;
        }
        if self
            .blocks
            .last()
            .is_some_and(|b| matches!(b, Block::Enum(_)))
            && !self.in_parentheses()
            && "{,]".chars().any(|p| i > 0 && self.s.c.is(i - 1, p))
        {
            // One of an enum's values.
            return i + 1;
        }
        let (path, end) = self.s.path(i);
        if path.len() == 1 && self.follows_type(i) {
            self.declared(i);
            return i + 1;
        }
        self.name(i, path, end, false);
        i + 1
    }

    /// Whether the name at `i` is a member of what's before it: `.Close`,
    /// but not the end of a range, `..Max`.
    fn is_member(&self, i: usize) -> bool {
        let c = &self.s.c;
        i > 0 && c.is(i - 1, '.') && !(i > 1 && c.pair(i - 2, '.', '.'))
    }

    fn call(&mut self, i: usize) {
        let c = &self.s.c;
        if !c.is(self.s.past_angles(i + 1), '(') {
            return;
        }
        let on = i
            .checked_sub(2)
            .filter(|&k| !self.is_member(k))
            .and_then(|k| self.s.name(k));
        let call = Call {
            scope: self.scope(),
            name: c.ident(i).unwrap_or_default().to_string(),
            on: on.map(str::to_string),
        };
        self.facts.calls.insert(call);
    }

    /// Reads the head of a `using`, namespace, type or the like at `i`, and
    /// says where to go on.
    fn declaration(&mut self, i: usize) -> Option<usize> {
        match self.s.keyword(i)? {
            "using" => self.using(i),
            "namespace" => {
                let (path, end) = self.s.path(i + 1);
                if path.is_empty() {
                    return None;
                }
                let scope = self.open_scope(&path.join("."), None);
                if self.s.c.is(end, '{') {
                    self.pending = Some(Block::Namespace(scope));
                } else {
                    self.outer = scope;
                }
                Some(end)
            }
            "delegate" => {
                let stop = self.s.c.until(i, false, |c, k| c.is(k, ';'))?;
                let (name, _) = self.s.parameters(i + 1, stop)?;
                // Until its `;`, for its type parameters.
                let scope = self.open_type(i, name);
                self.pending = Some(Block::Type(scope));
                self.done.insert(name);
                Some(i + 1)
            }
            "extension"
                if matches!(self.blocks.last(), Some(Block::Type(_)))
                    && self.s.c.is(self.s.past_angles(i + 1), '(') =>
            {
                let scope = self.scope();
                let parameters = self.s.type_parameters(i + 1);
                self.facts.scopes[scope].parameters.extend(parameters);
                self.pending = Some(Block::Extension(scope));
                Some(self.s.past_angles(i + 1))
            }
            _ => {
                let decl = self.s.type_decl(i)?;
                let scope = self.open_type(i, decl.name);
                self.bases(scope, decl.name);
                self.pending = Some(if decl.is_enum {
                    Block::Enum(scope)
                } else {
                    Block::Type(scope)
                });
                Some(self.s.past_angles(decl.name + 1))
            }
        }
    }

    fn open_scope(&mut self, name: &str, kind: Option<TypeKind>) -> usize {
        let parent = self.scope();
        let around = &self.facts.scopes[parent].full;
        let full = if around.is_empty() {
            name.to_string()
        } else {
            format!("{around}.{name}")
        };
        self.facts.scopes.push(Scope {
            full,
            parent,
            kind,
            ..Scope::default()
        });
        self.facts.scopes.len() - 1
    }

    /// A scope for the type named at `name`, whose keyword is at `i`.
    fn open_type(&mut self, i: usize, name: usize) -> usize {
        let before = |word: &str| {
            (0..i)
                .rev()
                .map_while(|k| self.s.keyword(k))
                .any(|w| w == word)
        };
        let kind = TypeKind {
            partial: before("partial"),
            file_only: before("file"),
        };
        let word = self.s.c.ident(name).unwrap_or_default();
        let named = with_arity(word, self.s.arity(name + 1));
        let parameters = self.s.type_parameters(name + 1);
        let scope = self.open_scope(&named, Some(kind));
        self.facts.scopes[scope].parameters.extend(parameters);
        scope
    }

    /// Reads what the type named at `name` extends, up to its `{`.
    fn bases(&mut self, scope: usize, name: usize) {
        let c = &self.s.c;
        let mut i = self.s.past_angles(name + 1);
        if c.is(i, '(') {
            match c.matching(i) {
                Some(close) => i = close + 1,
                None => return,
            }
        }
        if !c.is(i, ':') {
            return;
        }
        while c.is(i, ':') || c.is(i, ',') {
            i += 1;
            if self.s.keyword(i) == Some("global") && c.pair(i + 1, ':', ':') {
                i += 3;
            }
            let (path, mut end) = self.s.path(i);
            if path.is_empty() {
                // `enum Kind : byte`.
                return;
            }
            self.types.insert(i);
            self.facts.scopes[scope].bases.push(path);
            if c.is(end, '(') {
                match c.matching(end) {
                    Some(close) => end = close + 1,
                    None => return,
                }
            }
            i = end;
        }
    }

    /// The `using` at `i`, unless it's the statement.
    fn using(&mut self, i: usize) -> Option<usize> {
        let c = &self.s.c;
        let global = i > 0 && self.s.keyword(i - 1) == Some("global");
        let scope = self.scope();
        if self.facts.scopes[scope].kind.is_some() {
            return None;
        }
        let mut at = i + 1;
        let is_static = self.s.keyword(at) == Some("static");
        at += usize::from(is_static);
        at += usize::from(self.s.keyword(at) == Some("unsafe"));
        let alias = self.s.name(at).filter(|_| c.is(at + 1, '='));
        at += if alias.is_some() { 2 } else { 0 };
        let rooted = self.s.keyword(at) == Some("global") && c.pair(at + 1, ':', ':');
        let (path, end) = self.s.path(if rooted { at + 3 } else { at });
        if !c.is(end, ';') && alias.is_none() {
            // `using Stream file = …;` in a program's own code.
            return None;
        }
        let usings = if global {
            &mut self.facts.globals
        } else {
            &mut self.facts.scopes[scope].usings
        };
        if let Some(alias) = alias {
            // An alias of a tuple or an array hides the name all the same.
            usings.aliases.insert(alias.to_string(), path);
        } else if is_static {
            usings.types.insert(path);
        } else {
            usings.namespaces.insert(path.join("."));
            return Some(end);
        }
        // The type it names is a use, like any other.
        self.types.insert(at);
        Some(at)
    }

    /// Whether a type comes right before `i`, which makes the name there
    /// one that's being declared: `Vault vault`.
    fn follows_type(&self, i: usize) -> bool {
        let c = &self.s.c;
        let at = if i > 0 && c.is(i - 1, '@') { i - 1 } else { i };
        let Some(before) = at.checked_sub(1) else {
            return false;
        };
        self.is_type_end(before)
    }

    fn is_type_end(&self, at: usize) -> bool {
        let c = &self.s.c;
        match c.toks[at].kind {
            Kind::Ident => self.s.ends_type(at),
            Kind::Punct('>') => self.s.opens.contains_key(&at),
            // `Vault? vault`, but not `is ? Vault : null`.
            Kind::Punct('?') => {
                at > 0 && c.toks[at - 1].end == c.toks[at].start && self.is_type_end(at - 1)
            }
            // `Vault[] vaults`, but not `[Attribute] Vault vault`.
            Kind::Punct(']') => self
                .pairs
                .get(&at)
                .is_some_and(|&open| open > 0 && self.is_type_end(open - 1)),
            // `(int, Vault) pair`, but not `(Vault)thing` or `if (…) Go()`.
            Kind::Punct(')') => self.pairs.get(&at).is_some_and(|&open| {
                let called = open > 0
                    && (self.s.ends_type(open - 1)
                        || matches!(
                            self.s.keyword(open - 1),
                            Some("if" | "for" | "foreach" | "while" | "using" | "lock" | "fixed")
                        ));
                !called && c.until(open + 1, true, |c, k| c.is(k, ',')).is_some()
            }),
            _ => false,
        }
    }

    /// Notes the member, parameter or local named at `i`.
    fn declared(&mut self, i: usize) {
        let c = &self.s.c;
        let scope = self.scope();
        let name = c.ident(i).unwrap_or_default().to_string();
        let open = self.s.past_angles(i + 1);
        let extends = self.s.keyword(open + 1) == Some("this") && self.s.word(open + 2).is_some()
            || matches!(self.blocks.last(), Some(Block::Extension(_)));
        let scope = &mut self.facts.scopes[scope];
        if c.is(open, '(') {
            scope.parameters.extend(self.s.type_parameters(i + 1));
            if extends && !self.brackets.last().is_some_and(|&b| !c.is(b, '{')) {
                scope.extensions.insert(name.clone());
            } else {
                scope.methods.insert(name.clone());
            }
        }
        scope.members.insert(name);
    }

    /// Notes the name at `i`, which ends before `end`, if it can be a type.
    fn name(&mut self, i: usize, mut path: Vec<String>, end: usize, absolute: bool) {
        let c = &self.s.c;
        let before = |p: char| i > 0 && c.is(i - 1, p);
        // A named argument or a pattern's property, `Vault: x`, and a value
        // set by name, `Vault = x`.
        let label =
            c.is(end, ':') && !c.pair(end, ':', ':') && (i == 0 || "({,;}".chars().any(before));
        let assigned = c.is(end, '=') && !c.pair(end, '=', '=') && !c.pair(end, '=', '>');
        if path.is_empty() || label || assigned && path.len() == 1 {
            return;
        }
        let is_type = self.types.contains(&i)
            || i > 0
                && matches!(
                    self.s.keyword(i - 1),
                    Some("new" | "is" | "as" | "not" | "case" | "operator")
                )
            || i > 1 && before('(') && self.s.keyword(i - 2) == Some("typeof")
            || self.declares_after(end);
        let attribute = self.is_attribute(i);
        if c.is(end, '(') && !is_type && !attribute {
            // A method's name.
            path.pop();
            if path.is_empty() {
                return;
            }
        }
        let scope = self.scope();
        self.facts.uses.insert(Use {
            scope,
            path,
            is_type,
            absolute,
            attribute,
        });
    }

    /// Whether a name being declared comes at `at`, past what can end a
    /// type, like `?` and `[]`.
    fn declares_after(&self, mut at: usize) -> bool {
        let c = &self.s.c;
        loop {
            if c.is(at, '?') || c.is(at, '*') {
                at += 1;
            } else if c.is(at, '[') {
                let close = (at + 1..).find(|&k| !c.is(k, ',')).unwrap_or(at);
                if !c.is(close, ']') {
                    return false;
                }
                at = close + 1;
            } else {
                break;
            }
        }
        let at = at + usize::from(c.is(at, '@'));
        self.s.name(at).is_some() && self.s.ends_type(at) || self.s.keyword(at) == Some("operator")
    }

    /// Whether the name at `i` can be an attribute's: `[Fact]`, or the
    /// `Trait` of `[assembly: Fact, Trait("a")]`.
    fn is_attribute(&self, i: usize) -> bool {
        let c = &self.s.c;
        let Some(&open) = self.brackets.last() else {
            return false;
        };
        if !c.is(open, '[') || open > 0 && self.is_type_end(open - 1) {
            return false;
        }
        let first = i == open + 1 || i == open + 3 && c.is(open + 2, ':');
        first || c.is(i - 1, ',')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(facts: &Facts) -> BTreeSet<String> {
        facts.uses.iter().map(|u| u.path.join(".")).collect()
    }

    #[test]
    fn reads_what_a_file_declares() {
        let f = read(
            r#"
using System;
using static App.Helpers;
using Alias = App.Real;
global using App.Shared;
namespace App.Outer
{
    using Inner.Things;
    file class Vault<T, U> : Base<T>, IVault where T : class
    {
        public enum Kind { First, [Old] Second = 2 }
        public delegate T Made<V>(V from);
        partial record Item(string Name);
        public int Count { get; set; }
        public static void Close<W>(this Vault<T, U> vault) { var local = 1; }
        void Open() { }
    }
}
"#,
        );
        let types: Vec<&str> = f
            .scopes
            .iter()
            .filter(|s| s.kind.is_some())
            .map(|s| s.full.as_str())
            .collect();
        assert_eq!(
            types,
            [
                "App.Outer.Vault`2",
                "App.Outer.Vault`2.Kind",
                "App.Outer.Vault`2.Made`1",
                "App.Outer.Vault`2.Item",
            ]
        );
        assert!(f.scopes[0].usings.namespaces.contains("System"));
        assert!(f.scopes[0].usings.aliases.contains_key("Alias"));
        assert_eq!(f.scopes[0].usings.types.len(), 1);
        assert!(f.globals.namespaces.contains("App.Shared"));
        assert!(f.scopes[1].usings.namespaces.contains("Inner.Things"));
        let vault = &f.scopes[2];
        assert!(vault.kind.unwrap().file_only);
        assert!(f.scopes[5].kind.unwrap().partial);
        assert_eq!(vault.bases, [["Base`1"], ["IVault"]]);
        let all = |set: &BTreeSet<String>| set.iter().cloned().collect::<Vec<_>>().join(" ");
        assert_eq!(all(&vault.members), "Close Count Open local vault");
        assert_eq!(all(&vault.parameters), "T U W");
        assert_eq!(all(&vault.extensions), "Close");
        assert_eq!(all(&vault.methods), "Open");
    }

    #[test]
    fn tells_types_from_other_names() {
        let f = read(
            r#"
class A
{
    void B(C c, D? d, E[] e, List<F, (G, int)> f)
    {
        H.Call(I: 1, J ? K : L);
        M();
        var n = new N { O = P.Q, R = { } };
        S = (T)n;
        if (a < U && b > V.W) X.Y.Z(typeof(AA));
        global::BB.CC.Go();
        (DD, int) dd = x is not EE and { FF: 1 };
        foreach (var g in GG) HH.Go(c.II);
        return y switch { JJ.KK => 1, _ => 2 };
    }
}
"#,
        );
        let found = names(&f).into_iter().collect::<Vec<_>>().join(" ");
        assert_eq!(
            found,
            "AA BB.CC C D DD E EE F G GG H HH J JJ.KK K L List`2 N P.Q T U V.W X.Y \
             _ a b c.II n x y"
        );
    }
}
