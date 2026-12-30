//! Text layout helpers shared by the app and the UI.

/// Greedy word wrap to `width` columns; a word longer than a line is split.
pub fn wrap_words(text: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let mut word: Vec<char> = word.chars().collect();
        while !word.is_empty() {
            let used = current.chars().count();
            let gap = usize::from(used > 0);
            if used + gap + word.len() <= width {
                if gap == 1 {
                    current.push(' ');
                }
                current.extend(word.drain(..));
            } else if used > 0 {
                lines.push(std::mem::take(&mut current));
            } else {
                current.extend(word.drain(..width));
                lines.push(std::mem::take(&mut current));
            }
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

const UNITS: [(i64, &str, &str); 6] = [
    (365 * 24 * 3600, "year", "y"),
    (30 * 24 * 3600, "month", "mo"),
    (7 * 24 * 3600, "week", "w"),
    (24 * 3600, "day", "d"),
    (3600, "hour", "h"),
    (60, "minute", "m"),
];

/// The largest unit that fits in `seconds` at least once, and how many times.
fn in_units(seconds: i64) -> Option<(i64, &'static str, &'static str)> {
    UNITS
        .iter()
        .find(|(size, ..)| seconds >= *size)
        .map(|&(size, long, short)| (seconds / size, long, short))
}

/// How long ago something was, given in seconds: `3 days ago`.
pub fn ago(seconds: i64) -> String {
    match in_units(seconds) {
        Some((count, unit, _)) => {
            let s = if count == 1 { "" } else { "s" };
            format!("{count} {unit}{s} ago")
        }
        None => "just now".to_string(),
    }
}

/// `ago` for where there's little room: `3d`.
pub fn ago_short(seconds: i64) -> String {
    match in_units(seconds) {
        Some((count, _, unit)) => format!("{count}{unit}"),
        None => "now".to_string(),
    }
}

/// A message's paragraphs on a line each, for wrapping to any width: lines
/// broken by hand are joined, while list items, indented lines and trailers
/// like `Signed-off-by:` keep theirs.
pub fn unwrap_paragraphs(text: &str) -> Vec<String> {
    let own_line = |line: &str| {
        let first = line.split_whitespace().next().unwrap_or("");
        line.starts_with([' ', '\t'])
            || matches!(first, "-" | "*" | "+" | "•")
            || first.starts_with('#')
            || first.ends_with(':')
            || (first.ends_with(['.', ')']) && first.starts_with(|c: char| c.is_ascii_digit()))
    };
    let mut lines: Vec<String> = Vec::new();
    let mut joins = false;
    for line in text.lines() {
        if line.trim().is_empty() {
            lines.push(String::new());
            joins = false;
        } else if joins && !own_line(line) {
            let last = lines.last_mut().expect("joins a line before it");
            last.push(' ');
            last.push_str(line.trim());
        } else {
            lines.push(line.trim().to_string());
            joins = true;
        }
    }
    lines
}

/// Screen lines `len` columns of text take, hard-wrapped every `room`
/// columns; a `room` of 0 means no wrapping.
pub fn wrapped_height(len: usize, room: usize) -> usize {
    if room == 0 {
        1
    } else {
        len.div_ceil(room).max(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_how_long_ago() {
        assert_eq!(ago(-5), "just now");
        assert_eq!(ago(59), "just now");
        assert_eq!(ago(3600), "1 hour ago");
        assert_eq!(ago(3 * 24 * 3600), "3 days ago");
        assert_eq!(ago_short(59), "now");
        assert_eq!(ago_short(3 * 24 * 3600), "3d");
        assert_eq!(ago_short(60 * 24 * 3600), "2mo");
    }

    #[test]
    fn joins_lines_broken_by_hand() {
        assert_eq!(
            unwrap_paragraphs("One\ntwo.\n\n- a\n- b\nmore b\n\nSigned-off-by: X\nAcked-by: Y"),
            [
                "One two.",
                "",
                "- a",
                "- b more b",
                "",
                "Signed-off-by: X",
                "Acked-by: Y"
            ]
        );
        assert!(unwrap_paragraphs("").is_empty());
    }

    #[test]
    fn wraps_words_to_the_width() {
        assert_eq!(
            wrap_words("Adds the organizer module", 12),
            ["Adds the", "organizer", "module"]
        );
        assert_eq!(wrap_words("tiny", 80), ["tiny"]);
        assert_eq!(wrap_words("  ", 10), Vec::<String>::new());
        assert_eq!(wrap_words("abcdefghij xy", 4), ["abcd", "efgh", "ij", "xy"]);
    }
}
