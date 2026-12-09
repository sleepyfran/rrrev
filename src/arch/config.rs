//! `.rrrev/arch.toml`: the project's layers, which files belong to each, the
//! order they're drawn in and, optionally, which layers each may use. A
//! project with several apps (a backend and a frontend) can have a view of
//! layers for each, `[[view]]` tables with `[[view.layer]]`s of their own.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use super::glob;

/// Where the config lives, relative to the repository's root.
pub const PATH: &str = ".rrrev/arch.toml";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Sorted by position: the first is drawn at the top.
    pub layers: Vec<Layer>,
    /// Files left out of the graph, even when a layer's paths match them.
    pub exclude: Vec<String>,
    /// Import prefixes and the folder each stands for, like `@/` for
    /// `client/src/`, for JavaScript and TypeScript.
    pub aliases: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    pub name: String,
    /// Where it's drawn: 1 at the top, then down.
    pub position: i64,
    pub paths: Vec<String>,
    /// The layers it may use, if the config says; using another one is a
    /// violation. Its own modules are always fine.
    pub may_use: Option<Vec<String>>,
    pub description: Option<String>,
    /// Where it's written in the file: a file goes to the first layer, in
    /// this order, whose paths match it.
    pub order: usize,
}

/// Every view the config has: one per app, or a single one, in the order
/// they're written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub views: Vec<View>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    /// Empty for a config with its layers at the top, and no views.
    pub name: String,
    pub config: Config,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    aliases: BTreeMap<String, String>,
    #[serde(default, rename = "layer")]
    layers: Vec<RawLayer>,
    #[serde(default, rename = "view")]
    views: Vec<RawView>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawView {
    name: String,
    /// Left out of this view, on top of what the whole config leaves out.
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default, rename = "layer")]
    layers: Vec<RawLayer>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLayer {
    name: String,
    position: i64,
    paths: Vec<String>,
    may_use: Option<Vec<String>>,
    description: Option<String>,
}

impl Project {
    /// The config in `workdir`, or `None` when the project has none.
    pub fn load(workdir: &Path) -> Result<Option<Project>> {
        let path = workdir.join(PATH);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("cannot read {PATH}")),
        };
        Project::parse(&text)
            .map(Some)
            .with_context(|| format!("in {PATH}"))
    }

    pub fn parse(text: &str) -> Result<Project> {
        let raw: Raw = toml::from_str(text)?;
        match (raw.layers.is_empty(), raw.views.is_empty()) {
            (true, true) => bail!(
                "no layers: add a [[layer]] with a name, a position and its paths, or a [[view]] per app with [[view.layer]]s"
            ),
            (false, false) => bail!(
                "layers both at the top and in views: put every [[layer]] in a [[view]] as a [[view.layer]]"
            ),
            (false, true) => Ok(Project {
                views: vec![View {
                    name: String::new(),
                    config: Config::new(raw.layers, raw.exclude, raw.aliases)?,
                }],
            }),
            (true, false) => {
                let mut views: Vec<View> = Vec::new();
                for view in raw.views {
                    if view.name.trim().is_empty() {
                        bail!("a view has no name");
                    }
                    if views.iter().any(|v| v.name == view.name) {
                        bail!("two views are called `{}`", view.name);
                    }
                    if view.layers.is_empty() {
                        bail!("view `{}` has no [[view.layer]]s", view.name);
                    }
                    let exclude = raw.exclude.iter().cloned().chain(view.exclude).collect();
                    let config = Config::new(view.layers, exclude, raw.aliases.clone())
                        .with_context(|| format!("in view `{}`", view.name))?;
                    views.push(View {
                        name: view.name,
                        config,
                    });
                }
                Ok(Project { views })
            }
        }
    }

    /// Whether every view leaves `path` out on purpose, through `exclude`.
    pub fn excludes(&self, path: &str) -> bool {
        self.views
            .iter()
            .all(|v| v.config.exclude.iter().any(|g| glob::matches(g, path)))
    }

    /// Whether any view has `path` in a layer.
    pub fn covers(&self, path: &str) -> bool {
        self.views.iter().any(|v| v.config.layer_of(path).is_some())
    }

    /// The view called `name`.
    #[cfg(test)]
    pub fn view(&self, name: &str) -> Option<&View> {
        self.views.iter().find(|v| v.name == name)
    }
}

impl Config {
    /// A config of one view, for tests.
    #[cfg(test)]
    pub fn parse(text: &str) -> Result<Config> {
        Ok(Project::parse(text)?.views.remove(0).config)
    }

    fn new(
        raw_layers: Vec<RawLayer>,
        exclude: Vec<String>,
        aliases: BTreeMap<String, String>,
    ) -> Result<Config> {
        let mut layers: Vec<Layer> = raw_layers
            .into_iter()
            .enumerate()
            .map(|(order, l)| Layer {
                name: l.name,
                position: l.position,
                paths: l.paths,
                may_use: l.may_use,
                description: l.description,
                order,
            })
            .collect();
        for (i, layer) in layers.iter().enumerate() {
            if layer.paths.is_empty() {
                bail!("layer `{}` has no paths", layer.name);
            }
            for other in &layers[..i] {
                if other.name == layer.name {
                    bail!("two layers are called `{}`", layer.name);
                }
                if other.position == layer.position {
                    bail!(
                        "layers `{}` and `{}` are both at position {}",
                        other.name,
                        layer.name,
                        layer.position
                    );
                }
            }
        }
        for layer in &layers {
            for name in layer.may_use.iter().flatten() {
                if !layers.iter().any(|l| &l.name == name) {
                    bail!(
                        "layer `{}` may use `{name}`, which isn't a layer",
                        layer.name
                    );
                }
            }
        }
        layers.sort_by_key(|l| l.position);
        Ok(Config {
            layers,
            exclude,
            aliases,
        })
    }

    /// The layer `path` is in, by index into `layers`: the first one, as
    /// written in the file, whose paths match it. `None` for files outside
    /// every layer or excluded.
    pub fn layer_of(&self, path: &str) -> Option<usize> {
        if self.exclude.iter().any(|g| glob::matches(g, path)) {
            return None;
        }
        (0..self.layers.len())
            .filter(|&i| self.layers[i].paths.iter().any(|g| glob::matches(g, path)))
            .min_by_key(|&i| self.layers[i].order)
    }

    /// The folder `path` sits under in `layer`: the fixed start of the
    /// deepest of the layer's globs that matches it, like
    /// `server/src/Knitit.Api` for `server/src/Knitit.Api/**`. Empty when the
    /// glob starts with a wildcard.
    pub fn root_in(&self, layer: usize, path: &str) -> String {
        self.layers[layer]
            .paths
            .iter()
            .filter(|g| glob::matches(g, path))
            .map(|g| {
                let parts: Vec<&str> = g.trim_start_matches("./").split('/').collect();
                let fixed = parts
                    .iter()
                    .take_while(|p| !p.contains(['*', '?']))
                    .count()
                    // A glob with no wildcard names a file: its folder.
                    .min(parts.len() - 1);
                parts[..fixed].join("/")
            })
            .max_by_key(String::len)
            .unwrap_or_default()
    }

    /// Whether a module in layer `from` may use one in layer `to`.
    pub fn allows(&self, from: usize, to: usize) -> bool {
        if from == to {
            return true;
        }
        match &self.layers[from].may_use {
            None => true,
            Some(allowed) => allowed.contains(&self.layers[to].name),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KNITIT: &str = r#"
exclude = ["**/obj/**"]

[[layer]]
name = "Domain"
position = 3
paths = ["server/src/Knitit.Domain/**"]
may_use = ["Types"]

[[layer]]
name = "Entry"
position = 1
paths = ["server/src/Knitit.Api/**"]

[[layer]]
name = "Types"
position = 4
paths = ["server/src/Knitit.Domain.Types/**"]
may_use = []
"#;

    #[test]
    fn layers_are_drawn_by_position() {
        let config = Config::parse(KNITIT).unwrap();
        let names: Vec<_> = config.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["Entry", "Domain", "Types"]);
        assert_eq!(config.layer_of("server/src/Knitit.Domain/Mail.fs"), Some(1));
        assert_eq!(
            config.layer_of("server/src/Knitit.Domain.Types/Mail.fs"),
            Some(2)
        );
        assert_eq!(config.layer_of("server/src/Knitit.Domain/obj/x.fs"), None);
        assert_eq!(config.layer_of("client/src/x.ts"), None);
    }

    #[test]
    fn the_first_layer_written_takes_a_file_both_match() {
        let config = Config::parse(
            "[[layer]]\nname='Core'\nposition=2\npaths=['src/core/**']\n[[layer]]\nname='App'\nposition=1\npaths=['src/**']\n",
        )
        .unwrap();
        assert_eq!(
            config.layers[config.layer_of("src/core/a.rs").unwrap()].name,
            "Core"
        );
        assert_eq!(
            config.layers[config.layer_of("src/main.rs").unwrap()].name,
            "App"
        );
    }

    #[test]
    fn may_use_lists_what_a_layer_may_depend_on() {
        let config = Config::parse(KNITIT).unwrap();
        // Entry says nothing, so anything goes.
        assert!(config.allows(0, 2));
        assert!(config.allows(1, 2));
        assert!(!config.allows(2, 1));
        assert!(config.allows(2, 2));
    }

    #[test]
    fn mistakes_are_named() {
        let error = |text: &str| format!("{:#}", Config::parse(text).unwrap_err());
        assert!(error("").contains("no layers"));
        assert!(error(
            "[[layer]]\nname='a'\nposition=1\npaths=['x']\n[[layer]]\nname='b'\nposition=1\npaths=['y']"
        )
        .contains("both at position 1"));
        assert!(error("[[layer]]\nname='a'\npaths=['x']").contains("position"));
        assert!(
            error("[[layer]]\nname='a'\nposition=1\npaths=['x']\nmay_use=['z']")
                .contains("isn't a layer")
        );
    }

    #[test]
    fn views_have_layers_of_their_own() {
        let project = Project::parse(
            r#"
exclude = ["**/generated/**"]

[[view]]
name = "server"

[[view.layer]]
name = "Api"
position = 1
paths = ["server/Api/**/*.fs"]

[[view.layer]]
name = "Domain"
position = 2
paths = ["server/Domain/**/*.fs"]
may_use = []

[[view]]
name = "client"
exclude = ["client/**/*.test.ts"]

[[view.layer]]
name = "Pages"
position = 1
paths = ["client/src/pages/**/*.tsx"]
"#,
        )
        .unwrap();
        let names: Vec<&str> = project.views.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["server", "client"]);
        assert_eq!(project.views[0].config.layers.len(), 2);
        let client = &project.view("client").unwrap().config;
        assert_eq!(client.exclude, ["**/generated/**", "client/**/*.test.ts"]);
        assert!(project.covers("server/Domain/Mail.fs"));
        assert!(project.covers("client/src/pages/Home.tsx"));
        assert!(!project.covers("server/Domain/generated/X.fs"));
        // The format without views is one view with no name.
        let single = Project::parse("[[layer]]\nname='a'\nposition=1\npaths=['x']").unwrap();
        assert_eq!(single.views.len(), 1);
        assert_eq!(single.views[0].name, "");
    }

    #[test]
    fn view_mistakes_are_named() {
        let error = |text: &str| format!("{:#}", Project::parse(text).unwrap_err());
        assert!(
            error("[[layer]]\nname='a'\nposition=1\npaths=['x']\n[[view]]\nname='v'\n[[view.layer]]\nname='a'\nposition=1\npaths=['x']")
                .contains("both at the top and in views")
        );
        assert!(error("[[view]]\nname='v'\n").contains("view `v` has no"));
        assert!(
            error("[[view]]\nname='v'\n[[view.layer]]\nname='a'\nposition=1\npaths=['x']\nmay_use=['z']")
                .contains("in view `v`")
        );
    }
}
