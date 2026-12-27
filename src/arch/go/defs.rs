//! The functions a Go file defines: funcs, methods and what its interfaces
//! ask for.

use super::SYNTAX;
use crate::arch::functions::{Code, Def, Kind};
use crate::arch::lex;

/// The functions `text` defines, in order, leaving out ones nested inside
/// another function.
pub fn definitions(text: &str) -> Vec<Def> {
    let stripped = lex::strip(text, &SYNTAX, false);
    let c = Code::new(&stripped);
    let mut defs = Vec::new();
    let mut i = 0;
    while i < c.toks.len() {
        i = match c.ident(i) {
            // Elsewhere on a line, it's a type: `var hook func(error)`.
            Some("func") if starts_line(&c, i) => match func(&c, i, text) {
                Some((def, end)) => {
                    defs.push(def);
                    end + 1
                }
                None => i + 1,
            },
            Some("type") if c.is(i + 1, '(') => {
                let close = c.matching(i + 1).unwrap_or(c.toks.len());
                let mut j = i + 2;
                while j < close {
                    j = type_spec(&c, j, close, text, &mut defs);
                }
                close + 1
            }
            Some("type") => type_spec(&c, i + 1, c.toks.len(), text, &mut defs),
            // Past the values of a `var`, which can have functions in them.
            _ => past(&c, i),
        };
    }
    defs
}

/// The token after `i`, or after the bracket it opens. `<` isn't one here:
/// it's in `1 << 20` and `<-chan int`.
fn past(c: &Code, i: usize) -> usize {
    let close = if c.is(i, '<') { None } else { c.matching(i) };
    close.unwrap_or(i) + 1
}

/// Whether the token at `i` is the first on its line, or after a `;`.
fn starts_line(c: &Code, i: usize) -> bool {
    let (Some(before), Some(at)) = (c.toks.get(i.wrapping_sub(1)), c.toks.get(i)) else {
        return true;
    };
    before.kind == Kind::Punct(';') || c.code[before.end..at.start].contains('\n')
}

/// From `i`, the first token past the brackets there that starts a line.
fn next_line(c: &Code, mut i: usize, end: usize) -> usize {
    while i < end && !starts_line(c, i) {
        i = past(c, i);
    }
    i.min(end)
}

/// Reads the type whose name is at `i`, and gives the token after it.
fn type_spec(c: &Code, i: usize, end: usize, text: &str, defs: &mut Vec<Def>) -> usize {
    let mut j = i + 1;
    // Type parameters, but not the `[]` of a slice.
    if c.is(j, '[')
        && !c.is(j + 1, ']')
        && let Some(close) = c.matching(j)
    {
        j = close + 1;
    }
    if c.is(j, '=') {
        j += 1;
    }
    if let Some(owner) = c.ident(i)
        && c.ident(j) == Some("interface")
        && c.is(j + 1, '{')
        && let Some(close) = c.matching(j + 1)
    {
        let mut k = j + 2;
        while k < close {
            let after = next_line(c, k + 1, close);
            if let Some(name) = c.ident(k)
                && c.is(k + 1, '(')
                && let Some(params) = c.matching(k + 1)
            {
                let mut last = after - 1;
                if c.is(last, ';') {
                    last -= 1;
                }
                defs.push(def(c, (k, k, last), Some(owner), name, params, text));
            }
            k = after;
        }
        j = close + 1;
    }
    next_line(c, j, end)
}

/// The function or method at `i`, and the token it ends on.
fn func(c: &Code, i: usize, text: &str) -> Option<(Def, usize)> {
    let mut at = i + 1;
    let mut owner = None;
    if c.is(at, '(') {
        let close = c.matching(at)?;
        // The last name before any type parameters: `(l *List[T])`.
        let args = (at..close).find(|&j| c.is(j, '[')).unwrap_or(close);
        owner = Some((at..args).rev().find_map(|j| c.ident(j))?);
        at = close + 1;
    }
    let name = c.ident(at)?;
    let mut open = at + 1;
    if c.is(open, '[') {
        open = c.matching(open)? + 1;
    }
    if !c.is(open, '(') {
        return None;
    }
    let params = c.matching(open)?;
    // To the body, or the end of the line when it's written elsewhere.
    let mut k = params + 1;
    while k < c.toks.len() && !starts_line(c, k) {
        if c.is(k, '{') && !is_type(c, k) {
            break;
        }
        k = past(c, k);
    }
    let end = if c.is(k, '{') && !starts_line(c, k) {
        c.matching(k)?
    } else {
        k - 1
    };
    Some((def(c, (i, at, end), owner, name, params, text), end))
}

/// Whether the `{` at `k` is a type's: `interface{}`.
fn is_type(c: &Code, k: usize) -> bool {
    matches!(c.ident(k - 1), Some("interface" | "struct"))
}

/// The function from token `start` to `end`, whose name is at `at` and whose
/// parameters end on `params`.
fn def(
    c: &Code,
    (start, at, end): (usize, usize, usize),
    owner: Option<&str>,
    name: &str,
    params: usize,
    text: &str,
) -> Def {
    let qualified = owner.map_or(name.to_string(), |o| format!("{o}.{name}"));
    let open = (at..params).find(|&j| c.is(j, '(') && c.matching(j) == Some(params));
    let list = c.between(open.unwrap_or(params), params);
    // What it returns: up to the body, or all that's left.
    let mut k = params + 1;
    while k <= end && !(c.is(k, '{') && !is_type(c, k)) {
        k = past(c, k);
    }
    let returns = c.between(params, k);
    // Without the last comma of a list over several lines.
    let signature = format!("{qualified}({list}) {returns}").replace(",)", ")");
    let from = c.toks[start].start;
    Def {
        name: name.to_string(),
        qualified,
        signature: signature.trim_end().to_string(),
        text: text[from..c.toks[end].end].to_string(),
        name_at: c.toks[at].start,
        start: from,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_signatures() {
        let text = r#"package é

import "fmt"

const most = 10 << 20
var late func(err error)
var hook = func(a int) int { return a }

type Alias = interface{ Close() error }
type Slice []interface{ No() }

type (
	// Store keeps items.
	Store[K comparable] interface {
		Get(ctx context.Context, key K) (Item, error) // one
		fmt.Stringer
		Each(func(Item) bool); Len() int
		Any() interface{}
	}
	Item struct{ Do func(int) }
)

// Open does "it".
func Open(
	path string, // where
	opts ...Option,
) (*Server, error) {
	inner := func(x int) {}
	return nil, nil
}

func (s *Server) Handle(w http.ResponseWriter, _ *http.Request) { fmt.Println("}`") }
func (l List[T]) Map(f func(T) T) List[T] { return l }
func (Server) quote() string { return `\` + "é{" }
func Max[T cmp.Ordered](a, b T) T { return a }
func any() interface{} { return struct{}{} }
func pick() func(int) (string, error) { return nil }
func events() <-chan int { return nil }
func long() (
	n int,
	err error,
) {
	return
}
func asm(x uint64) uint64
func named() (n int, err error) { return }
func init() {}
"#;
        let defs = definitions(text);
        let signatures: Vec<_> = defs.iter().map(|d| d.signature.as_str()).collect();
        assert_eq!(
            signatures,
            [
                "Alias.Close() error",
                "Store.Get(ctx context.Context, key K) (Item, error)",
                "Store.Each(func(Item) bool)",
                "Store.Len() int",
                "Store.Any() interface{}",
                "Open(path string, opts ...Option) (*Server, error)",
                "Server.Handle(w http.ResponseWriter, _ *http.Request)",
                "List.Map(f func(T) T) List[T]",
                "Server.quote() string",
                "Max(a, b T) T",
                "any() interface{}",
                "pick() func(int) (string, error)",
                "events() <-chan int",
                "long() (n int, err error)",
                "asm(x uint64) uint64",
                "named() (n int, err error)",
                "init()",
            ]
        );
        for d in &defs {
            assert!(text[d.name_at..].starts_with(&d.name), "{}", d.name);
            assert!(text[d.start..].starts_with(&d.text), "{}", d.name);
        }
        let whole = |name: &str| defs.iter().find(|d| d.name == name).unwrap().text.as_str();
        assert_eq!(
            whole("quote"),
            "func (Server) quote() string { return `\\` + \"é{\" }"
        );
        assert_eq!(whole("asm"), "func asm(x uint64) uint64");
        assert_eq!(whole("Each"), "Each(func(Item) bool)");
    }

    #[test]
    fn odd_input_is_fine() {
        let whole = "type (\nA[T any] interface { F(x int) (é, error); G() }\n)\nfunc (t *T[K]) F(a, b int) (c C) { `x` }\nfunc g() interface{}\n";
        for end in 0..=whole.len() {
            if let (Some(a), Some(b)) = (whole.get(..end), whole.get(end..)) {
                definitions(a);
                definitions(b);
            }
        }
        for text in [
            "func",
            "func (",
            "func ()",
            "func () f()",
            "type",
            "type (",
            "type A",
            "}",
        ] {
            definitions(text);
        }
    }
}
