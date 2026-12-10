//! The files list by layer (`L`): the changed files grouped under the
//! layers `.rrrev/arch.toml` names, top layer first, without opening the
//! architecture view. Only there when the project has that file.

use super::{App, View};
use crate::arch::Project;

/// A layer and the changed files in it, in the diff's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerGroup {
    pub title: String,
    pub files: Vec<usize>,
}

/// What a file outside every layer goes under.
const NO_LAYER: &str = "Outside the layers";

/// The diff's files under the layers they belong to, in the order the
/// config draws them. A file goes to the first view that has it in a
/// layer; layers with no changed files are left out, and files in none go
/// last.
pub fn group_files<'a>(
    paths: impl IntoIterator<Item = &'a str>,
    project: &Project,
) -> Vec<LayerGroup> {
    let named = project.views.len() > 1;
    let mut groups: Vec<LayerGroup> = project
        .views
        .iter()
        .flat_map(|view| {
            view.config.layers.iter().map(move |layer| LayerGroup {
                title: if named {
                    format!("{} › {}", view.name, layer.name)
                } else {
                    layer.name.clone()
                },
                files: Vec::new(),
            })
        })
        .collect();
    let mut outside = Vec::new();
    for (file, path) in paths.into_iter().enumerate() {
        let mut first = 0;
        let found = project.views.iter().find_map(|view| {
            let at = view.config.layer_of(path).map(|layer| first + layer);
            first += view.config.layers.len();
            at
        });
        match found {
            Some(group) => groups[group].files.push(file),
            None => outside.push(file),
        }
    }
    groups.retain(|g| !g.files.is_empty());
    if !outside.is_empty() {
        groups.push(LayerGroup {
            title: NO_LAYER.to_string(),
            files: outside,
        });
    }
    groups
}

impl App {
    /// Takes the project's `.rrrev/arch.toml`, read by the main loop; `None`
    /// when there isn't one, which hides the toggle.
    pub fn set_arch_config(&mut self, project: Option<Project>) {
        self.layer_groups = project
            .as_ref()
            .map(|p| group_files(self.diff.files.iter().map(|f| f.path()), p));
        self.arch_config = project;
    }

    /// Whether the project has layers to group the files by.
    pub fn has_layers(&self) -> bool {
        self.layer_groups.is_some()
    }

    /// The layers the files list shows, when it's grouped by them.
    pub fn file_groups(&self) -> Option<&[LayerGroup]> {
        match &self.layer_groups {
            Some(groups) if self.by_layer && self.view == View::Files => Some(groups),
            _ => None,
        }
    }

    /// The pages in the order they're listed: the files by layer when the
    /// list is grouped, else as they come.
    pub(super) fn page_order(&self) -> Vec<usize> {
        match self.file_groups() {
            Some(groups) => groups
                .iter()
                .flat_map(|g| g.files.iter().copied())
                .collect(),
            None => (0..self.page_count()).collect(),
        }
    }

    /// Where each page is in `page_order`, by page.
    pub(super) fn page_ranks(&self) -> Vec<usize> {
        let order = self.page_order();
        let mut ranks = vec![0; order.len()];
        for (rank, &page) in order.iter().enumerate() {
            ranks[page] = rank;
        }
        ranks
    }

    /// Where `page` is in `page_order`.
    pub(super) fn page_rank(&self, page: usize) -> usize {
        match self.file_groups() {
            Some(_) => self.page_ranks().get(page).copied().unwrap_or(page),
            None => page,
        }
    }

    /// `L`: the files list grouped by layer, or flat again. From the plan
    /// or the stack, it goes to the files list grouped.
    pub(super) fn toggle_by_layer(&mut self) {
        if !self.has_layers() {
            self.message = Some(format!(
                "No {} here to group the files by layer",
                crate::arch::config::PATH
            ));
            return;
        }
        if self.view != View::Files {
            self.by_layer = true;
            self.show_view(View::Files);
        } else {
            self.by_layer = !self.by_layer;
        }
        self.message = Some(
            if self.by_layer {
                "Files by layer"
            } else {
                "Files as they come"
            }
            .to_string(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;
    use crate::app::Action;

    const CONFIG: &str = r#"
[[layer]]
name = "ui"
position = 1
paths = ["src/ui/**"]

[[layer]]
name = "core"
position = 2
paths = ["src/core/**"]
"#;

    fn layered_app() -> App {
        let mut app = app_with(vec![
            file("src/core/a.rs", &[1]),
            file("README.md", &[1]),
            file("src/ui/b.rs", &[1]),
            file("src/core/c.rs", &[1]),
        ]);
        app.set_arch_config(Some(Project::parse(CONFIG).unwrap()));
        app
    }

    #[test]
    fn groups_files_by_layer_top_first_with_the_rest_last() {
        let app = layered_app();
        let groups = app.layer_groups.as_deref().unwrap();
        let shape: Vec<(&str, &[usize])> = groups
            .iter()
            .map(|g| (g.title.as_str(), g.files.as_slice()))
            .collect();
        assert_eq!(
            shape,
            [
                ("ui", &[2][..]),
                ("core", &[0, 3][..]),
                ("Not in a layer", &[1][..])
            ]
        );
    }

    #[test]
    fn names_the_view_when_there_are_several() {
        let project = Project::parse(
            r#"
[[view]]
name = "server"
[[view.layer]]
name = "api"
position = 1
paths = ["server/**"]

[[view]]
name = "client"
[[view.layer]]
name = "pages"
position = 1
paths = ["client/**"]
"#,
        )
        .unwrap();
        let groups = group_files(["client/x.ts", "server/y.rs"], &project);
        let titles: Vec<&str> = groups.iter().map(|g| g.title.as_str()).collect();
        assert_eq!(titles, ["server › api", "client › pages"]);
    }

    #[test]
    fn off_by_default_and_only_with_a_config() {
        let mut app = sample_app();
        assert!(!app.has_layers());
        app.update(Action::ToggleByLayer);
        assert!(!app.by_layer);
        assert!(app.message.as_deref().unwrap().contains("arch.toml"));

        let app = layered_app();
        assert!(app.has_layers());
        assert!(app.file_groups().is_none());
    }

    #[test]
    fn file_motions_follow_the_layers() {
        let mut app = layered_app();
        app.update(Action::ToggleByLayer);
        assert!(app.file_groups().is_some());
        // The diff opens on its first file, which the layers list second.
        assert_eq!(app.page, 0);
        app.update(Action::NextFile(1));
        assert_eq!(app.page, 3);
        app.update(Action::NextFile(1));
        assert_eq!(app.page, 1);
        app.update(Action::NextFile(1));
        assert_eq!(app.page, 1);
        assert_eq!(app.message.as_deref(), Some("Last file"));
        app.update(Action::PrevFile(usize::MAX));
        assert_eq!(app.page, 2);
        app.update(Action::PrevFile(1));
        assert_eq!(app.message.as_deref(), Some("First file"));
        assert_eq!(app.page_position(), "file 1/4");

        app.update(Action::ToggleByLayer);
        assert!(app.file_groups().is_none());
        app.update(Action::NextFile(1));
        assert_eq!(app.page, 3);
    }

    #[test]
    fn unreviewed_jumps_follow_the_layers() {
        let mut app = layered_app();
        app.update(Action::ToggleByLayer);
        app.update(Action::PrevFile(usize::MAX));
        assert_eq!(app.page, 2);
        // First the hunk of the file it's on, then on down the layers.
        let pages: Vec<usize> = (0..3)
            .map(|_| {
                app.update(Action::NextUnreviewed(1));
                app.page
            })
            .collect();
        assert_eq!(pages, [2, 0, 3]);
    }

    #[test]
    fn survives_a_reload() {
        let mut app = layered_app();
        app.update(Action::ToggleByLayer);
        app.reload_diff(crate::diff::Diff::new(vec![
            file("src/ui/b.rs", &[2]),
            file("src/core/a.rs", &[1]),
        ]));
        assert!(app.by_layer);
        let groups = app.file_groups().unwrap();
        assert_eq!(groups[0].files, [0]);
        assert_eq!(groups[1].files, [1]);
    }
}
