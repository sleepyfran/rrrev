//! Where things go in the bands diagram: one band per layer, top to bottom
//! in the config's order, each module a box. Only the selected module's
//! edges are drawn, through the channels between rows of boxes and, for
//! layers further away, a lane down the right side.

use std::collections::{BTreeSet, HashMap};

use super::{Arch, EdgeStatus};

/// Rows a box takes: its borders, its name and its status.
pub const BOX_HEIGHT: u16 = 4;
/// The most function rows a box in the bands gets; past it, the last row
/// says how many more there are.
pub const MAX_FUNCTION_ROWS: usize = 6;
/// Rows between two rows of boxes: one per kind of edge.
const CHANNEL: u16 = 2;
/// Columns kept free on the right for the lanes.
const LANES: u16 = 3;
const GAP: u16 = 2;
const MIN_BOX: u16 = 14;
const MAX_BOX: u16 = 30;
/// How wide boxes may grow to fit their functions.
const MAX_BOX_WITH_FUNCTIONS: u16 = 44;

/// The rows `module`'s functions take in its box, when they're shown.
pub fn function_rows(arch: &Arch, module: usize) -> u16 {
    arch.functions
        .get(module)
        .map_or(0, |f| f.len().min(MAX_FUNCTION_ROWS) as u16)
}

/// Which modules the diagram shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    /// What the review changes, and what those use or are used by.
    #[default]
    Neighbours,
    /// Only what the review changes.
    Changed,
    /// Every module.
    All,
}

impl Filter {
    pub fn next(self) -> Filter {
        match self {
            Filter::Neighbours => Filter::Changed,
            Filter::Changed => Filter::All,
            Filter::All => Filter::Neighbours,
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            Filter::Neighbours => "changed modules and their neighbours",
            Filter::Changed => "changed modules only",
            Filter::All => "every module",
        }
    }
}

/// The modules `filter` shows.
pub fn visible(arch: &Arch, filter: Filter) -> BTreeSet<usize> {
    let touched = (0..arch.modules.len())
        .filter(|&m| arch.modules[m].status.is_touched() || arch.has_news(m));
    match filter {
        Filter::All => (0..arch.modules.len()).collect(),
        Filter::Changed => touched.collect(),
        Filter::Neighbours => {
            let mut shown = BTreeSet::new();
            for m in touched {
                shown.insert(m);
                shown.extend(arch.uses_of(m).map(|(n, _)| n));
                shown.extend(arch.users_of(m).map(|(n, _)| n));
            }
            shown
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub module: usize,
    pub x: u16,
    pub y: u16,
    pub tier: usize,
    /// Its rows, borders included: taller with functions in it.
    pub height: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tier {
    pub layer: usize,
    /// The row of the boxes' top borders.
    pub y: u16,
    /// Into `Bands::boxes`, left to right.
    pub boxes: Vec<usize>,
    /// The first of the channel's rows below it.
    pub channel: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Band {
    pub layer: usize,
    /// The row of its heading.
    pub y: u16,
    /// How many of its modules the filter leaves out.
    pub hidden: usize,
    pub shown: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bands {
    pub width: u16,
    pub height: u16,
    pub box_width: u16,
    pub bands: Vec<Band>,
    pub tiers: Vec<Tier>,
    pub boxes: Vec<Placed>,
}

impl Bands {
    /// Lays out the `shown` modules; with `functions`, each box lists the
    /// ones the review touches.
    pub fn new(arch: &Arch, shown: &BTreeSet<usize>, width: u16, functions: bool) -> Bands {
        let longest = shown
            .iter()
            .map(|&m| arch.modules[m].label.chars().count() as u16)
            .max()
            .unwrap_or(0);
        // Two for the mark before each signature.
        let longest_function = if functions {
            shown
                .iter()
                .flat_map(|&m| &arch.functions[m])
                .map(|f| f.signature.chars().count() as u16 + 2)
                .max()
                .unwrap_or(0)
        } else {
            0
        };
        let widest = if longest_function > 0 {
            MAX_BOX_WITH_FUNCTIONS
        } else {
            MAX_BOX
        };
        let room = width.saturating_sub(LANES + 2);
        let box_width = (longest.max(longest_function) + 4)
            .clamp(MIN_BOX, widest)
            .min(room.max(MIN_BOX));
        let per_row = ((room + GAP) / (box_width + GAP)).max(1) as usize;
        let mut bands = Vec::new();
        let mut tiers: Vec<Tier> = Vec::new();
        let mut boxes = Vec::new();
        let mut y = 0;
        for layer in 0..arch.layers.len() {
            let all: Vec<usize> = (0..arch.modules.len())
                .filter(|&m| arch.modules[m].layer == layer)
                .collect();
            let mut members: Vec<usize> =
                all.iter().copied().filter(|m| shown.contains(m)).collect();
            members.sort_by(|&a, &b| arch.modules[a].label.cmp(&arch.modules[b].label));
            bands.push(Band {
                layer,
                y,
                hidden: all.len() - members.len(),
                shown: members.len(),
            });
            y += 1;
            if members.is_empty() {
                y += 1;
                continue;
            }
            for row in members.chunks(per_row) {
                let used = row.len() as u16 * (box_width + GAP) - GAP;
                let left = 1 + room.saturating_sub(used) / 2;
                let tier = tiers.len();
                let mut ids = Vec::new();
                let mut tallest = BOX_HEIGHT;
                for (i, &module) in row.iter().enumerate() {
                    let height = BOX_HEIGHT
                        + if functions {
                            function_rows(arch, module)
                        } else {
                            0
                        };
                    tallest = tallest.max(height);
                    ids.push(boxes.len());
                    boxes.push(Placed {
                        module,
                        x: left + i as u16 * (box_width + GAP),
                        y,
                        tier,
                        height,
                    });
                }
                tiers.push(Tier {
                    layer,
                    y,
                    boxes: ids,
                    channel: y + tallest,
                });
                y += tallest + CHANNEL;
            }
        }
        Bands {
            width,
            height: y,
            box_width,
            bands,
            tiers,
            boxes,
        }
    }

    /// The box showing `module`, if it's shown.
    pub fn find(&self, module: usize) -> Option<usize> {
        self.boxes.iter().position(|b| b.module == module)
    }

    fn center(&self, b: usize) -> u16 {
        self.boxes[b].x + self.box_width / 2
    }

    /// The box next to `from` in a direction: along its row for `dx`, the
    /// nearest one in the row above or below for `dy`.
    pub fn step(&self, from: usize, dx: i32, dy: i32) -> usize {
        let placed = &self.boxes[from];
        let tier = &self.tiers[placed.tier];
        if dx != 0 {
            let at = tier.boxes.iter().position(|&b| b == from).unwrap_or(0) as i32;
            let to = (at + dx).clamp(0, tier.boxes.len() as i32 - 1);
            return tier.boxes[to as usize];
        }
        let target = placed.tier as i32 + dy;
        if target < 0 || target >= self.tiers.len() as i32 {
            return from;
        }
        let x = self.center(from) as i32;
        *self.tiers[target as usize]
            .boxes
            .iter()
            .min_by_key(|&&b| (self.center(b) as i32 - x).abs())
            .unwrap_or(&from)
    }
}

/// How a stretch of line is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tone {
    /// What the selected module uses.
    Uses,
    /// What uses the selected module.
    UsedBy,
}

pub const UP: u8 = 1;
pub const DOWN: u8 = 2;
pub const LEFT: u8 = 4;
pub const RIGHT: u8 = 8;

/// The selected module's edges, drawn: line cells by position, and the
/// marks where they meet boxes.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Routes {
    pub lines: HashMap<(u16, u16), (u8, Tone)>,
    /// On box borders: an arrowhead where an edge goes into a box, a joint
    /// where it leaves one, with how it's drawn.
    pub marks: HashMap<(u16, u16), (char, Mark)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Joint(Tone),
    Arrow(Tone, EdgeStatus, bool),
}

/// The character for a cell whose line goes in the `bits` directions.
pub fn line_char(bits: u8) -> char {
    match bits {
        b if b == UP | DOWN => '│',
        b if b == LEFT | RIGHT => '─',
        b if b == DOWN | RIGHT => '┌',
        b if b == DOWN | LEFT => '┐',
        b if b == UP | RIGHT => '└',
        b if b == UP | LEFT => '┘',
        b if b == UP | DOWN | RIGHT => '├',
        b if b == UP | DOWN | LEFT => '┤',
        b if b == LEFT | RIGHT | DOWN => '┬',
        b if b == LEFT | RIGHT | UP => '┴',
        b if b == UP | DOWN | LEFT | RIGHT => '┼',
        UP | DOWN => '│',
        LEFT | RIGHT => '─',
        _ => '·',
    }
}

impl Routes {
    fn line(&mut self, from: (u16, u16), to: (u16, u16), tone: Tone) {
        let (x0, y0) = from;
        let (x1, y1) = to;
        if (x0, y0) == (x1, y1) {
            return;
        }
        let mut set = |x: u16, y: u16, bits: u8| {
            let cell = self.lines.entry((x, y)).or_insert((0, tone));
            cell.0 |= bits;
            cell.1 = tone;
        };
        if y0 == y1 {
            let (a, b) = (x0.min(x1), x0.max(x1));
            for x in a..=b {
                let mut bits = 0;
                if x > a {
                    bits |= LEFT;
                }
                if x < b {
                    bits |= RIGHT;
                }
                set(x, y0, bits);
            }
        } else {
            let (a, b) = (y0.min(y1), y0.max(y1));
            for y in a..=b {
                let mut bits = 0;
                if y > a {
                    bits |= UP;
                }
                if y < b {
                    bits |= DOWN;
                }
                set(x0, y, bits);
            }
        }
    }

    pub fn path(&mut self, points: &[(u16, u16)], tone: Tone) {
        for pair in points.windows(2) {
            self.line(pair[0], pair[1], tone);
        }
    }

    /// The selected box's edges, to and from every box shown.
    pub fn new(arch: &Arch, bands: &Bands, selected: usize) -> Routes {
        let mut routes = Routes::default();
        let Some(&Placed { module, .. }) = bands.boxes.get(selected) else {
            return routes;
        };
        let lanes = (bands.width.saturating_sub(2), bands.width.saturating_sub(1));
        let uses: Vec<_> = arch
            .uses_of(module)
            .map(|(n, e)| (n, e.status, e.allowed, Tone::Uses))
            .collect();
        let users: Vec<_> = arch
            .users_of(module)
            .map(|(n, e)| (n, e.status, e.allowed, Tone::UsedBy))
            .collect();
        for (other, status, allowed, tone) in uses.into_iter().chain(users) {
            let Some(target) = bands.find(other) else {
                continue;
            };
            if target == selected {
                continue;
            }
            let (lane, row, nudge) = match tone {
                Tone::Uses => (lanes.0, 0, 0),
                Tone::UsedBy => (lanes.1, 1, 2),
            };
            routes.route(
                bands, selected, target, lane, row, nudge, tone, status, allowed,
            );
        }
        routes
    }

    #[allow(clippy::too_many_arguments)]
    fn route(
        &mut self,
        bands: &Bands,
        selected: usize,
        other: usize,
        lane: u16,
        row: u16,
        nudge: u16,
        tone: Tone,
        status: EdgeStatus,
        allowed: bool,
    ) {
        let me = &bands.boxes[selected];
        let them = &bands.boxes[other];
        let (s, t) = (me.tier, them.tier);
        // Both kinds of edge leave a box at different columns, so they
        // stay apart where they meet it.
        let xs = bands.center(selected) - 1 + nudge;
        let xt = bands.center(other) - 1 + nudge;
        let top = |b: &Placed| b.y;
        let bottom = |b: &Placed| b.y + b.height - 1;
        let channel = |tier: usize| bands.tiers[tier].channel + row;
        let (my_port, their_port, points) = if t == s || t == s + 1 {
            let c = channel(s);
            let theirs = if t == s { bottom(them) } else { top(them) };
            ((xs, bottom(me)), (xt, theirs), vec![(xs, c), (xt, c)])
        } else if t + 1 == s {
            let c = channel(t);
            ((xs, top(me)), (xt, bottom(them)), vec![(xs, c), (xt, c)])
        } else if t > s {
            let (c1, c2) = (channel(s), channel(t - 1));
            (
                (xs, bottom(me)),
                (xt, top(them)),
                vec![(xs, c1), (lane, c1), (lane, c2), (xt, c2)],
            )
        } else {
            let (c1, c2) = (channel(s - 1), channel(t));
            (
                (xs, top(me)),
                (xt, bottom(them)),
                vec![(xs, c1), (lane, c1), (lane, c2), (xt, c2)],
            )
        };
        // The line runs from just off one border to just off the other.
        let off = |port: (u16, u16), toward: u16| {
            if toward > port.1 {
                (port.0, port.1 + 1)
            } else {
                (port.0, port.1 - 1)
            }
        };
        let mut full = vec![off(my_port, points[0].1)];
        full.extend(points.iter().copied());
        full.push(off(their_port, points[points.len() - 1].1));
        self.path(&full, tone);
        // The two ends: where the line enters the box an edge points at.
        let (from_port, into_port, into_row) = match tone {
            Tone::Uses => (my_port, their_port, points[points.len() - 1].1),
            Tone::UsedBy => (their_port, my_port, points[0].1),
        };
        let from_row = if tone == Tone::Uses {
            points[0].1
        } else {
            points[points.len() - 1].1
        };
        let joint = if from_row > from_port.1 { '┬' } else { '┴' };
        self.marks
            .entry(from_port)
            .or_insert((joint, Mark::Joint(tone)));
        let arrow = if into_row < into_port.1 { '▼' } else { '▲' };
        self.marks
            .insert(into_port, (arrow, Mark::Arrow(tone, status, allowed)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arch::{Config, Snapshot};
    use std::collections::BTreeMap;

    fn arch() -> Arch {
        let config = Config::parse(
            "[[layer]]\nname='Top'\nposition=1\npaths=['a/**']\n[[layer]]\nname='Middle'\nposition=2\npaths=['b/**']\n[[layer]]\nname='Bottom'\nposition=3\npaths=['c/**']\n",
        )
        .unwrap();
        let files = |extra: &str| {
            let files: BTreeMap<String, String> = [
                ("a/top.py", format!("import b.mid\nimport c.low\n{extra}")),
                ("b/__init__.py", String::new()),
                ("b/mid.py", "import c.low\n".to_string()),
                ("c/__init__.py", String::new()),
                ("c/low.py", String::new()),
                ("c/other.py", String::new()),
            ]
            .into_iter()
            .map(|(p, t)| (p.to_string(), t))
            .collect();
            Snapshot {
                all: files.keys().cloned().collect(),
                files,
            }
        };
        Arch::compare(&config, &files(""), &files("x = 1\n"), &BTreeMap::new())
    }

    #[test]
    fn bands_follow_the_layers_and_hide_what_the_filter_leaves_out() {
        let arch = arch();
        let shown = visible(&arch, Filter::Neighbours);
        let bands = Bands::new(&arch, &shown, 80, false);
        let labels: Vec<&str> = bands
            .boxes
            .iter()
            .map(|b| arch.modules[b.module].label.as_str())
            .collect();
        // `top` changed; `mid` and `low` are its neighbours; `other` isn't.
        assert_eq!(labels, ["top", "mid", "low"]);
        assert_eq!(
            bands.bands.iter().map(|b| b.hidden).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert_eq!(bands.tiers.len(), 3);
        assert!(bands.tiers[0].y < bands.tiers[1].y && bands.tiers[1].y < bands.tiers[2].y);
    }

    #[test]
    fn steps_between_boxes() {
        let arch = arch();
        let bands = Bands::new(&arch, &visible(&arch, Filter::All), 80, false);
        let top = bands.find(0).unwrap();
        let down = bands.step(top, 0, 1);
        assert_eq!(bands.boxes[down].tier, 1);
        assert_eq!(bands.step(top, 0, -1), top);
        assert_eq!(bands.boxes[bands.step(down, 0, 1)].tier, 2);
        let first = bands.tiers[2].boxes[0];
        let last = *bands.tiers[2].boxes.last().unwrap();
        assert_eq!(bands.step(first, 1, 0), bands.tiers[2].boxes[1]);
        assert_eq!(bands.step(last, 1, 0), last);
        assert_eq!(bands.step(first, -1, 0), first);
    }

    #[test]
    fn routes_the_selected_modules_edges() {
        let arch = arch();
        let bands = Bands::new(&arch, &visible(&arch, Filter::All), 80, false);
        let top = bands.find(0).unwrap();
        let routes = Routes::new(&arch, &bands, top);
        // Two uses: an arrow into `mid` from above and one into `low`, two
        // layers down, through the lane.
        let arrows: Vec<_> = routes.marks.values().filter(|(c, _)| *c == '▼').collect();
        assert_eq!(arrows.len(), 2);
        let lane = bands.width - 2;
        assert!(routes.lines.keys().any(|&(x, _)| x == lane));
        // The joint where they leave `top`.
        assert!(routes.marks.values().any(|(c, _)| *c == '┬'));
    }
}
