//! The change sets made to a jj stack's layers since their original
//! versions: the versions rrrev first saw them at, kept in the review
//! state. The whole stack stays the default view; `I` switches to the
//! change sets, and `:reset-original` starts over from the stack as it is.

use super::App;

impl App {
    /// `I`: the change sets made to each layer since its original version,
    /// or the whole stack again. The loop loads the diff for it.
    pub(super) fn toggle_interdiff(&mut self) {
        if !self.interdiff && self.diff.layers.is_empty() {
            self.message =
                Some("Change sets since the original are for jj stacks (`rrrev jj`)".to_string());
            return;
        }
        self.interdiff = !self.interdiff;
        self.source_generation += 1;
    }

    /// Keeps the version of every layer seen for the first time as its
    /// original. Layers seen before keep theirs.
    pub fn record_originals(&mut self) {
        for layer in &self.diff.layers {
            self.review.record_original(&layer.change, &layer.version);
        }
    }

    /// `:reset-original`: every layer as it is now is its original, so `I`
    /// starts over from here.
    pub(super) fn reset_originals(&mut self) {
        if self.diff.layers.is_empty() {
            self.message = Some("Originals are for jj stacks (`rrrev jj`)".to_string());
            return;
        }
        for layer in &self.diff.layers {
            self.review.reset_original(&layer.change, &layer.version);
        }
        self.message = Some("The stack as it is now is the original".to_string());
        if self.interdiff {
            self.source_generation += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::file;
    use super::*;
    use crate::diff::{Diff, Revision};

    fn layer(change: &str, version: &str) -> Revision {
        Revision {
            change: change.into(),
            version: version.into(),
        }
    }

    fn stack(layers: &[(&str, &str)]) -> App {
        let mut diff = Diff::new(vec![file("a.rs", &[1])]);
        diff.layers = layers.iter().map(|&(c, v)| layer(c, v)).collect();
        App::new(String::new(), diff, Default::default())
    }

    #[test]
    fn the_first_version_seen_stays_the_original() {
        let mut app = stack(&[("a", "a1"), ("b", "b1")]);
        app.record_originals();
        app.diff.layers = vec![layer("a", "a2"), layer("b", "b1"), layer("c", "c1")];
        app.record_originals();
        let originals = app.review.originals();
        assert_eq!(originals["a"], "a1");
        assert_eq!(originals["b"], "b1");
        assert_eq!(originals["c"], "c1");
    }

    #[test]
    fn resetting_makes_the_stack_as_it_is_the_original() {
        let mut app = stack(&[("a", "a1")]);
        app.record_originals();
        app.diff.layers = vec![layer("a", "a2")];
        app.interdiff = true;
        app.reset_originals();
        assert_eq!(app.review.originals()["a"], "a2");
        // The change sets on screen are gone, so they're loaded again.
        assert_eq!(app.source_generation, 1);
    }

    #[test]
    fn change_sets_need_a_jj_stack() {
        let mut app = stack(&[]);
        app.toggle_interdiff();
        assert!(!app.interdiff);
        assert!(app.message.is_some());

        let mut app = stack(&[("a", "a1")]);
        app.toggle_interdiff();
        assert!(app.interdiff);
        assert_eq!(app.source_generation, 1);
        app.toggle_interdiff();
        assert!(!app.interdiff);
    }
}
