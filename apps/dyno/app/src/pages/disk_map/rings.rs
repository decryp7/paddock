//! Where each part of the rings stands. The sizes are the agent's; this only turns them into angles, and says which part is at a point and
//! where the arrow keys lead.

use super::model::opens;
use super::words;
use dyno_core::disk::index::{Folded, NodeKind, RingNode};
use std::collections::HashSet;

/// Rings around the middle.
pub(super) const RINGS: u8 = 4;
/// A smaller share of the folder is not asked for.
pub(super) const MIN_SHARE: f64 = 0.005;
/// The most folders and files in one answer.
pub(super) const MOST: u32 = 1500;
/// A part below this share of the whole turn is drawn with the other small ones: 1.5 degrees.
const SMALLEST: f64 = 1.5 / 360.0;
/// So many branches have a colour of their own.
const COLORS: usize = 5;

/// Which part it is. It stays the same while the map grows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum What {
    /// A folder or file.
    Node(u32),
    /// What is too small to draw in this folder.
    Small(u32),
    /// The small files that lie directly in this folder.
    Loose(u32),
    /// Used space that the folders don't account for.
    Hidden,
    /// Used space that isn't counted yet.
    Pending,
}

/// One part of a ring.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Part {
    pub what: What,
    /// The part that it is inside of; `None` in the first ring.
    pub inside: Option<usize>,
    /// 1 is the ring around the middle.
    pub ring: u8,
    /// Where it begins and ends, in turns from the top, clockwise.
    pub from: f64,
    pub to: f64,
    /// The place of its branch among the largest; `None` is the neutral colour.
    pub branch: Option<usize>,
    /// Every second one beside another of its branch, so that they stay apart.
    pub second: bool,
    pub name: String,
    pub bytes: u64,
    /// Files and folders in it; `None` where nobody knows.
    pub items: Option<u64>,
    /// The bytes of what it is inside of.
    pub of: u64,
    /// It can be gone into.
    pub opens: bool,
    pub complete: bool,
}

/// What a volume uses and the folders don't show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Beside {
    pub hidden: u64,
    pub pending: u64,
}

/// The parts, each folder's together and in the order of their size.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Rings {
    pub parts: Vec<Part>,
    /// The bytes of a whole turn.
    pub whole: u64,
}

struct Piece<'a> {
    what: What,
    name: String,
    bytes: u64,
    items: Option<u64>,
    node: Option<&'a RingNode>,
}

fn add(a: Folded, bytes: u64, items: u64, count: u64) -> Folded {
    Folded {
        count: a.count.saturating_add(count),
        bytes: a.bytes.saturating_add(bytes),
        logical_bytes: 0,
        items: a.items.saturating_add(items),
    }
}

impl Rings {
    /// The rings around a folder. `beside` counts only at the top of a volume.
    pub fn new(centre: &RingNode, beside: Beside) -> Self {
        let whole = centre.node.bytes.saturating_add(beside.hidden).saturating_add(beside.pending);
        let mut rings = Self { parts: Vec::new(), whole };
        if whole > 0 {
            rings.place(centre, beside, None, 0.0);
        }
        rings
    }

    /// Places what is in `folder`, from the turn `from` on.
    fn place(&mut self, folder: &RingNode, beside: Beside, inside: Option<usize>, from: f64) {
        let ring = inside.map_or(1, |i| self.parts[i].ring + 1);
        if ring > RINGS {
            return;
        }
        let id = folder.node.id;
        let whole = self.whole as f64;
        let share = |bytes: u64| bytes as f64 / whole;
        let mut small = folder.other;
        let mut pieces = Vec::new();
        for child in folder.children.iter().filter(|c| c.node.bytes > 0) {
            if share(child.node.bytes) < SMALLEST {
                small = add(small, child.node.bytes, child.node.items, 1);
            } else {
                pieces.push(Piece {
                    what: What::Node(child.node.id),
                    name: child.node.name.clone(),
                    bytes: child.node.bytes,
                    items: Some(child.node.items),
                    node: Some(child),
                });
            }
        }
        let rest = |what, name: &str, bytes, items| Piece {
            what,
            name: name.to_owned(),
            bytes,
            items,
            node: None,
        };
        let loose = folder.loose;
        let mut last = Vec::new();
        if share(loose.bytes) >= SMALLEST {
            last.push(rest(What::Loose(id), words::LOOSE, loose.bytes, Some(loose.items)));
        } else {
            small = add(small, loose.bytes, loose.items, loose.items);
        }
        if small.bytes > 0 {
            last.insert(0, rest(What::Small(id), words::SMALLER, small.bytes, Some(small.items)));
        }
        last.push(rest(What::Hidden, words::HIDDEN, beside.hidden, None));
        last.push(rest(What::Pending, words::PENDING, beside.pending, None));
        pieces.extend(last.into_iter().filter(|p| p.bytes > 0));

        let of = folder.node.bytes.saturating_add(beside.hidden).saturating_add(beside.pending);
        // A folder that was read while it grew can hold more than it said.
        let sum: f64 = pieces.iter().map(|p| p.bytes as f64).sum();
        let turn = inside.map_or(1.0, |i| self.parts[i].to - self.parts[i].from) / sum.max(of as f64);
        let mut at = from;
        for (place, piece) in pieces.into_iter().enumerate() {
            let to = at + turn * piece.bytes as f64;
            let branch = match inside {
                _ if piece.node.is_none() => None,
                None => Some(place).filter(|p| *p < COLORS),
                Some(i) => self.parts[i].branch,
            };
            self.parts.push(Part {
                what: piece.what,
                inside,
                ring,
                from: at,
                to,
                branch,
                second: ring > 1 && place % 2 == 1,
                name: piece.name,
                bytes: piece.bytes,
                items: piece.items,
                of,
                opens: piece.node.is_some_and(|n| opens(&n.node)),
                complete: piece.node.is_none_or(|n| n.node.complete),
            });
            if let Some(node) = piece.node.filter(|n| n.node.kind == NodeKind::Folder) {
                self.place(node, Beside::default(), Some(self.parts.len() - 1), at);
            }
            at = to;
        }
    }

    pub fn find(&self, what: What) -> Option<usize> {
        self.parts.iter().position(|p| p.what == what)
    }

    /// The folders and files that are drawn directly in `inside`.
    pub fn drawn_in(&self, inside: Option<usize>) -> HashSet<u32> {
        let ids = self.parts.iter().filter(|p| p.inside == inside).filter_map(|p| match p.what {
            What::Node(id) => Some(id),
            _ => None,
        });
        ids.collect()
    }

    /// Whether the part is `outer` or what `outer` is inside of.
    pub fn holds(&self, part: usize, outer: usize) -> bool {
        std::iter::successors(Some(outer), |i| self.parts[*i].inside).any(|i| i == part)
    }

    /// The part to go to from `now` with this key; `None` when there is nowhere to go. Without a part it begins at the first.
    /// Up and down stay in the folder, right goes into it and left out of it. A letter goes to the next name that begins with it.
    pub fn next(&self, now: Option<usize>, key: &str) -> Option<usize> {
        let Some(now) = now else {
            let begins = matches!(key, "up" | "down" | "left" | "right" | "home" | "end");
            return (begins && !self.parts.is_empty()).then_some(0);
        };
        let inside = self.parts.get(now)?.inside;
        let beside: Vec<usize> = (0..self.parts.len()).filter(|i| self.parts[*i].inside == inside).collect();
        let at = beside.iter().position(|i| *i == now)?;
        let to = match key {
            "up" => beside.get(at.checked_sub(1)?).copied(),
            "down" => beside.get(at + 1).copied(),
            "home" => beside.first().copied(),
            "end" => beside.last().copied(),
            "right" => (0..self.parts.len()).find(|i| self.parts[*i].inside == Some(now)),
            "left" => inside,
            letter if letter.chars().count() == 1 => {
                let begins = |i: &&usize| self.parts[**i].name.to_lowercase().starts_with(&letter.to_lowercase());
                beside[at + 1..].iter().chain(&beside[..at]).find(begins).copied()
            }
            _ => None,
        };
        to.filter(|to| *to != now)
    }

    /// What stands at this place, counted from the middle, to the right and down.
    pub fn at(&self, radii: &Radii, x: f32, y: f32) -> Spot {
        let far = x.hypot(y);
        if far < radii.0[0] {
            return Spot::Middle;
        }
        let Some(ring) = radii.0.windows(2).position(|r| (r[0]..r[1]).contains(&far)) else {
            return Spot::Nothing;
        };
        let turn = f64::from(x.atan2(-y) / std::f32::consts::TAU).rem_euclid(1.0);
        let here = |p: &Part| usize::from(p.ring) == ring + 1 && (p.from..p.to).contains(&turn);
        self.parts.iter().position(here).map_or(Spot::Nothing, Spot::Part)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Spot {
    Middle,
    Part(usize),
    Nothing,
}

/// How far from the middle each ring begins, and where the last one ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Radii([f32; RINGS as usize + 1]);

impl Radii {
    /// For a circle that goes out to `outer`. The rings get thinner towards the edge.
    pub fn new(outer: f32) -> Self {
        let widths: [f32; RINGS as usize] = std::array::from_fn(|i| 1.0 - 0.14 * i as f32);
        let (inner, sum) = (outer * 0.33, widths.iter().sum::<f32>());
        let mut radii = [inner; RINGS as usize + 1];
        for (i, width) in widths.iter().enumerate() {
            radii[i + 1] = radii[i] + (outer - inner) * width / sum;
        }
        Self(radii)
    }

    pub fn middle(&self) -> f32 {
        self.0[0]
    }

    /// Where a ring begins and ends.
    pub fn ring(&self, ring: u8) -> (f32, f32) {
        let i = usize::from(ring.clamp(1, RINGS));
        (self.0[i - 1], self.0[i])
    }
}

/// The room for a level word in the middle of a part: where its centre is, and how wide it may be at this height.
pub(super) fn room(part: &Part, radii: &Radii, height: f32) -> (f32, f32, f32) {
    let (near, far) = radii.ring(part.ring);
    let turn = (part.from + part.to) / 2.0;
    let angle = (turn * std::f64::consts::TAU) as f32;
    let middle = (near + far) / 2.0;
    let (x, y) = (middle * angle.sin(), -middle * angle.cos());
    let inside = |half: f32| {
        // Along the edges too: a flat word can touch the inner circle between its corners.
        let across = [-1.0, -0.5, 0.0, 0.5, 1.0_f32];
        let points = across
            .iter()
            .flat_map(|a| [-1.0, 1.0_f32].map(|b| (x + a * half, y + b * height / 2.0)));
        points.into_iter().all(|(px, py)| {
            let r = px.hypot(py);
            let at = f64::from(px.atan2(-py) / std::f32::consts::TAU).rem_euclid(1.0);
            let whole = part.to - part.from > 0.999;
            (near + 3.0..far - 3.0).contains(&r) && (whole || (part.from..part.to).contains(&at))
        })
    };
    let most = (1..=200).map(|half| half as f32).take_while(|half| inside(*half)).last();
    (x, y, most.unwrap_or(0.0) * 2.0)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{file, folder, index};
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    /// The rings of a small made-up disk.
    fn rings(beside: Beside) -> Rings {
        let index = index();
        Rings::new(&index.rings(index.root(), RINGS, MIN_SHARE, MOST).unwrap().root, beside)
    }

    fn part<'a>(rings: &'a Rings, name: &str) -> &'a Part {
        let mut found = rings.parts.iter().filter(|p| p.name == name);
        found.next().unwrap_or_else(|| panic!("{name} is drawn"))
    }

    #[test]
    fn each_folder_takes_the_share_of_its_bytes() {
        let rings = rings(Beside::default());
        let first: Vec<_> = rings.parts.iter().filter(|p| p.ring == 1).collect();
        assert!(close(first[0].from, 0.0) && close(first.last().unwrap().to, 1.0));
        assert!(first.windows(2).all(|w| close(w[0].to, w[1].from) && w[0].bytes >= w[1].bytes));
        for (i, p) in rings.parts.iter().enumerate() {
            assert!(close(p.to - p.from, p.bytes as f64 / rings.whole as f64), "{}", p.name);
            if let Some(outer) = p.inside.map(|o| &rings.parts[o]) {
                assert!(outer.from <= p.from && p.to <= outer.to + 1e-9 && p.of == outer.bytes, "{}", p.name);
                assert!(rings.holds(p.inside.unwrap(), i));
            }
        }
    }

    /// Nothing is left out without a word: what is in a folder adds up to the folder.
    #[test]
    fn a_folder_too_small_to_draw_is_counted_in_other() {
        let rings = rings(Beside::default());
        let of = |inside| rings.parts.iter().filter(move |p| p.inside == inside).map(|p| p.bytes).sum::<u64>();
        assert_eq!(of(None), rings.whole);
        let work = rings.find(part(&rings, "Work").what);
        assert_eq!(of(work), part(&rings, "Work").bytes);
        assert!(rings.parts.iter().all(|p| p.name != "tiny"));
        let small = rings
            .parts
            .iter()
            .find(|p| p.ring == 1 && matches!(p.what, What::Small(_)))
            .unwrap();
        assert_eq!((small.bytes, small.items, small.branch), (3, Some(1), None));
    }

    /// The agent picks what is large enough by the folder alone; beside much hidden space it can still be too small.
    #[test]
    fn beside_much_hidden_space_a_small_folder_is_counted_in_other() {
        let disk = folder(
            0,
            "top",
            vec![file(1, "a", 9000), folder(2, "b", vec![file(3, "c", 60), file(4, "d", 40)])],
        );
        let rings = Rings::new(
            &disk,
            Beside {
                hidden: 90_000,
                pending: 0,
            },
        );
        let names: Vec<_> = rings.parts.iter().map(|p| (p.name.as_str(), p.bytes)).collect();
        assert_eq!(names, [("a", 9000), (words::SMALLER, 100), ("Hidden space", 90_000)]);
    }

    #[test]
    fn hidden_space_and_what_is_not_counted_stand_beside_the_folders() {
        let rings = rings(Beside { hidden: 500, pending: 250 });
        assert_eq!(rings.whole, index().totals().0 + 750);
        let names: Vec<_> = rings.parts.iter().filter(|p| p.ring == 1).map(|p| p.what).collect();
        assert_eq!(names[names.len() - 2..], [What::Hidden, What::Pending]);
        let (hidden, pending) = (part(&rings, "Hidden space"), part(&rings, "Not counted yet"));
        assert!(close(hidden.to - hidden.from, 2.0 * (pending.to - pending.from)) && close(pending.to, 1.0));
        assert!(!hidden.opens && hidden.items.is_none());
    }

    #[test]
    fn a_branch_keeps_its_colour_outwards_and_the_sixth_has_none() {
        let mut many: Vec<_> = (0..7)
            .map(|n| folder(n + 1, &format!("f{n}"), vec![file(n + 20, "x", 100)]))
            .collect();
        many[6].children.push(file(50, "y", 0));
        let rings = Rings::new(&folder(0, "top", many), Beside::default());
        let branches: Vec<_> = rings.parts.iter().map(|p| (p.ring, p.branch)).collect();
        let expected: Vec<_> = (0..7_usize)
            .flat_map(|n| [1, 2].map(|ring| (ring, Some(n).filter(|n| *n < 5))))
            .collect();
        assert_eq!(branches, expected);
    }

    /// The answer is one moment of a map that grows, and the numbers of a folder and of what is in it can be of two moments.
    #[test]
    fn odd_numbers_draw_something_that_fits() {
        let mut more = folder(0, "top", vec![file(1, "a", 80), file(2, "b", 80)]);
        more.node.bytes = 100;
        let rings = Rings::new(&more, Beside::default());
        assert!(close(rings.parts.last().unwrap().to, 1.0), "{rings:?}");
        let rings = Rings::new(&folder(9, "disk", vec![more, file(3, "c", 100)]), Beside::default());
        assert!(rings.parts.iter().filter(|p| p.ring == 2).all(|p| p.to <= 0.5 + 1e-9), "{rings:?}");
        assert_eq!(Rings::new(&folder(0, "empty", vec![]), Beside::default()).parts, []);
        let huge = Rings::new(
            &folder(0, "top", vec![file(1, "a", u64::MAX)]),
            Beside {
                hidden: 9,
                pending: u64::MAX,
            },
        );
        assert!(huge.parts.iter().all(|p| p.from.is_finite() && p.to <= 1.0 + 1e-9));
    }

    #[test]
    fn the_keys_go_along_a_folder_into_it_and_out_again() {
        let rings = rings(Beside { hidden: 500, pending: 0 });
        let go = |now: Option<&str>, key: &str| {
            let now = now.map(|n| rings.parts.iter().position(|p| p.name == n).unwrap());
            rings.next(now, key).map(|i| rings.parts[i].name.as_str())
        };
        for (now, key, to) in [
            (None, "down", Some("Work")),
            (None, "x", None),
            (Some("Work"), "down", Some("Music")),
            (Some("Work"), "up", None),
            (Some("Music"), "up", Some("Work")),
            (Some("Work"), "end", Some("Hidden space")),
            (Some("Hidden space"), "down", None),
            (Some("Hidden space"), "home", Some("Work")),
            (Some("Work"), "right", Some("films")),
            (Some("films"), "left", Some("Work")),
            (Some("films"), "right", Some("raw.mov")),
            (Some("Work"), "left", None),
            (Some("Work"), "m", Some("Music")),
            (Some("Music"), "M", None),
            (Some("Work"), "z", None),
            (Some("Work"), "tab", None),
        ] {
            assert_eq!(go(now, key), to, "{now:?} {key}");
        }
        assert_eq!(Rings::default().next(None, "down"), None);
    }

    #[test]
    fn the_part_under_the_pointer_is_found() {
        let rings = rings(Beside::default());
        let radii = Radii::new(200.0);
        assert_eq!(rings.at(&radii, 3.0, -4.0), Spot::Middle);
        assert_eq!(rings.at(&radii, 200.5, 0.0), Spot::Nothing);
        for (i, p) in rings.parts.iter().enumerate() {
            let (near, far) = radii.ring(p.ring);
            let angle = ((p.from + p.to) / 2.0 * std::f64::consts::TAU) as f32;
            let r = (near + far) / 2.0;
            assert_eq!(rings.at(&radii, r * angle.sin(), -r * angle.cos()), Spot::Part(i), "{}", p.name);
        }
        // Outside of a file there is nothing.
        let music = part(&rings, "Music");
        let angle = ((music.from + music.to) / 2.0 * std::f64::consts::TAU) as f32;
        assert_eq!(rings.at(&radii, 199.0 * angle.sin(), -199.0 * angle.cos()), Spot::Nothing);
    }

    #[test]
    fn a_word_gets_only_the_room_inside_its_part() {
        let radii = Radii::new(200.0);
        let of = |from, to| {
            let one = Rings::new(&folder(0, "top", vec![file(1, "a", 1)]), Beside::default())
                .parts
                .remove(0);
            room(&Part { from, to, ..one }, &radii, 14.0)
        };
        let (near, far) = radii.ring(1);
        let (x, y, wide) = of(0.2, 0.3);
        assert!(x > near && y.abs() < 0.01 && wide > 30.0 && wide < far - near, "{x} {y} {wide}");
        assert_eq!(of(0.249, 0.251).2, 0.0, "a sliver holds no word");
        assert!(of(0.9, 1.0).2 > 0.0 && of(0.0, 1.0).2 > 40.0);
    }
}
