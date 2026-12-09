//! Path globs for the architecture config: `*` matches within a folder,
//! `**` across folders, `?` one character. Paths are relative to the
//! repository, with `/` between folders.

/// Whether `path` matches `glob`.
pub fn matches(glob: &str, path: &str) -> bool {
    let glob: Vec<&str> = glob.trim_start_matches("./").split('/').collect();
    let path: Vec<&str> = path.split('/').collect();
    segments(&glob, &path)
}

fn segments(glob: &[&str], path: &[&str]) -> bool {
    match glob.split_first() {
        None => path.is_empty(),
        Some((&"**", rest)) => (0..=path.len()).any(|skip| segments(rest, &path[skip..])),
        Some((first, rest)) => match path.split_first() {
            Some((name, path_rest)) => {
                segment(first.as_bytes(), name.as_bytes()) && segments(rest, path_rest)
            }
            None => false,
        },
    }
}

/// One folder or file name against one part of the glob.
fn segment(glob: &[u8], name: &[u8]) -> bool {
    match glob.split_first() {
        None => name.is_empty(),
        Some((b'*', rest)) => (0..=name.len()).any(|skip| segment(rest, &name[skip..])),
        Some((b'?', rest)) => !name.is_empty() && segment(rest, &name[1..]),
        Some((c, rest)) => name.first() == Some(c) && segment(rest, &name[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn stars_stay_in_a_folder_and_double_stars_cross_them() {
        assert!(matches("src/*.rs", "src/main.rs"));
        assert!(!matches("src/*.rs", "src/app/mod.rs"));
        assert!(matches("src/**", "src/app/mod.rs"));
        assert!(matches("src/**/*.rs", "src/main.rs"));
        assert!(matches("src/**/*.rs", "src/app/deep/x.rs"));
        assert!(matches("**/obj/**", "server/src/A/obj/x.fs"));
        assert!(!matches("**/obj/**", "server/src/A/object.fs"));
        assert!(matches(
            "server/src/Knitit.Services*/**",
            "server/src/Knitit.Services.Schema/Schema.fs"
        ));
        assert!(matches("./a/?.fs", "a/b.fs"));
        assert!(!matches("a/b", "a/b/c"));
    }
}
