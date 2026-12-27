//! C#'s methods, constructors and computed properties, for telling which
//! ones a review changes.

use super::super::functions::{Code, Def};
use super::syntax::{MODIFIERS, Source, TypeDecl};
use super::text::strip;

/// A type around, and the token its body closes on.
struct Owner {
    close: usize,
    name: String,
    is_interface: bool,
}

/// The functions `text` defines, in order. Operators, indexers and
/// finalizers are left out: nothing calls them by name.
pub fn definitions(text: &str) -> Vec<Def> {
    let code = strip(text, false);
    let s = Source::new(&code);
    let kept = strip(text, true);
    let reader = Reader {
        // The same tokens over the text with its strings, for signatures to
        // show a parameter's default.
        shown: Code {
            code: &kept,
            toks: s.c.toks.clone(),
        },
        s,
        text,
    };
    reader.read()
}

struct Reader<'a> {
    s: Source<'a>,
    shown: Code<'a>,
    text: &'a str,
}

impl Reader<'_> {
    fn read(&self) -> Vec<Def> {
        let c = &self.s.c;
        let mut defs = Vec::new();
        let mut owners: Vec<Owner> = Vec::new();
        let mut i = 0;
        while i < c.toks.len() {
            while owners.last().is_some_and(|o| i > o.close) {
                owners.pop();
            }
            if c.is(i, '{') || c.is(i, '}') || c.is(i, ';') {
                i += 1;
                continue;
            }
            let start = self.past_attributes(i);
            let head = self.past_modifiers(start);
            if self.s.keyword(head) == Some("namespace") {
                i = self.past(head, |c, k| c.is(k, '{') || c.is(k, ';'));
                continue;
            }
            if let Some(decl) = self.s.type_decl(head) {
                i = self.type_at(start, decl, &mut owners, &mut defs);
                continue;
            }
            // `extension(Vault vault) { … }`: its members are the class's.
            if !owners.is_empty()
                && self.s.keyword(head) == Some("extension")
                && c.is(self.s.past_angles(head + 1), '(')
            {
                i = self.past(head, |c, k| c.is(k, '{') || c.is(k, ';'));
                continue;
            }
            let (def, next) = self.member(start, head, owners.last());
            defs.extend(def);
            i = next.max(i + 1);
        }
        defs
    }

    /// Past the next token `stop` accepts, or the end.
    fn past(&self, from: usize, stop: impl Fn(&Code, usize) -> bool) -> usize {
        let toks = self.s.c.toks.len();
        self.s.c.until(from, false, stop).map_or(toks, |k| k + 1)
    }

    fn past_attributes(&self, mut i: usize) -> usize {
        while self.s.c.is(i, '[')
            && let Some(close) = self.s.c.matching(i)
        {
            i = close + 1;
        }
        i
    }

    fn past_modifiers(&self, mut i: usize) -> usize {
        while self.s.keyword(i).is_some_and(|w| MODIFIERS.contains(&w)) {
            i += 1;
        }
        i
    }

    /// Reads a type's head, and says where its body starts, or what comes
    /// after it when it has none.
    fn type_at(
        &self,
        start: usize,
        decl: TypeDecl,
        owners: &mut Vec<Owner>,
        defs: &mut Vec<Def>,
    ) -> usize {
        let c = &self.s.c;
        let name = c.ident(decl.name).unwrap_or_default();
        let full = match owners.last() {
            Some(o) => format!("{}.{name}", o.name),
            None => name.to_string(),
        };
        let mut after = self.s.past_angles(decl.name + 1);
        // A primary constructor: `record Item(string Name)`.
        if c.is(after, '(')
            && let Some(close) = c.matching(after)
        {
            defs.push(self.def(
                name,
                format!("{full}.{name}"),
                format!("{full}({})", self.shown.between(after, close)),
                (start, close),
                decl.name,
            ));
            after = close + 1;
        }
        let Some(open) = c.until(after, false, |c, k| c.is(k, '{') || c.is(k, ';')) else {
            return c.toks.len();
        };
        if !c.is(open, '{') {
            return open + 1;
        }
        let close = c.matching(open);
        if decl.is_enum {
            return close.map_or(c.toks.len(), |close| close + 1);
        }
        owners.push(Owner {
            close: close.unwrap_or(c.toks.len()),
            name: full,
            is_interface: decl.is_interface,
        });
        open + 1
    }

    /// The member or top-level statement at `start`, whose modifiers end at
    /// `head`: its function, if it's one, and what comes after it.
    fn member(&self, start: usize, head: usize, owner: Option<&Owner>) -> (Option<Def>, usize) {
        let c = &self.s.c;
        let stop = |c: &Code, k: usize| "{};=".chars().any(|p| c.is(k, p));
        let Some(stop) = c.until(head, false, stop) else {
            // Something doesn't pair up: go on with the next token.
            return (None, start + 1);
        };
        let skipped = (head..stop).any(|k| {
            c.is(k, '~') || matches!(self.s.keyword(k), Some("operator" | "event" | "delegate"))
        });
        let found = (!skipped)
            .then(|| match self.s.parameters(head, stop) {
                Some((name, open)) => self.method(start, head, name, open, owner),
                None => owner.and_then(|o| self.property(start, head, stop, o)),
            })
            .flatten();
        if let Some((def, end)) = found {
            return (Some(def), end + 1);
        }
        let end = self.body_end(stop).unwrap_or(stop);
        (None, if c.is(stop, '}') { stop } else { end + 1 })
    }

    /// The last token of what starts at `at`: a block, a `=> value;`, a
    /// `= value;` or just a `;`.
    fn body_end(&self, at: usize) -> Option<usize> {
        let c = &self.s.c;
        if c.is(at, '{') {
            c.matching(at)
        } else if c.is(at, '=') {
            c.until(at, false, |c, k| c.is(k, ';'))
        } else {
            c.is(at, ';').then_some(at)
        }
    }

    fn method(
        &self,
        start: usize,
        head: usize,
        name: usize,
        open: usize,
        owner: Option<&Owner>,
    ) -> Option<(Def, usize)> {
        let c = &self.s.c;
        let word = c.ident(name)?;
        let close = c.matching(open)?;
        // Past what a constructor passes on and a method's constraints.
        let at = c.until(close + 1, false, |c, k| "{};=".chars().any(|p| c.is(k, p)))?;
        let end = self.body_end(at)?;
        let params = self.shown.between(open, close);
        let written = self.written_name(name);
        let own_name = owner.and_then(|o| o.name.rsplit('.').next());
        let (qualified, signature) = match owner {
            Some(o) if written == head && own_name == Some(word) => {
                let is_static = (start..head).any(|k| self.s.keyword(k) == Some("static"));
                let before = if is_static { "static " } else { "" };
                (
                    format!("{}.{before}{word}", o.name),
                    format!("{before}{}({params})", o.name),
                )
            }
            _ => {
                let returns = self.type_text(head, written)?;
                // Without a type around it's a program's local function,
                // which can't go without a body.
                if owner.is_none() && c.is(end, ';') && at == end {
                    return None;
                }
                let qualified = self.qualify(written, name, owner);
                let signature = format!("{returns} {qualified}({params})");
                (qualified, signature)
            }
        };
        let def = self.def(word, qualified, signature, (start, end), name);
        Some((def, end))
    }

    /// The property at `start` whose name comes before `stop`, when it
    /// computes something; an interface's always counts.
    fn property(
        &self,
        start: usize,
        head: usize,
        stop: usize,
        owner: &Owner,
    ) -> Option<(Def, usize)> {
        let c = &self.s.c;
        let name = stop.checked_sub(1).filter(|&n| n > head)?;
        let word = self.s.name(name)?;
        let arrow = c.pair(stop, '=', '>');
        if !arrow && !c.is(stop, '{') {
            return None;
        }
        let end = self.body_end(stop)?;
        let computes = arrow
            || owner.is_interface
            || (stop + 1..end).any(|k| {
                matches!(self.s.keyword(k), Some("get" | "set" | "init"))
                    && (c.is(k + 1, '{') || c.pair(k + 1, '=', '>'))
            });
        if !computes {
            return None;
        }
        let written = self.written_name(name);
        let kind = self.type_text(head, written)?;
        let qualified = self.qualify(written, name, Some(owner));
        let signature = format!("{kind} {qualified}");
        let def = self.def(word, qualified, signature, (start, end), name);
        // `{ get => …; } = value;`
        let end = if c.is(end + 1, '=') {
            self.body_end(end + 1).unwrap_or(end)
        } else {
            end
        };
        Some((def, end))
    }

    /// Where the name at `name` starts with the interface it's for:
    /// `IVault.Save`.
    fn written_name(&self, name: usize) -> usize {
        let c = &self.s.c;
        let mut at = name;
        while at >= 2 && c.is(at - 1, '.') {
            let before = at - 2;
            at = match self.s.opens.get(&before) {
                Some(open) => open.saturating_sub(1),
                None => before,
            };
        }
        at
    }

    fn qualify(&self, written: usize, name: usize, owner: Option<&Owner>) -> String {
        let c = &self.s.c;
        let name = squeeze(&c.code[c.toks[written].start..c.toks[name].end]);
        owner.map_or(name.clone(), |o| format!("{}.{name}", o.name))
    }

    /// The type written from `from` up to `to`, if one can be there.
    fn type_text(&self, from: usize, to: usize) -> Option<String> {
        let c = &self.s.c;
        let to = to - usize::from(to > 0 && c.is(to - 1, '@'));
        let last = to.checked_sub(1).filter(|&l| l >= from)?;
        let first = match self.s.keyword(from) {
            Some("ref") => from + 1,
            _ => from,
        };
        let fits = c.is(first, '(') || c.is(first, '@') || self.s.ends_type(first);
        fits.then(|| squeeze(&c.code[c.toks[from].start..c.toks[last].end]))
    }

    fn def(
        &self,
        name: &str,
        qualified: String,
        signature: String,
        (start, end): (usize, usize),
        name_at: usize,
    ) -> Def {
        let toks = &self.s.c.toks;
        Def {
            name: name.to_string(),
            qualified,
            signature,
            text: self.text[toks[start].start..toks[end].end].to_string(),
            name_at: toks[name_at].start,
            start: toks[start].start,
        }
    }
}

/// `text` on one line, with single spaces.
fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signatures(text: &str) -> Vec<String> {
        definitions(text).into_iter().map(|d| d.signature).collect()
    }

    #[test]
    fn reads_methods_constructors_and_properties() {
        let text = r##"
using System;
using var log = Log.Open();
namespace App.Vaults;

[Serializable]
public sealed partial class Vault<T>(IStore store, string name = "a, b") : Base(store), IVault
    where T : class, new()
{
    private const string Key = "void Fake() {}";
    private readonly Func<int, Task> _go = async x => { await Run(x); };
    public Item Item { get; private set; } = new() { Name = "x" };
    public int Count => items.Count(i => i > 0);
    public static event Action<int>? Changed;
    public string Title
    {
        get { return "}"; }
        set => _title = value;
    } = "";

    static Vault() { }
    public Vault(IStore store) : this(store, "x") { }
    ~Vault() { }

    [Fact, Trait("a", "b")]
    public async Task<Dictionary<string, List<T>>> SaveAsync<U>(
        [NotNull] Item item, // the item
        CancellationToken token = default)
        where U : new()
    {
        void Inner() { }
        if (a < b) { Go(); }
    }

    private static (int Count, string? Name) Split(this string s, char c = ',') => (1, $"{s} {{");
    void IVault.Close() { }
    IEnumerator<T> IEnumerable<T>.GetEnumerator() => throw null;
    public static bool operator ==(Vault<T> a, Vault<T> b) => true;
    public static implicit operator Vault<T>(string s) => new(s);
    public T this[int i] => items[i];
    protected abstract ref int @default();
#region Kinds
    public enum Kind { A, B = 2 }
    public record struct Entry(string Key);
    public delegate void Handler(int x);
    private class Node { internal int[]? Walk() { return null; } }
#endregion
}

interface IVault
{
    int Count { get; }
    void Close();
    string Describe() => "";
}

static class Extensions
{
    extension(Vault vault)
    {
        public bool IsFull => true;
        public void Empty() { }
    }
}
"##;
        assert_eq!(
            signatures(text),
            [
                "Vault(IStore store, string name = \"a, b\")",
                "int Vault.Count",
                "string Vault.Title",
                "static Vault()",
                "Vault(IStore store)",
                "Task<Dictionary<string, List<T>>> Vault.SaveAsync([NotNull] Item item, CancellationToken token = default)",
                "(int Count, string? Name) Vault.Split(this string s, char c = ',')",
                "void Vault.IVault.Close()",
                "IEnumerator<T> Vault.IEnumerable<T>.GetEnumerator()",
                "ref int Vault.default()",
                "Vault.Entry(string Key)",
                "int[]? Vault.Node.Walk()",
                "int IVault.Count",
                "void IVault.Close()",
                "string IVault.Describe()",
                "bool Extensions.IsFull",
                "void Extensions.Empty()",
            ]
        );
        let defs = definitions(text);
        assert_eq!(defs[4].name, "Vault", "called by its type's name");
        assert_eq!(defs[7].name, "Close");
        for def in &defs {
            assert!(text[def.start..].starts_with(&def.text));
            assert!(text[def.name_at..].starts_with(&def.name));
        }
        assert!(defs[5].text.starts_with("public async"));
        assert!(defs[5].text.ends_with("Go(); }\n    }"));
    }

    #[test]
    fn reads_a_programs_own_functions() {
        let text = "var app = Build(args);\napp.MapGet(\"/\", () => { return 1; });\nawait app.Run();\nif (x) { Go(); } else { Stop(); }\nreturn Done();\n\nstatic int Done() => 0;\nasync Task Go() { }\n";
        assert_eq!(signatures(text), ["int Done()", "Task Go()"]);
    }

    #[test]
    fn odd_input_is_fine() {
        let whole = "namespace é.B { [A(\"é\")] class Ñ<T>(int a) : B { (int, int) F<T>(int é = 1) => $\"{é:x}\"; int I.P { get => 1; } = 2; Ñ() : this(1) { } } }";
        for end in (0..=whole.len()).filter(|&i| whole.is_char_boundary(i)) {
            definitions(&whole[..end]);
            definitions(&whole[end..]);
        }
        for text in [
            "",
            "}",
            "{",
            "class",
            "class A {",
            "int F(",
            ")",
            "[",
            "=> ;",
            "@",
            "a.b(",
        ] {
            definitions(text);
        }
        assert_eq!(signatures("class A { } } int B() { }"), ["int B()"]);
    }
}
