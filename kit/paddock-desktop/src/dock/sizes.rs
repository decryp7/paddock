//! How the parts of a dock share their room: nobody gets less than it needs, as long as the room is enough for all.

use super::tree::Area;

/// What a kind of panel needs, in units of length. They are the same on every screen, whatever its scale. `least` is meant for text of the
/// ordinary size: with larger text the panel needs as much more.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sizes {
    /// The width and the height that it wants when a part of the dock opens with it. `None`: no wish.
    pub wanted: Option<(f32, f32)>,
    /// With less than this width and height it can't be used.
    pub least: (f32, f32),
}

/// GPUI Kit's own floor: no part is made smaller than that.
pub(super) const FLOOR: f32 = 100.0;

impl Default for Sizes {
    fn default() -> Self {
        Self {
            wanted: None,
            least: (FLOOR, FLOOR),
        }
    }
}

impl Sizes {
    /// The size that it wants for an outer part of the dock.
    pub(super) fn wanted_at(&self, area: Area) -> Option<f32> {
        let (width, height) = self.wanted?;
        match area {
            Area::Left | Area::Right => Some(width),
            Area::Bottom => Some(height),
            Area::Center => None,
        }
    }

    /// The least size for text that is `text` times as large as the ordinary one.
    pub(super) fn least_at(&self, text: f32) -> (f32, f32) {
        // Smaller text makes no panel usable that has less room.
        let text = if text.is_finite() { text.max(1.0) } else { 1.0 };
        (self.least.0 * text, self.least.1 * text)
    }
}

/// What stands in a part of the dock, as far as its size goes.
#[derive(Debug, Clone)]
pub(super) enum Part {
    /// Tabs on top of each other, with the least size of each panel.
    Tabs(Vec<(f32, f32)>),
    /// From the left to the right.
    Beside(Vec<Part>),
    /// From the top to the bottom.
    Below(Vec<Part>),
}

impl Part {
    /// The least width and height: tabs need what the largest of them needs, parts in a row what they need together.
    pub(super) fn least(&self) -> (f32, f32) {
        let parts = |parts: &[Self]| parts.iter().map(Self::least).collect::<Vec<_>>();
        let sum = |of: &mut dyn Iterator<Item = f32>| of.sum::<f32>().max(FLOOR);
        let most = |of: &mut dyn Iterator<Item = f32>| of.fold(FLOOR, f32::max);
        let widths = |of: &[(f32, f32)], how: &dyn Fn(&mut dyn Iterator<Item = f32>) -> f32| how(&mut of.iter().map(|one| one.0));
        let heights = |of: &[(f32, f32)], how: &dyn Fn(&mut dyn Iterator<Item = f32>) -> f32| how(&mut of.iter().map(|one| one.1));
        match self {
            Self::Tabs(panels) => (widths(panels, &most), heights(panels, &most)),
            Self::Beside(all) => (widths(&parts(all), &sum), heights(&parts(all), &most)),
            Self::Below(all) => (widths(&parts(all), &most), heights(&parts(all), &sum)),
        }
    }
}

/// Shares `room` out: in the proportion of `sizes`, but each part gets its least size first. When there is not enough for that, everybody
/// gets the same share of its least size, so that nothing disappears. What is no size in a file counts as the least one.
pub(super) fn fit(room: f32, sizes: &[f32], least: &[f32]) -> Vec<f32> {
    let needed: f32 = least.iter().sum();
    if needed >= room {
        return least.iter().map(|l| l * room / needed.max(1.0)).collect();
    }
    let is_size = |s: &f32| s.is_finite() && *s > 0.0;
    let size = |n: usize| sizes.get(n).copied().filter(is_size).unwrap_or(least[n]);
    let mut shared: Vec<_> = (0..least.len()).map(|n| (size(n), least[n], false)).collect();
    loop {
        let taken: f32 = shared.iter().filter(|(.., is_least)| *is_least).map(|(_, least, _)| least).sum();
        let wanted: f32 = shared.iter().filter(|(.., is_least)| !is_least).map(|(size, ..)| size).sum();
        let share = (room - taken) / wanted;
        // Whoever gets too little takes its least size, and the others share what is left. Each round settles one of them, or is the last.
        let mut is_done = true;
        for (size, least, is_least) in &mut shared {
            if !*is_least && *size * share < *least {
                (*is_least, is_done) = (true, false);
            }
        }
        if is_done {
            let gets = |(size, least, is_least)| if is_least { least } else { size * share };
            return shared.into_iter().map(gets).collect();
        }
    }
}

/// The sizes after the divider behind part `at` went by `by`, to the end when that is positive. The part that it goes to gives first, then the
/// ones behind that one. When all have their least size it stops. A part that is smaller already, in a small window, gives nothing.
pub(super) fn drag(sizes: &[f32], least: &[f32], at: usize, by: f32) -> Vec<f32> {
    let mut sizes = sizes.to_vec();
    if at + 1 >= sizes.len() || !by.is_finite() {
        return sizes;
    }
    let (taker, givers): (_, Vec<usize>) = if by > 0.0 {
        (at, (at + 1..sizes.len()).collect())
    } else {
        (at + 1, (0..=at).rev().collect())
    };
    let mut left = by.abs();
    for giver in givers {
        let gives = (sizes[giver] - least[giver]).max(0.0).min(left);
        sizes[giver] -= gives;
        sizes[taker] += gives;
        left -= gives;
    }
    sizes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_near(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01)
    }

    #[test]
    fn each_part_gets_its_least_size_first() {
        type Row = (&'static str, f32, &'static [f32], &'static [f32], &'static [f32]);
        let rows: [Row; 9] = [
            ("as it was", 600.0, &[200.0, 400.0], &[100.0, 100.0], &[200.0, 400.0]),
            ("a larger window", 1200.0, &[200.0, 400.0], &[100.0, 100.0], &[400.0, 800.0]),
            ("one would be too small", 400.0, &[200.0, 600.0], &[150.0, 100.0], &[150.0, 250.0]),
            (
                "then the next one too",
                400.0,
                &[50.0, 200.0, 550.0],
                &[150.0, 90.0, 100.0],
                &[150.0, 90.0, 160.0],
            ),
            ("just enough", 300.0, &[10.0, 500.0], &[100.0, 200.0], &[100.0, 200.0]),
            ("not enough", 150.0, &[10.0, 500.0], &[100.0, 200.0], &[50.0, 100.0]),
            ("no room at all", 0.0, &[10.0, 500.0], &[100.0, 200.0], &[0.0, 0.0]),
            ("a file without sizes", 300.0, &[], &[100.0, 100.0], &[150.0, 150.0]),
            ("a file with nonsense", 300.0, &[f32::NAN, -5.0], &[100.0, 100.0], &[150.0, 150.0]),
        ];
        for (name, room, sizes, least, wanted) in rows {
            let got = fit(room, sizes, least);
            assert!(is_near(&got, wanted), "{name}: {got:?}");
        }
    }

    #[test]
    fn a_divider_stops_at_the_least_size() {
        let least = [100.0, 150.0, 100.0];
        let start = [200.0, 300.0, 200.0];
        let rows = [
            ("to the right", start, 0, 50.0, [250.0, 250.0, 200.0]),
            ("to the left", start, 0, -50.0, [150.0, 350.0, 200.0]),
            ("to the left, too far", start, 0, -500.0, [100.0, 400.0, 200.0]),
            ("it pushes the next one", start, 0, 200.0, [400.0, 150.0, 150.0]),
            ("and then it stops", start, 0, 900.0, [450.0, 150.0, 100.0]),
            ("the last one", start, 1, 500.0, [200.0, 400.0, 100.0]),
            (
                "one that is too small already",
                [80.0, 300.0, 200.0],
                0,
                -50.0,
                [80.0, 300.0, 200.0],
            ),
            ("no divider", start, 2, 50.0, start),
        ];
        for (name, sizes, at, by, wanted) in rows {
            let got = drag(&sizes, &least, at, by);
            assert!(is_near(&got, &wanted), "{name}: {got:?}");
        }
    }

    #[test]
    fn a_part_needs_what_its_panels_need() {
        let tabs = |w, h| Part::Tabs(vec![(w, h)]);
        let column = || Part::Below(vec![tabs(300.0, 120.0), tabs(200.0, 180.0)]);
        let rows = [
            ("nothing in it", Part::Tabs(vec![]), (100.0, 100.0)),
            (
                "the largest of the tabs",
                Part::Tabs(vec![(300.0, 50.0), (120.0, 200.0)]),
                (300.0, 200.0),
            ),
            ("a row", Part::Beside(vec![tabs(300.0, 120.0), tabs(200.0, 180.0)]), (500.0, 180.0)),
            ("a column", column(), (300.0, 300.0)),
            (
                "a column in a row",
                Part::Beside(vec![column(), tabs(100.0, 400.0)]),
                (400.0, 400.0),
            ),
        ];
        for (name, part, wanted) in rows {
            assert_eq!(part.least(), wanted, "{name}");
        }
    }

    /// A screen with a scale shows the same units larger, so nothing is calculated for it.
    #[test]
    fn larger_text_needs_more_room() {
        let sizes = Sizes {
            least: (200.0, 120.0),
            ..Sizes::default()
        };
        let rows = [
            ("ordinary", 1.0, (200.0, 120.0)),
            ("larger", 1.5, (300.0, 180.0)),
            ("smaller", 0.8, (200.0, 120.0)),
            ("nonsense", f32::NAN, (200.0, 120.0)),
        ];
        for (name, text, wanted) in rows {
            assert_eq!(sizes.least_at(text), wanted, "{name}");
        }
    }
}
