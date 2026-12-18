//! The files by layer (`L`): the changed files grouped under the layers
//! `.rrrev/arch.toml` names, top layer first, without opening the
//! architecture view. Inside each layer they follow the order the change
//! reads in, from where it starts to what that calls, once the
//! architecture has been read in the background. In a stack, each stack
//! layer splits into them instead, with the files of each in that same
//! order, read for one stack layer at a time as the cursor gets to it.
//! Only there when the project has that file.

use std::collections::HashMap;
use std::ops::Range;

use super::{App, ArchState, View};
use crate::arch::Project;

/// A file's place in the order the change reads in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFlow {
    /// Where it comes in the whole order.
    pub rank: usize,
    /// Whether the change starts here.
    pub entry: bool,
    /// Where it sits in its layer's tree.
    pub branch: Branch,
    /// What puts it in order among its layer's files: where its tree's top
    /// comes in, the top before what's under it, then where it comes in.
    pub(super) sort: (usize, bool, usize),
}

/// Puts `files` in the order the change reads in; the ones the flow has no
/// place for stay as they came, after the rest.
pub(super) fn sort_by_flow(files: &mut [usize], flow: &[Option<FileFlow>]) {
    files.sort_by_key(|&f| match flow.get(f).and_then(Option::as_ref) {
        Some(flow) => (0, flow.sort),
        None => (1, (0, false, 0)),
    });
}

/// Where a file sits in its layer: at the top, or under the file that
/// leads to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Branch {
    /// Nothing in its layer leads to it: where the change starts, or where
    /// it comes in from another layer.
    Root,
    /// Reached from the root above it through files of the same layer;
    /// `last` for the root's last one.
    Child { last: bool },
}

/// A layer and the changed files in it, in the diff's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerGroup {
    pub title: String,
    pub files: Vec<usize>,
}

/// What a file outside every layer goes under.
const NO_LAYER: &str = "Outside the layers";

/// The files, given as `(index, path)`, under the layers they belong to, in
/// the order the config draws them. A file goes to the first view that has
/// it in a layer; layers with no changed files are left out, and files in
/// none go last.
pub fn group_files<'a>(
    paths: impl IntoIterator<Item = (usize, &'a str)>,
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
    for (file, path) in paths {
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

/// Every layer's title, in the order the config draws them, named as
/// [`group_files`] names its groups.
pub fn layer_titles(project: &Project) -> Vec<String> {
    let named = project.views.len() > 1;
    project
        .views
        .iter()
        .flat_map(|view| {
            view.config.layers.iter().map(move |layer| {
                if named {
                    format!("{} › {}", view.name, layer.name)
                } else {
                    layer.name.clone()
                }
            })
        })
        .collect()
}

/// The title of the layer `path` is in, as [`layer_titles`] has it; `None`
/// outside every layer.
pub fn layer_title_of(project: &Project, path: &str) -> Option<String> {
    let mut first = 0;
    let at = project.views.iter().find_map(|view| {
        let at = view.config.layer_of(path).map(|layer| first + layer);
        first += view.config.layers.len();
        at
    })?;
    layer_titles(project).into_iter().nth(at)
}

impl App {
    /// Takes the project's `.rrrev/arch.toml`, read by the main loop; `None`
    /// when there isn't one, which hides the toggle.
    pub fn set_arch_config(&mut self, project: Option<Project>) {
        self.layer_groups = project
            .as_ref()
            .map(|p| group_files(self.diff.files.iter().map(|f| f.path()).enumerate(), p));
        self.arch_config = project;
        self.flow.clear();
        self.flowed.clear();
        self.place_stack();
    }

    /// Reads the architecture in the background when the files are grouped
    /// by layer and aren't in reading order yet. In a stack that's the
    /// stack layer the cursor is in.
    pub(super) fn want_flow(&mut self) {
        if !self.by_layer || self.layer_groups.is_none() {
            return;
        }
        let scope = self.arch_scope();
        if self.is_stack() {
            // A change set can't be read on its own; its files keep the
            // diff's order. The architecture view has its own read going.
            let alone = scope.is_some() || self.arch.whole;
            if self.view != View::Stack || self.arch.open || !alone {
                return;
            }
        }
        if self.flowed.contains(&scope) {
            return;
        }
        let fresh = self.arch.fingerprint == self.diff.fingerprint() && self.arch.layer == scope;
        match self.arch.state {
            ArchState::Loading { .. } => {}
            ArchState::Ready(_) if fresh => self.apply_flow(),
            ArchState::Missing | ArchState::Failed(_) if fresh => {}
            _ if self.effect.is_none() => self.load_arch(),
            _ => {}
        }
    }

    /// Puts each layer's files in the order the change reads in, from the
    /// architecture just read, as trees: each file nothing in its layer
    /// leads to, then the files it leads to within the layer under it.
    /// Files it has no place for keep the diff's order, after the rest. In a
    /// stack it does this for the stack layer the architecture was read
    /// for, or all of them when it was read for the whole stack.
    pub(super) fn apply_flow(&mut self) {
        let Some(project) = &self.arch_config else {
            return;
        };
        let stack = self.is_stack();
        let scope = self.arch.layer;
        // Each changed module's rank, whether it's an entry point, and the
        // path of what calls it; the first view to place a path wins.
        let mut placed: HashMap<String, (usize, bool, Option<String>)> = HashMap::new();
        for view in self.arch.views() {
            let arch = &view.arch;
            for &m in &arch.flow.order {
                let Some(step) = &arch.flow.steps[m] else {
                    continue;
                };
                let rank = placed.len();
                placed.entry(arch.modules[m].path.clone()).or_insert((
                    rank,
                    step.entry,
                    step.from.map(|f| arch.modules[f].path.clone()),
                ));
            }
        }
        let files = &self.diff.files;
        // The files the architecture covers, each stack layer on its own:
        // the same path comes once per layer.
        let ranges: Vec<Range<usize>> = match (stack, scope) {
            (false, _) => std::iter::once(0..files.len()).collect(),
            (true, Some(layer)) => vec![self.diff.sections[layer].files.clone()],
            (true, None) => self.diff.sections.iter().map(|s| s.files.clone()).collect(),
        };
        let place: Vec<Option<&(usize, bool, Option<String>)>> =
            files.iter().map(|f| placed.get(f.path())).collect();
        let mut flow = std::mem::take(&mut self.flow);
        flow.resize(files.len(), None);
        for range in ranges {
            let index: HashMap<&str, usize> = range.clone().map(|i| (files[i].path(), i)).collect();
            let caller: Vec<Option<usize>> = place
                .iter()
                .map(|p| p.and_then(|(_, _, from)| index.get(from.as_deref()?).copied()))
                .collect();
            let mut groups = match (stack, &self.layer_groups) {
                (false, Some(groups)) => groups.clone(),
                _ => group_files(range.clone().map(|f| (f, files[f].path())), project),
            };
            let mut group_of = vec![None; files.len()];
            for (g, group) in groups.iter().enumerate() {
                for &f in &group.files {
                    group_of[f] = Some(g);
                }
            }
            // The top of `file`'s tree: up its callers while they're placed
            // and in the same layer.
            let root = |file: usize| {
                let mut at = file;
                for _ in 0..files.len() {
                    match caller[at] {
                        Some(up)
                            if up != file
                                && place[up].is_some()
                                && group_of[up] == group_of[file] =>
                        {
                            at = up
                        }
                        _ => break,
                    }
                }
                at
            };
            let roots: Vec<usize> = (0..files.len()).map(root).collect();
            for group in &mut groups {
                for &f in &group.files {
                    flow[f] = place[f].map(|&(rank, entry, _)| FileFlow {
                        rank,
                        entry,
                        branch: Branch::Root,
                        sort: (place[roots[f]].map_or(0, |p| p.0), roots[f] != f, rank),
                    });
                }
                sort_by_flow(&mut group.files, &flow);
                for (i, &f) in group.files.iter().enumerate() {
                    if roots[f] == f {
                        continue;
                    }
                    let Some(own) = &mut flow[f] else {
                        continue;
                    };
                    let next = group.files.get(i + 1);
                    own.branch = Branch::Child {
                        last: next.is_none_or(|&n| roots[n] != roots[f] || roots[n] == n),
                    };
                }
            }
            if !stack {
                self.layer_groups = Some(groups);
            }
        }
        self.flow = flow;
        match scope {
            Some(_) => {
                self.flowed.insert(scope);
            }
            None => {
                self.flowed.insert(None);
                self.flowed.extend((0..self.diff.sections.len()).map(Some));
            }
        }
        if stack {
            self.replace_stack();
        }
    }

    /// Where `file` comes in the order the change reads in, while the files
    /// list shows it grouped by layer.
    pub fn file_flow(&self, file: usize) -> Option<&FileFlow> {
        self.file_groups()?;
        self.flow.get(file)?.as_ref()
    }

    /// The config the stack splits its layers by, while `L` is on.
    pub(super) fn stack_split(&self) -> Option<&Project> {
        self.arch_config.as_ref().filter(|_| self.by_layer)
    }

    /// Whether the project has layers to group the files by.
    pub fn has_layers(&self) -> bool {
        self.layer_groups.is_some()
    }

    /// The layers the files list shows, when it's grouped by them. Never in
    /// a stack, where the same path can come once per stack layer: there the
    /// stack view does the grouping.
    pub fn file_groups(&self) -> Option<&[LayerGroup]> {
        match &self.layer_groups {
            Some(groups) if self.by_layer && self.view == View::Files && !self.is_stack() => {
                Some(groups)
            }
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

    /// `L`: the files list grouped by layer, or flat again. In a stack it
    /// splits each stack layer into the files' layers, or puts it back
    /// whole.
    pub(super) fn toggle_by_layer(&mut self) {
        if !self.has_layers() {
            self.message = Some(format!(
                "No {} here to group the files by layer",
                crate::arch::config::PATH
            ));
            return;
        }
        if self.is_stack() {
            self.toggle_stack_split();
            return;
        }
        self.by_layer = !self.by_layer;
        self.message = Some(
            if self.by_layer {
                "Files by layer"
            } else {
                "Files as they come"
            }
            .to_string(),
        );
        self.want_flow();
    }

    fn toggle_stack_split(&mut self) {
        let by_layer = self.view != View::Stack || !self.by_layer;
        self.reland(|app| {
            app.by_layer = by_layer;
            app.place_stack();
        });
        if self.view != View::Stack {
            self.show_view(View::Stack);
            if self.view != View::Stack {
                return;
            }
        }
        self.message = Some(
            if self.by_layer {
                "Each stack layer by the files' layers"
            } else {
                "Each stack layer whole"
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
    fn by_layer_reads_the_architecture_and_follows_the_calls_in_each_layer() {
        let (mut app, views) = flowing_app();
        app.update(Action::ToggleByLayer);
        let Some(crate::app::Effect::LoadArch {
            job, span: None, ..
        }) = app.effect.take()
        else {
            panic!("no load");
        };
        assert!(!app.arch.open, "the architecture view stays shut");
        // Until it's read, the files keep the diff's order.
        assert_eq!(app.file_groups().unwrap()[1].files, [0, 1]);
        assert_eq!(app.file_flow(2), None);

        app.finish_arch(job, Ok(Some(views)));
        let shape: Vec<(&str, &[usize])> = app
            .file_groups()
            .unwrap()
            .iter()
            .map(|g| (g.title.as_str(), g.files.as_slice()))
            .collect();
        assert_eq!(shape, [("ui", &[2][..]), ("core", &[1, 0][..])]);
        let flow = app.file_flow(2).unwrap();
        assert!(flow.entry);
        assert!(!app.file_flow(0).unwrap().entry);
        // `]f` follows the same order.
        assert_eq!(app.page_order(), [2, 1, 0]);

        app.update(Action::ToggleByLayer);
        assert_eq!(app.file_flow(2), None);
        assert_eq!(app.page_order(), [0, 1, 2]);
    }

    #[test]
    fn each_layer_is_a_tree_under_what_nothing_in_it_leads_to() {
        use super::Branch::{Child, Root};
        let app = flowing_app_by_layer();
        let branches: Vec<Option<Branch>> =
            (0..3).map(|f| app.file_flow(f).map(|s| s.branch)).collect();
        // `b` starts it; `c` comes in from `ui` and leads to `a`.
        assert_eq!(
            branches,
            [Some(Child { last: true }), Some(Root), Some(Root)]
        );
    }

    #[test]
    fn a_file_that_comes_back_through_another_layer_starts_its_own_tree() {
        use super::Branch::{Child, Root};
        // `c` calls `x` in the layer above, which calls back down into
        // `y`, and calls `z` itself: `z` sits under `c`, and `y` after it.
        let (mut app, views) = crate::app::test_support::flowing_app_of(&[
            ("src/ui/page.tsx", &["b"]),
            ("src/ui/b.tsx", &["c"]),
            ("src/ui/x.tsx", &["y"]),
            ("src/core/c.ts", &["x", "z"]),
            ("src/core/y.ts", &[]),
            ("src/core/z.ts", &[]),
        ]);
        app.update(Action::ToggleByLayer);
        let Some(crate::app::Effect::LoadArch { job, .. }) = app.effect.take() else {
            panic!("no load");
        };
        app.finish_arch(job, Ok(Some(views)));
        let name = |f: usize| {
            app.diff.files[f]
                .path()
                .rsplit('/')
                .next()
                .unwrap()
                .to_string()
        };
        let shape: Vec<Vec<(String, Branch)>> = app
            .file_groups()
            .unwrap()
            .iter()
            .map(|g| {
                g.files
                    .iter()
                    .map(|&f| (name(f), app.file_flow(f).unwrap().branch))
                    .collect()
            })
            .collect();
        let row = |n: &str, b: Branch| (n.to_string(), b);
        assert_eq!(
            shape,
            [
                vec![row("b.tsx", Root), row("x.tsx", Root)],
                vec![
                    row("c.ts", Root),
                    row("z.ts", Child { last: true }),
                    row("y.ts", Root),
                ],
            ]
        );
    }

    #[test]
    fn a_stack_layer_split_by_layer_follows_the_calls_once_that_layer_is_read() {
        use crate::diff::{Diff, Point, Span};
        let (flat, views) = flowing_app();
        let project = flat.arch_config.clone();
        let paths = ["src/core/a.ts", "src/core/c.ts", "src/ui/b.tsx"];
        let files = |paths: &[&str]| paths.iter().map(|p| file(p, &[1])).collect();
        let span = || Span {
            old: Point::Disk,
            new: Point::Disk,
        };
        let diff = Diff::sectioned(vec![
            ("#1".into(), String::new(), files(&paths)),
            ("#2".into(), String::new(), files(&paths[..1])),
        ])
        .with_spans(vec![span(), span()]);
        let mut app = App::new(String::new(), diff, crate::review::ReviewState::default());
        app.set_arch_config(project);
        app.update(Action::ToggleByLayer);
        let order = |app: &App| -> Vec<Vec<usize>> {
            app.pages()
                .iter()
                .map(|p| p.hunks.iter().map(|&(f, _)| f).collect())
                .collect()
        };
        // Until it's read, the files keep the diff's order.
        assert_eq!(order(&app), [vec![2], vec![0, 1], vec![3]]);
        let Some(crate::app::Effect::LoadArch {
            job, span: Some(_), ..
        }) = app.effect.take()
        else {
            panic!("no load of the first layer");
        };
        app.finish_arch(job, Ok(Some(views.clone())));
        assert_eq!(order(&app), [vec![2], vec![1, 0], vec![3]]);

        // Moving to the next layer reads that one, and keeps the first's order.
        app.update(Action::NextLayer(1));
        let Some(crate::app::Effect::LoadArch { job, .. }) = app.effect.take() else {
            panic!("no load of the second layer");
        };
        app.finish_arch(job, Ok(Some(views)));
        assert_eq!(order(&app), [vec![2], vec![1, 0], vec![3]]);
        // Back in the first layer it isn't read again.
        app.update(Action::PrevLayer(1));
        assert!(app.effect.is_none());
    }

    #[test]
    fn by_layer_reuses_an_architecture_already_read() {
        let (mut app, views) = flowing_app();
        app.update(Action::OpenArch);
        let Some(crate::app::Effect::LoadArch { job, .. }) = app.effect.take() else {
            panic!("no load");
        };
        app.finish_arch(job, Ok(Some(views)));
        app.update(Action::Quit);
        app.update(Action::ToggleByLayer);
        assert!(app.effect.is_none());
        assert_eq!(app.page_order(), [2, 1, 0]);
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
                (NO_LAYER, &[1][..])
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
        let groups = group_files([(0, "client/x.ts"), (1, "server/y.rs")], &project);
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

    fn layered_stack() -> App {
        let diff = crate::diff::Diff::sectioned(vec![
            (
                "#1 core".into(),
                String::new(),
                vec![file("src/core/a.rs", &[1])],
            ),
            (
                "#2 both".into(),
                String::new(),
                vec![
                    file("src/core/a.rs", &[1]),
                    file("README.md", &[1]),
                    file("src/ui/b.rs", &[2]),
                ],
            ),
        ]);
        let mut app = App::new(String::new(), diff, Default::default());
        app.set_arch_config(Some(Project::parse(CONFIG).unwrap()));
        app
    }

    /// Each stack page's layer, group and title.
    fn stack_shape(app: &App) -> Vec<(usize, Option<usize>, &str)> {
        app.stack
            .iter()
            .map(|p| {
                (
                    p.place.layer,
                    p.place.group.map(|(i, _)| i),
                    p.title.as_str(),
                )
            })
            .collect()
    }

    #[test]
    fn in_a_stack_splits_each_layer_by_the_files_layers() {
        let mut app = layered_stack();
        assert_eq!(app.view, View::Stack);
        assert_eq!(
            stack_shape(&app),
            [(0, None, "#1 core"), (1, None, "#2 both")]
        );

        app.update(Action::ToggleByLayer);
        assert_eq!(app.view, View::Stack);
        assert_eq!(
            stack_shape(&app),
            [
                (0, Some(0), "core"),
                (1, Some(0), "ui"),
                (1, Some(1), "core"),
                (1, Some(2), NO_LAYER),
            ]
        );
        assert_eq!(app.stack[1].hunks, [(3, 0)]);
        // The files list stays flat: the stack does the grouping.
        assert!(app.file_groups().is_none());

        app.update(Action::ToggleByLayer);
        assert_eq!(
            stack_shape(&app),
            [(0, None, "#1 core"), (1, None, "#2 both")]
        );
    }

    #[test]
    fn in_a_stack_keeps_the_cursor_on_its_file() {
        let mut app = layered_stack();
        app.update(Action::NextLayer(1));
        app.update(Action::Bottom);
        assert_eq!(app.page, 1);
        let row = app.current_row();
        assert_eq!(app.current_file(), Some(3));
        // On the same line, in the split layer's "ui" page.
        app.update(Action::ToggleByLayer);
        assert_eq!(app.current_row(), row);
        assert_eq!(app.page, 1);
        app.update(Action::ToggleByLayer);
        assert_eq!(app.current_row(), row);
        assert_eq!(app.page, 1);
    }

    #[test]
    fn in_a_stack_goes_back_to_the_stack_from_the_files() {
        let mut app = layered_stack();
        app.update(Action::ShowView(View::Files));
        app.update(Action::ToggleByLayer);
        assert_eq!(app.view, View::Stack);
        assert!(app.by_layer);
        assert_eq!(app.stack.len(), 4);
    }

    #[test]
    fn in_a_stack_survives_a_reload() {
        let mut app = layered_stack();
        app.update(Action::ToggleByLayer);
        app.reload_diff(crate::diff::Diff::sectioned(vec![(
            "#1 both".into(),
            String::new(),
            vec![file("src/ui/b.rs", &[1]), file("src/core/a.rs", &[1])],
        )]));
        assert_eq!(
            stack_shape(&app),
            [(0, Some(0), "ui"), (0, Some(1), "core")]
        );
    }
}
