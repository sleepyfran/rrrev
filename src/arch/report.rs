//! `rrrev arch check`: what the config makes of the project, in plain text,
//! for whoever writes the config (usually an agent) to check it against.

use std::collections::BTreeMap;
use std::fmt::Write;

use super::{Arch, Config, EdgeStatus, Project, Snapshot, language};

/// How many modules of a layer to list by name.
const SAMPLE: usize = 8;

/// The whole config: each view, then the code no view takes.
pub fn check(project: &Project, snapshot: &Snapshot) -> String {
    let mut out = String::new();
    if project.views.len() > 1 {
        let names: Vec<&str> = project.views.iter().map(|v| v.name.as_str()).collect();
        let _ = writeln!(
            out,
            "{}: {} views, {}\n",
            super::config::PATH,
            names.len(),
            names.join(", ")
        );
    }
    for (i, view) in project.views.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out += &check_view(&view.name, &view.config, snapshot);
    }

    // Code no layer takes, by folder, for spotting a layer that's missing.
    let mut outside: BTreeMap<String, usize> = BTreeMap::new();
    for path in &snapshot.all {
        if language(path).is_some() && !project.covers(path) && !project.excludes(path) {
            let parts: Vec<&str> = path.split('/').collect();
            let folder = parts[..parts.len().saturating_sub(1).min(3)].join("/");
            *outside
                .entry(if folder.is_empty() {
                    ".".into()
                } else {
                    folder
                })
                .or_default() += 1;
        }
    }
    if !outside.is_empty() {
        let _ = writeln!(
            out,
            "\nCode in no layer{}, by folder (fine for tests, scripts and the like):",
            if project.views.len() > 1 {
                " of any view"
            } else {
                ""
            }
        );
        for (folder, n) in &outside {
            let _ = writeln!(out, "   {folder}/ {n} files");
        }
    }
    out
}

/// One view: its layers, the uses between them, violations and loners.
fn check_view(name: &str, config: &Config, snapshot: &Snapshot) -> String {
    let arch = Arch::compare(config, snapshot, snapshot, &BTreeMap::new());
    let mut out = String::new();
    let edges = arch
        .edges
        .iter()
        .filter(|e| e.status != EdgeStatus::Removed)
        .count();
    let _ = writeln!(
        out,
        "{}: {} layers, {} modules, {} uses between them\n",
        if name.is_empty() {
            super::config::PATH.to_string()
        } else {
            format!("View `{name}`")
        },
        arch.layers.len(),
        arch.modules.len(),
        edges
    );
    for (i, layer) in arch.layers.iter().enumerate() {
        let members: Vec<usize> = (0..arch.modules.len())
            .filter(|&m| arch.modules[m].layer == i)
            .collect();
        let _ = writeln!(
            out,
            "{}. {} (position {}): {} modules",
            i + 1,
            layer.name,
            config.layers[i].position,
            members.len()
        );
        if members.is_empty() {
            let _ = writeln!(
                out,
                "   nothing matches {}",
                config.layers[i].paths.join(", ")
            );
        }
        let mut labels: Vec<&str> = members
            .iter()
            .map(|&m| arch.modules[m].label.as_str())
            .collect();
        labels.sort();
        if !labels.is_empty() {
            let more = labels.len().saturating_sub(SAMPLE);
            let _ = write!(out, "   {}", labels[..labels.len().min(SAMPLE)].join(", "));
            if more > 0 {
                let _ = write!(out, " and {more} more");
            }
            out.push('\n');
        }
        let mut uses: BTreeMap<usize, usize> = BTreeMap::new();
        for e in &arch.edges {
            if arch.modules[e.from].layer == i && arch.modules[e.to].layer != i {
                *uses.entry(arch.modules[e.to].layer).or_default() += 1;
            }
        }
        if !uses.is_empty() {
            let list: Vec<String> = uses
                .iter()
                .map(|(l, n)| format!("{} ({n})", arch.layers[*l].name))
                .collect();
            let _ = writeln!(out, "   uses {}", list.join(", "));
        }
    }

    let violations: Vec<_> = arch.violations().collect();
    if !violations.is_empty() {
        let _ = writeln!(out, "\nAgainst may_use ({}):", violations.len());
        for e in &violations {
            let (from, to) = (&arch.modules[e.from], &arch.modules[e.to]);
            let _ = writeln!(
                out,
                "   {} ({}) uses {} ({})",
                from.path, arch.layers[from.layer].name, to.path, arch.layers[to.layer].name
            );
        }
    }

    let alone: Vec<&str> = (0..arch.modules.len())
        .filter(|&m| {
            arch.uses[m].is_empty()
                && arch.used_by[m].is_empty()
                && language(&arch.modules[m].path).is_some()
        })
        .map(|m| arch.modules[m].path.as_str())
        .collect();
    if !alone.is_empty() {
        let _ = writeln!(
            out,
            "\nModules with no uses either way ({}), worth a look if there are many: an\nentry point, dead code, or imports rrrev can't follow:",
            alone.len()
        );
        for path in alone.iter().take(SAMPLE * 2) {
            let _ = writeln!(out, "   {path}");
        }
        if alone.len() > SAMPLE * 2 {
            let _ = writeln!(out, "   and {} more", alone.len() - SAMPLE * 2);
        }
    }

    if !arch.unread.is_empty() {
        let list: Vec<String> = arch
            .unread
            .iter()
            .map(|(ext, n)| format!(".{ext} ({n})"))
            .collect();
        let _ = writeln!(
            out,
            "\nNo import scanner for {}: these modules show, but without edges.\nrrrev reads C, C++, C#, F#, Go, Java, JavaScript/TypeScript, Kotlin, Lua, Python, Ruby, Rust and Swift.",
            list.join(", ")
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_layers_uses_violations_and_leftovers() {
        let project = Project::parse(
            "[[layer]]\nname='Top'\nposition=1\npaths=['a/**']\n[[layer]]\nname='Bottom'\nposition=2\npaths=['b/**']\nmay_use=[]\n",
        )
        .unwrap();
        let files: BTreeMap<String, String> = [
            ("a/top.py", "import low\n"),
            ("b/low.py", "import top\n"),
            ("b/data.sql", ""),
            ("tests/test_top.py", ""),
        ]
        .iter()
        .map(|(p, t)| (p.to_string(), t.to_string()))
        .collect();
        let snapshot = Snapshot {
            all: files.keys().cloned().collect(),
            files,
        };
        let report = check(&project, &snapshot);
        assert!(report.contains("2 layers, 3 modules, 2 uses"), "{report}");
        assert!(
            report.contains("1. Top (position 1): 1 modules"),
            "{report}"
        );
        assert!(report.contains("uses Bottom (1)"), "{report}");
        assert!(
            report.contains("b/low.py (Bottom) uses a/top.py (Top)"),
            "{report}"
        );
        assert!(report.contains("tests/ 1 files"), "{report}");
        assert!(report.contains(".sql (1)"), "{report}");
    }

    #[test]
    fn reports_each_view_then_code_in_none() {
        let project = Project::parse(
            "[[view]]\nname='server'\n[[view.layer]]\nname='Core'\nposition=1\npaths=['server/**']\n[[view]]\nname='client'\n[[view.layer]]\nname='Pages'\nposition=1\npaths=['client/**']\n",
        )
        .unwrap();
        let files: BTreeMap<String, String> = [
            ("server/a.py", ""),
            ("client/b.ts", ""),
            ("scripts/c.py", ""),
        ]
        .iter()
        .map(|(p, t)| (p.to_string(), t.to_string()))
        .collect();
        let snapshot = Snapshot {
            all: files.keys().cloned().collect(),
            files,
        };
        let report = check(&project, &snapshot);
        assert!(report.contains("2 views, server, client"), "{report}");
        assert!(
            report.contains("View `server`: 1 layers, 1 modules"),
            "{report}"
        );
        assert!(
            report.contains("View `client`: 1 layers, 1 modules"),
            "{report}"
        );
        assert!(report.contains("Code in no layer of any view"), "{report}");
        assert!(report.contains("scripts/ 1 files"), "{report}");
        assert!(!report.contains("server/ 1 files"), "{report}");
    }
}
