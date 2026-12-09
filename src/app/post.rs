//! Posting the review to the GitHub pull request it's of: the verdict, its
//! message and every comment, as one review.

use super::{App, Effect};
use crate::export::{self, Export};
use crate::github::{Posted, Review};

/// A review ready to post, while the "post it?" question waits: what goes
/// out, and the comments it was made from, for posting it again with every
/// comment in the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostReview {
    pub review: Review,
    pub export: Export,
}

impl PostReview {
    /// How many comments go on lines, and how many in the body.
    pub fn counts(&self) -> (usize, usize) {
        let placed = self.review.comments.len();
        (placed, self.export.comments.len() - placed)
    }
}

impl App {
    /// `p` on the verdict page: asks before posting the review.
    pub(super) fn ask_to_post(&mut self) {
        let Some(pr) = &self.pull_request else {
            self.message = Some("Posting is for pull requests: review one with `rrrev pr`".into());
            return;
        };
        if self.posting.is_some() {
            self.message = Some("Already posting the review…".into());
            return;
        }
        let export = export::collect(&self.title, &self.diff, &self.review);
        let review = Review::new(pr, &export);
        if review.is_empty() {
            self.message = Some(
                "Nothing to post yet: pick a verdict, write a message or leave a comment".into(),
            );
            return;
        }
        self.confirm_post = Some(PostReview { review, export });
    }

    /// Answers the "post it?" question.
    pub fn answer_post(&mut self, post: bool) {
        self.message = None;
        let Some(prompt) = self.confirm_post.take().filter(|_| post) else {
            return;
        };
        let Some(pr) = self.pull_request.clone() else {
            return;
        };
        self.message = Some(format!("Posting the review to PR #{}…", pr.number));
        // What goes out now: comments written while it posts stay.
        self.posting = Some(self.review.comments().iter().map(|c| c.id).collect());
        self.effect = Some(Effect::PostReview {
            pr: Box::new(pr),
            post: Box::new(prompt),
        });
    }

    /// Called when the post from `Effect::PostReview` is done. Once on
    /// GitHub, the comments and verdict posted are cleared here, so they
    /// can't go out twice.
    pub fn finish_post(&mut self, result: anyhow::Result<Posted>) {
        let Some(ids) = self.posting.take() else {
            return;
        };
        let number = self.pull_request.as_ref().map_or(0, |pr| pr.number);
        match result {
            Ok(posted) => {
                for id in ids {
                    self.review.delete_comment(id);
                }
                self.review.set_verdict(None);
                self.rebuild_rows();
                let mut message = format!("Posted the review to PR #{number}");
                if let Some(url) = posted.url {
                    message += &format!(": {url}");
                }
                if posted.moved_to_body {
                    message +=
                        " · GitHub couldn't place the comments on lines, so they're in its body";
                }
                self.message = Some(message);
            }
            Err(e) => self.message = Some(format!("error: could not post the review: {e:#}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;
    use crate::app::VerdictAction;
    use crate::github::{PullRequest, RepoSlug};
    use crate::review::{Comment, Verdict, VerdictKind};

    fn pr() -> PullRequest {
        PullRequest {
            number: 7,
            title: "Feature".into(),
            url: "https://github.com/octo/cat/pull/7".into(),
            repo: RepoSlug {
                host: "github.com".into(),
                owner: "octo".into(),
                name: "cat".into(),
            },
            base_ref: "main".into(),
            head_ref: "feature".into(),
            head: "abc".into(),
            base: "def".into(),
        }
    }

    fn add_comment(app: &mut App, text: &str) -> u64 {
        let hunk = app.diff.files[0].hunks[0].id.clone();
        app.review.add_comment(Comment {
            id: 0,
            hunk,
            path: "a.rs".into(),
            start: 0,
            end: 0,
            old_lines: None,
            new_lines: Some((1, 1)),
            code: vec!["+x".into()],
            text: text.into(),
        })
    }

    #[test]
    fn only_a_pull_request_can_be_posted_to() {
        let mut app = sample_app();
        app.verdict_action(VerdictAction::Post);
        assert!(app.confirm_post.is_none());
        assert!(app.message.as_deref().unwrap().contains("rrrev pr"));
    }

    #[test]
    fn nothing_to_say_is_not_posted() {
        let mut app = sample_app();
        app.pull_request = Some(pr());
        app.verdict_action(VerdictAction::Post);
        assert!(app.confirm_post.is_none());
        assert!(
            app.message
                .as_deref()
                .unwrap()
                .starts_with("Nothing to post")
        );
    }

    #[test]
    fn posts_after_a_yes_and_clears_what_went_out() {
        let mut app = sample_app();
        app.pull_request = Some(pr());
        let posted = add_comment(&mut app, "Why?");
        app.review.set_verdict(Some(Verdict {
            kind: VerdictKind::RequestChanges,
            message: "Some things".into(),
        }));

        app.verdict_action(VerdictAction::Post);
        assert_eq!(app.confirm_post.as_ref().unwrap().counts(), (1, 0));
        app.answer_post(false);
        assert!(app.confirm_post.is_none() && app.effect.is_none());

        app.verdict_action(VerdictAction::Post);
        app.answer_post(true);
        let Some(Effect::PostReview { post, .. }) = app.effect.take() else {
            panic!("no post");
        };
        assert_eq!(post.review.event, "REQUEST_CHANGES");
        assert_eq!(post.review.body, "Some things");

        // Written while it posts, so not in it.
        let later = add_comment(&mut app, "And this?");
        app.finish_post(Ok(Posted {
            url: Some("https://github.com/octo/cat/pull/7#pullrequestreview-1".into()),
            moved_to_body: false,
        }));
        assert!(app.review.comment(posted).is_none());
        assert!(app.review.comment(later).is_some());
        assert!(app.review.verdict().is_none());
        assert!(
            app.message
                .as_deref()
                .unwrap()
                .contains("pullrequestreview-1")
        );
    }

    #[test]
    fn a_failed_post_keeps_everything() {
        let mut app = sample_app();
        app.pull_request = Some(pr());
        let id = add_comment(&mut app, "Why?");
        app.verdict_action(VerdictAction::Post);
        app.answer_post(true);
        app.finish_post(Err(anyhow::anyhow!("HTTP 404")));
        assert!(app.review.comment(id).is_some());
        assert!(app.message.as_deref().unwrap().starts_with("error:"));
    }
}
