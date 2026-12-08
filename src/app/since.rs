//! The change sets made to a jj stack's layers since their original
//! versions: the versions rrrev first saw them at, kept in the review
//! state. The whole stack stays the default view; `I` switches to the
//! change sets, `o` orders them, and `O` (or `:reset-original`) starts
//! over from the stack as it is.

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

    /// `o`: the change sets latest first, or layer by layer.
    pub(super) fn toggle_change_set_order(&mut self) {
        if !self.interdiff {
            self.message = Some("The order is for the change sets (`I`)".to_string());
            return;
        }
        self.stack_order = !self.stack_order;
        self.source_generation += 1;
    }

    /// `O`: asks before the stack as it is now becomes the original.
    pub(super) fn ask_to_reset_originals(&mut self) {
        if self.diff.layers.is_empty() {
            self.message = Some("Originals are for jj stacks (`rrrev jj`)".to_string());
            return;
        }
        self.confirm_reset = true;
    }

    /// Answers the "start over from here?" question.
    pub fn answer_reset_originals(&mut self, reset: bool) {
        self.message = None;
        if std::mem::take(&mut self.confirm_reset) && reset {
            self.reset_originals();
        }
    }

    /// How many layers differ from their originals, and how many there are.
    pub fn layers_changed_since_original(&self) -> (usize, usize) {
        let originals = self.review.originals();
        let changed = self
            .diff
            .layers
            .iter()
            .filter(|l| originals.get(&l.change) != Some(&l.version))
            .count();
        (changed, self.diff.layers.len())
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

    #[test]
    fn the_order_applies_to_the_change_sets() {
        let mut app = stack(&[("a", "a1")]);
        app.toggle_change_set_order();
        assert!(!app.stack_order && app.message.is_some());
        app.toggle_interdiff();
        app.toggle_change_set_order();
        assert!(app.stack_order);
        assert_eq!(app.source_generation, 2);
    }

    #[test]
    fn resetting_asks_what_it_will_do_first() {
        let mut app = stack(&[("a", "a1"), ("b", "b1")]);
        app.record_originals();
        app.diff.layers = vec![layer("a", "a2"), layer("b", "b1")];
        app.ask_to_reset_originals();
        assert!(app.confirm_reset);
        assert_eq!(app.layers_changed_since_original(), (1, 2));
        // No keeps everything.
        app.answer_reset_originals(false);
        assert!(!app.confirm_reset);
        assert_eq!(app.review.originals()["a"], "a1");
        // Yes starts over.
        app.ask_to_reset_originals();
        app.answer_reset_originals(true);
        assert_eq!(app.review.originals()["a"], "a2");
        assert_eq!(app.layers_changed_since_original(), (0, 2));
    }

    #[test]
    fn resetting_needs_a_jj_stack() {
        let mut app = stack(&[]);
        app.ask_to_reset_originals();
        assert!(!app.confirm_reset && app.message.is_some());
    }
}
