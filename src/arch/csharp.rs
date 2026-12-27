//! C#: which files a file uses, by type name. A name is looked up the way
//! the compiler does it: in the types around it, the namespaces around
//! those, then what the file (or its project) has `using`s for. Extension
//! methods are followed too, when it's clear which one is called.

mod facts;
mod functions;
mod names;
mod syntax;
mod text;

use std::collections::BTreeSet;

pub(super) use functions::definitions;
pub use names::uses;

pub const EXTENSIONS: &[&str] = &["cs"];

/// Every name `text` mentions in code, for finding who calls what.
pub(super) fn idents(text: &str) -> BTreeSet<String> {
    let code = text::strip(text, false);
    let s = syntax::Source::new(&code);
    let mut names = BTreeSet::new();
    for i in 0..s.c.toks.len() {
        let Some(word) = s.word(i) else { continue };
        names.insert(word.to_string());
        // `[Fact]` calls `FactAttribute`'s constructor.
        if i > 0 && (s.c.is(i - 1, '[') || s.c.is(i - 1, ',')) {
            names.insert(format!("{word}Attribute"));
        }
    }
    names
}
