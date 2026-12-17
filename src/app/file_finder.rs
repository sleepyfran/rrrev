//! The file finder (`<space><space>`): a fuzzy search over the review's
//! files and the rest of the repository, with the files the review changes
//! ranked higher. A file the review changes opens in the diff; any other
//! opens in the file view. `C-o` comes back.

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use super::goto::Target;
use super::{App, Effect, Row};
use crate::diff::Source;
use crate::input::{InputAction, TextInput};
use crate::repo_files::RepoFiles;

/// Keys in the finder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinderAction {
    Input(InputAction),
    Down(usize),
    Up(usize),
    Open,
    Close,
}

/// A file the finder can open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    /// The diff's file, for one the review changes.
    pub file: Option<usize>,
}

/// An entry that matches the query, with the characters that matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub entry: usize,
    /// Indices of the matched characters in the path, in order.
    pub indices: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct FileFinder {
    pub input: TextInput,
    pub entries: Vec<Entry>,
    /// The entries that match, best first.
    pub matches: Vec<Match>,
    pub selected: usize,
    /// Whether a `.grep-scope` narrowed the repository's files.
    pub scoped: bool,
    /// Whether the repository's files are still being listed.
    pub loading: bool,
}

impl FileFinder {
    /// The review's files, in the diff's order, while the rest of the
    /// repository is being listed.
    fn new(changed: Vec<Entry>) -> Self {
        let mut finder = Self {
            input: TextInput::default(),
            entries: changed,
            matches: Vec::new(),
            selected: 0,
            scoped: false,
            loading: true,
        };
        finder.refilter();
        finder
    }

    /// The rest of the repository, after the review's files, which stay
    /// whether or not the scope covers them. The entry under the cursor
    /// stays under it.
    fn add_repo(&mut self, repo: RepoFiles) {
        let known: std::collections::HashSet<&str> =
            self.entries.iter().map(|e| e.path.as_str()).collect();
        let fresh: Vec<Entry> = repo
            .paths
            .into_iter()
            .filter(|path| !known.contains(path.as_str()))
            .map(|path| Entry { path, file: None })
            .collect();
        self.entries.extend(fresh);
        self.scoped = repo.scoped;
        self.loading = false;
        let current = self.matches.get(self.selected).map(|m| m.entry);
        self.refilter();
        if let Some(at) = current.and_then(|c| self.matches.iter().position(|m| m.entry == c)) {
            self.selected = at;
        }
    }

    pub fn query(&self) -> &str {
        self.input.text()
    }

    pub fn current(&self) -> Option<&Entry> {
        let m = self.matches.get(self.selected)?;
        self.entries.get(m.entry)
    }

    /// Ranks the entries against the query: smart case, fzf's syntax
    /// (`'exact`, `^start`, `end$`, `!not`), and a boost for the review's
    /// files. With no query, everything in the order it came.
    fn refilter(&mut self) {
        self.selected = 0;
        let query = self.input.text().trim();
        if query.is_empty() {
            self.matches = (0..self.entries.len())
                .map(|entry| Match {
                    entry,
                    indices: Vec::new(),
                })
                .collect();
            return;
        }
        let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
        let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
        let (mut buf, mut indices) = (Vec::new(), Vec::new());
        let mut scored: Vec<(u32, Match)> = Vec::new();
        for (i, entry) in self.entries.iter().enumerate() {
            indices.clear();
            let haystack = Utf32Str::new(&entry.path, &mut buf);
            let Some(score) = pattern.indices(haystack, &mut matcher, &mut indices) else {
                continue;
            };
            // Half again for a file the review changes: ahead of a match
            // as good elsewhere, behind a much better one.
            let score = if entry.file.is_some() {
                score.saturating_add(score / 2)
            } else {
                score
            };
            indices.sort_unstable();
            indices.dedup();
            scored.push((
                score,
                Match {
                    entry: i,
                    indices: indices.iter().map(|&i| i as usize).collect(),
                },
            ));
        }
        let entries = &self.entries;
        scored.sort_by(|(a, ma), (b, mb)| {
            let (pa, pb) = (&entries[ma.entry].path, &entries[mb.entry].path);
            b.cmp(a).then(pa.len().cmp(&pb.len())).then(pa.cmp(pb))
        });
        self.matches = scored.into_iter().map(|(_, m)| m).collect();
    }
}

impl App {
    /// `<space><space>`: opens the finder on the review's files and asks
    /// the main loop for the rest, which in a big repository takes a moment.
    pub(super) fn find_file(&mut self) {
        let changed = self
            .diff
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| Entry {
                path: f.path().to_string(),
                file: Some(i),
            })
            .collect();
        self.file_finder = Some(FileFinder::new(changed));
        self.effect = Some(Effect::ListFiles);
    }

    /// The repository's files, from the main loop, for the finder if it's
    /// still open.
    pub fn finish_list_files(&mut self, files: Result<RepoFiles, String>) {
        let Some(finder) = self.file_finder.as_mut().filter(|f| f.loading) else {
            return;
        };
        match files {
            Ok(files) => finder.add_repo(files),
            Err(e) => {
                // The review's own files can still be found.
                finder.loading = false;
                self.message = Some(format!("Only the review's files: {e}"));
            }
        }
    }

    pub fn finder_action(&mut self, action: FinderAction) {
        self.message = None;
        let Some(finder) = self.file_finder.as_mut() else {
            return;
        };
        let last = finder.matches.len().saturating_sub(1);
        match action {
            FinderAction::Down(n) => finder.selected = finder.selected.saturating_add(n).min(last),
            FinderAction::Up(n) => finder.selected = finder.selected.saturating_sub(n),
            FinderAction::Close | FinderAction::Input(InputAction::Cancel) => {
                self.file_finder = None
            }
            FinderAction::Open | FinderAction::Input(InputAction::Submit) => {
                let entry = finder.current().cloned();
                self.file_finder = None;
                if let Some(entry) = entry {
                    self.open_entry(entry);
                }
            }
            FinderAction::Input(InputAction::Newline | InputAction::OpenEditor) => {}
            FinderAction::Input(input) => {
                let before = finder.input.text().to_string();
                finder.input.apply(input);
                if finder.input.text() != before {
                    finder.refilter();
                }
            }
        }
    }

    /// A file the review changes at its header in the diff, else the file
    /// read from disk by the main loop.
    fn open_entry(&mut self, entry: Entry) {
        let Some(file) = entry.file else {
            self.effect = Some(Effect::OpenFile { path: entry.path });
            return;
        };
        let at = self
            .stops(
                |row| matches!(row, Row::File { file: f } if *f == file),
                |_| false,
            )
            .first()
            .copied();
        let Some((page, row)) = at else {
            self.message = Some(format!("{} isn't on any page", entry.path));
            return;
        };
        self.jumps.push(self.here());
        self.file_view = None;
        self.focus = super::Focus::Diff;
        self.open_page(page, row);
        self.scroll = row;
    }

    /// A file outside the review, read from disk: the file view at its top.
    pub fn finish_open_file(&mut self, path: String, lines: Result<Source, String>) {
        let lines = match lines {
            Ok(lines) => lines,
            Err(e) => {
                self.message = Some(format!("{path}: {e}"));
                return;
            }
        };
        self.jumps.push(self.here());
        self.file_view = None;
        self.focus = super::Focus::Diff;
        self.go_to_target(&Target {
            path,
            line: 0,
            column: 0,
            lines,
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::test_support::*;
    use super::*;
    use crate::app::Action;

    fn repo(paths: &[&str]) -> RepoFiles {
        RepoFiles {
            paths: paths.iter().map(|p| p.to_string()).collect(),
            scoped: false,
        }
    }

    fn typed(app: &mut App, text: &str) {
        for c in text.chars() {
            app.finder_action(FinderAction::Input(InputAction::Insert(c)));
        }
    }

    fn shown(app: &App) -> Vec<String> {
        let finder = app.file_finder.as_ref().unwrap();
        finder
            .matches
            .iter()
            .map(|m| finder.entries[m.entry].path.clone())
            .collect()
    }

    fn open_with(app: &mut App, paths: &[&str]) {
        app.update(Action::FindFile);
        assert_eq!(app.effect.take(), Some(Effect::ListFiles));
        app.finish_list_files(Ok(repo(paths)));
    }

    #[test]
    fn lists_the_reviews_files_first_without_repeating_them() {
        let mut app = sample_app();
        let changed: Vec<String> = app.diff.files.iter().map(|f| f.path().into()).collect();
        let mut paths = vec!["docs/guide.md", "zzz.rs"];
        paths.push(&changed[0]);
        open_with(&mut app, &paths);
        let list = shown(&app);
        assert_eq!(list[..changed.len()], changed[..]);
        assert_eq!(list[changed.len()..], ["docs/guide.md", "zzz.rs"]);
    }

    #[test]
    fn ranks_the_reviews_files_ahead_of_matches_as_good() {
        let mut app = app_with(vec![file("src/b/mod.rs", &[1])]);
        open_with(&mut app, &["src/a/mod.rs", "src/c/mod.rs", "README.md"]);
        typed(&mut app, "mod");
        assert_eq!(shown(&app)[0], "src/b/mod.rs");
        assert!(!shown(&app).contains(&"README.md".to_string()));
        // The matched characters are kept for the list to light up.
        let finder = app.file_finder.as_ref().unwrap();
        assert_eq!(finder.matches[0].indices, vec![6, 7, 8]);
        // A much better match elsewhere still wins.
        app.finder_action(FinderAction::Input(InputAction::ClearToStart));
        typed(&mut app, "readme");
        assert_eq!(shown(&app), vec!["README.md"]);
    }

    #[test]
    fn opens_a_changed_file_in_the_diff_and_comes_back() {
        let mut app = sample_app();
        let last = app.diff.files.len() - 1;
        let path = app.diff.files[last].path().to_string();
        let before = (app.page, app.cursor);
        open_with(&mut app, &[]);
        typed(&mut app, &path);
        app.finder_action(FinderAction::Open);
        assert!(app.file_finder.is_none());
        assert_eq!(app.current_row(), Some(Row::File { file: last }));
        app.update(Action::JumpBack);
        assert_eq!((app.page, app.cursor), before);
    }

    #[test]
    fn opens_other_files_in_the_file_view() {
        let mut app = sample_app();
        open_with(&mut app, &["docs/guide.md"]);
        typed(&mut app, "guide");
        app.finder_action(FinderAction::Down(3));
        app.finder_action(FinderAction::Input(InputAction::Submit));
        assert_eq!(
            app.effect.take(),
            Some(Effect::OpenFile {
                path: "docs/guide.md".into()
            })
        );
        app.finish_open_file("docs/guide.md".into(), Ok(Arc::new(vec!["# Guide".into()])));
        let view = app.file_view.as_ref().expect("the file view");
        assert_eq!((view.path.as_str(), view.line_no()), ("docs/guide.md", 1));
        app.update(Action::JumpBack);
        assert!(app.file_view.is_none());
    }

    #[test]
    fn nothing_matching_and_empty_files_are_harmless() {
        let mut app = app_with(Vec::new());
        open_with(&mut app, &[]);
        app.finder_action(FinderAction::Down(1));
        app.finder_action(FinderAction::Open);
        assert!(app.file_finder.is_none() && app.effect.is_none());

        open_with(&mut app, &["empty.txt"]);
        typed(&mut app, "nothing like it");
        assert!(shown(&app).is_empty());
        app.finder_action(FinderAction::Up(2));
        app.finder_action(FinderAction::Open);
        assert!(app.effect.is_none());

        app.finish_open_file("empty.txt".into(), Ok(Arc::new(Vec::new())));
        for action in [Action::Down(1), Action::Bottom, Action::NextHunk(1)] {
            app.update(action);
        }
        assert!(app.file_view.is_some());
        app.finish_open_file("gone.txt".into(), Err("not found".into()));
        assert_eq!(app.message.as_deref(), Some("gone.txt: not found"));
    }

    #[test]
    fn keeps_the_query_and_cursor_when_the_rest_arrives() {
        let mut app = app_with(vec![file("src/one.rs", &[1]), file("src/two.rs", &[1])]);
        app.update(Action::FindFile);
        assert!(app.file_finder.as_ref().unwrap().loading);
        typed(&mut app, "rs");
        app.finder_action(FinderAction::Down(1));
        let before = app.file_finder.as_ref().unwrap().current().cloned();
        app.finish_list_files(Ok(RepoFiles {
            paths: vec!["a.rs".into(), "src/one.rs".into()],
            scoped: true,
        }));
        let finder = app.file_finder.as_ref().unwrap();
        assert!(!finder.loading && finder.scoped);
        assert_eq!(finder.query(), "rs");
        assert_eq!(finder.current().cloned(), before);
        assert_eq!(finder.entries.len(), 3);
        // A listing that comes after the finder closed goes nowhere.
        app.finder_action(FinderAction::Close);
        app.finish_list_files(Ok(RepoFiles::default()));
        assert!(app.file_finder.is_none());
    }

    #[test]
    fn a_failed_listing_still_finds_the_reviews_files() {
        let mut app = sample_app();
        app.update(Action::FindFile);
        app.finish_list_files(Err("no git".into()));
        let finder = app.file_finder.as_ref().unwrap();
        assert!(!finder.loading);
        assert_eq!(finder.entries.len(), app.diff.files.len());
        assert!(app.message.as_deref().unwrap().contains("no git"));
    }

    #[test]
    fn escape_closes_without_opening() {
        let mut app = sample_app();
        open_with(&mut app, &["a.rs"]);
        app.finder_action(FinderAction::Close);
        assert!(app.file_finder.is_none() && app.effect.is_none());
    }
}
