//! The readings of a chart, and what of them is drawn.

use super::axis::Axis;
use crate::number::Region;
use gpui::{Hsla, SharedString};
use std::rc::Rc;

/// One reading. A time without a value is known to have none: there the line has a gap, and never a zero.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    /// The time, in milliseconds since 1970.
    pub at: i64,
    /// What was read. `None` when it is not known.
    pub value: Option<f64>,
}

impl Reading {
    /// A reading. A value that is no number, or has no end, is not known.
    pub fn new(at: i64, value: impl Into<Option<f64>>) -> Self {
        Self {
            at,
            value: value.into().filter(|v| v.is_finite()),
        }
    }
}

/// How readings are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Style {
    /// A line.
    #[default]
    Line,
    /// A line with a wash below it.
    Area,
    /// A line of dashes, for what is not measured, such as a forecast.
    Dashed,
    /// A column for each reading, from zero.
    Columns,
}

/// A place in a chart: pixels from its left side, and the value.
pub type Place = (f32, f64);

type Says = Rc<dyn Fn(&Reading, &Region) -> SharedString>;

/// Readings under one name.
#[derive(Clone)]
pub struct Line {
    /// Its name in the legend.
    pub name: SharedString,
    pub(super) style: Style,
    pub(super) color: Option<Hsla>,
    pub(super) readings: Rc<[Reading]>,
    pub(super) range: Option<(f64, f64)>,
    gap: i64,
    pub(super) says: Option<Says>,
}

impl Line {
    /// A line through these readings, in the order of their times.
    pub fn new(name: impl Into<SharedString>, mut readings: Vec<Reading>) -> Self {
        for r in &mut readings {
            *r = Reading::new(r.at, r.value);
        }
        if !readings.is_sorted_by_key(|r| r.at) {
            readings.sort_by_key(|r| r.at);
        }
        let values = readings.iter().filter_map(|r| r.value);
        let range = values.fold(None, |range: Option<(f64, f64)>, v| {
            Some(range.map_or((v, v), |(low, high)| (low.min(v), high.max(v))))
        });
        Self {
            name: name.into(),
            style: Style::Line,
            color: None,
            readings: readings.into(),
            range,
            gap: i64::MAX,
            says: None,
        }
    }

    /// What stands at the cursor instead of the plain value of a reading, for example with the lowest and the highest of its time. It is asked
    /// only for a reading that has a value.
    pub fn says(mut self, words: impl Fn(&Reading, &Region) -> SharedString + 'static) -> Self {
        self.says = Some(Rc::new(words));
        self
    }

    /// Draws it another way.
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Its colour from the theme. Without one it takes the next of the chart's colours, by its place among the lines.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// More than so many milliseconds between two readings are a gap too, as when the computer slept.
    pub fn gap_after(mut self, millis: i64) -> Self {
        self.gap = millis;
        self
    }

    /// Whether something of it can be seen between two times: a value, or the line between one before and one after.
    pub(super) fn is_in(&self, (from, to): (i64, i64)) -> bool {
        let first = self.readings.partition_point(|r| r.at < from);
        let end = self.readings.partition_point(|r| r.at <= to);
        let known = |r: &Reading| r.value.is_some();
        self.readings[first..end].iter().any(known)
            || (first == end
                && first.checked_sub(1).is_some_and(|before| {
                    let around = self.readings.get(before..=first).unwrap_or_default();
                    around.len() == 2 && around.iter().all(known) && around[1].at.saturating_sub(around[0].at) <= self.gap
                }))
    }

    /// The last reading.
    pub fn last(&self) -> Option<Reading> {
        self.readings.last().copied()
    }

    /// The readings that are seen, and one more on each side: a line runs on over the edge.
    fn seen(&self, axis: &Axis) -> &[Reading] {
        let (from, to) = axis.seen();
        let first = self.readings.partition_point(|r| (r.at as f64) < from).saturating_sub(1);
        let end = (self.readings.partition_point(|r| r.at as f64 <= to) + 1).min(self.readings.len());
        self.readings.get(first..end).unwrap_or_default()
    }

    /// The reading nearest to a time.
    pub fn nearest(&self, at: i64) -> Option<Reading> {
        let after = self.readings.partition_point(|r| r.at < at);
        let near = self.readings.get(after.saturating_sub(1)..(after + 1).min(self.readings.len()))?;
        near.iter().min_by_key(|r| r.at.abs_diff(at)).copied()
    }

    /// The reading whose cell or column holds a time: the last one that is not after it, or the first of all.
    pub(super) fn holding(&self, at: i64) -> Option<Reading> {
        let after = self.readings.partition_point(|r| r.at <= at);
        self.readings.get(after.saturating_sub(1)).copied()
    }

    /// The next reading after a time, or the one before it.
    pub fn next(&self, at: i64, forward: bool) -> Option<i64> {
        let place = match forward {
            true => self.readings.partition_point(|r| r.at <= at),
            false => self.readings.partition_point(|r| r.at < at).checked_sub(1)?,
        };
        self.readings.get(place).map(|r| r.at)
    }

    /// The parts to draw, with a gap between two parts. Of all readings on one pixel only the first, the lowest, the highest and the last
    /// are kept: more can't be seen, and no peak gets lost. For 100,000 readings that takes 0.16 ms (docs/benchmarks.md, "A chart of the GPUI kit").
    pub fn parts(&self, axis: &Axis, width: f32) -> Vec<Vec<Place>> {
        let mut parts: Vec<Vec<Place>> = Vec::new();
        let mut part: Vec<Place> = Vec::new();
        let mut pixel: Option<Pixel> = None;
        let mut before: Option<i64> = None;
        for r in self.seen(axis) {
            let slept = before.is_some_and(|b| r.at.saturating_sub(b) > self.gap);
            before = Some(r.at);
            if r.value.is_none() || slept {
                part.extend(pixel.take().into_iter().flat_map(Pixel::places));
                if !part.is_empty() {
                    parts.push(std::mem::take(&mut part));
                }
            }
            let Some(value) = r.value else { continue };
            let place = (axis.x(r.at as f64, width), value);
            match &mut pixel {
                Some(p) if p.first.0.floor() == place.0.floor() => p.add(place),
                _ => part.extend(pixel.replace(Pixel::new(place)).into_iter().flat_map(Pixel::places)),
            }
        }
        part.extend(pixel.into_iter().flat_map(Pixel::places));
        if !part.is_empty() {
            parts.push(part);
        }
        parts
    }

    /// The readings that are seen, each with the left and the right side of its cell. A cell reaches to the next reading, at most as far as
    /// readings usually stand apart.
    fn spans(&self, axis: &Axis, width: f32) -> impl Iterator<Item = (Reading, f32, f32)> {
        let seen = self.seen(axis);
        let mut apart: Vec<i64> = seen.windows(2).map(|w| w[1].at - w[0].at).filter(|d| *d > 0).collect();
        apart.sort_unstable();
        // A single reading has no length of its own.
        let usual = apart.get(apart.len() / 2).copied().unwrap_or(1).min(self.gap);
        seen.iter().enumerate().map(move |(i, r)| {
            let next = seen.get(i + 1).map_or(i64::MAX, |n| n.at);
            let end = next.min(r.at.saturating_add(usual));
            (*r, axis.x(r.at as f64, width), axis.x(end as f64, width))
        })
    }

    /// Where the cells of the readings have their middles, also of those without a value.
    pub(super) fn middles(&self, axis: &Axis, width: f32) -> Vec<(i64, f32)> {
        let middle = |(r, left, right): (Reading, f32, f32)| (r.at, (left + right.max(left + 1.0)) / 2.0);
        self.spans(axis, width).map(middle).collect()
    }

    /// Where the cursor stands at the reading of this time: in the middle of its column, as far as that is seen. `None`: there is no such
    /// reading, or it is not seen.
    pub(super) fn cell_x(&self, at: i64, axis: &Axis, width: f32) -> Option<f32> {
        self.readings.binary_search_by_key(&at, |r| r.at).ok()?;
        let (_, left, right) = self.spans(axis, width).find(|(r, ..)| r.at == at)?;
        (right >= 0.0 && left <= width).then(|| ((left + right) / 2.0).clamp(0.0, width))
    }

    /// Cells side by side: the left and the right side of each, and the highest value in it. Each is at least a pixel wide.
    pub fn cells(&self, axis: &Axis, width: f32) -> Vec<(f32, f32, f64)> {
        let mut cells: Vec<(f32, f32, f64)> = Vec::new();
        for (r, left, right) in self.spans(axis, width) {
            let Some(value) = r.value else { continue };
            // Many on one pixel are one cell.
            let narrow = right - left < 1.0;
            let left = if narrow { left.floor() } else { left };
            match cells.last_mut() {
                Some(last) if narrow && last.0 == left => last.2 = last.2.max(value),
                _ => cells.push((left, right.max(left + 1.0), value)),
            }
        }
        cells
    }
}

/// The readings on one pixel.
struct Pixel {
    first: Place,
    low: (usize, Place),
    high: (usize, Place),
    last: (usize, Place),
}

impl Pixel {
    fn new(place: Place) -> Self {
        Self {
            first: place,
            low: (0, place),
            high: (0, place),
            last: (0, place),
        }
    }

    fn add(&mut self, place: Place) {
        self.last = (self.last.0 + 1, place);
        if place.1 < self.low.1.1 {
            self.low = self.last;
        }
        if place.1 > self.high.1.1 {
            self.high = self.last;
        }
    }

    /// Each of the four once, in the order of their times.
    fn places(self) -> impl Iterator<Item = Place> {
        let mut four = [(0, self.first), self.low, self.high, self.last];
        four.sort_by_key(|(n, _)| *n);
        let mut before = None;
        four.into_iter()
            .filter(move |(n, _)| before.replace(*n) != Some(*n))
            .map(|(_, place)| place)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_that_was_put_together_by_hand_is_cleaned_too() {
        let reading = |at, value| Reading { at, value: Some(value) };
        let line = Line::new("a", vec![reading(0, f64::NAN), reading(1, 5.0), reading(2, f64::INFINITY)]);
        assert_eq!(line.range, Some((5.0, 5.0)));
        assert_eq!(line.last(), Some(Reading { at: 2, value: None }));
    }

    #[test]
    fn a_line_is_in_a_time_with_a_value_or_when_it_runs_through() {
        let through = line(&[(0, Some(1.0)), (10, Some(1.0)), (20, None), (30, Some(1.0))]);
        for (time, is) in [
            ((0, 5), true),
            ((10, 10), true),
            ((3, 7), true),
            ((12, 15), false),
            ((20, 25), false),
            ((31, 40), false),
            ((-5, -1), false),
        ] {
            assert_eq!(through.is_in(time), is, "{time:?}");
        }
        assert!(!through.gap_after(5).is_in((3, 7)));
        assert!(!line(&[]).is_in((0, 1)));
    }

    fn line(readings: &[(i64, Option<f64>)]) -> Line {
        Line::new("a", readings.iter().map(|(at, v)| Reading::new(*at, *v)).collect())
    }

    #[test]
    fn what_is_not_known_is_a_gap_and_never_a_zero() {
        let axis = Axis::new(0, 10_000);
        let some = [
            (0, Some(1.0)),
            (1000, Some(2.0)),
            (2000, None),
            (3000, Some(4.0)),
            (4000, Some(f64::NAN)),
            (5000, Some(6.0)),
            (6000, Some(7.0)),
        ];
        let l = line(&some);
        assert_eq!(
            l.parts(&axis, 100.0),
            [vec![(0.0, 1.0), (10.0, 2.0)], vec![(30.0, 4.0)], vec![(50.0, 6.0), (60.0, 7.0)]]
        );
        assert_eq!(l.range, Some((1.0, 7.0)));
        assert_eq!(
            l.cells(&axis, 100.0).iter().map(|c| c.0).collect::<Vec<_>>(),
            [0.0, 10.0, 30.0, 50.0, 60.0]
        );
        // Asleep for three seconds.
        let slept = line(&[(0, Some(1.0)), (1000, Some(2.0)), (4000, Some(3.0))]).gap_after(2000);
        assert_eq!(slept.parts(&axis, 100.0), [vec![(0.0, 1.0), (10.0, 2.0)], vec![(40.0, 3.0)]]);
        for none in [line(&[]), line(&[(0, None), (1, Some(f64::INFINITY))])] {
            assert!(none.parts(&axis, 100.0).is_empty() && none.range.is_none() && none.cells(&axis, 100.0).is_empty());
        }
    }

    #[test]
    fn of_many_readings_on_a_pixel_the_peaks_stay() {
        const MANY: i64 = 100_000;
        let mut some: Vec<_> = (0..MANY).map(|i| (i, Some((i % 7) as f64))).collect();
        some[50_003].1 = Some(99.0);
        some[70_001].1 = Some(-5.0);
        let parts = line(&some).parts(&Axis::new(0, MANY - 1), 500.0);
        assert_eq!(parts.len(), 1);
        assert!(parts[0].len() <= 501 * 4, "{}", parts[0].len());
        assert!(parts[0].is_sorted_by(|a, b| a.0 <= b.0));
        let has = |v: f64| parts[0].iter().any(|p| p.1 == v);
        assert!(has(99.0) && has(-5.0));
        assert_eq!((parts[0][0].1, parts[0].last().map(|p| p.1)), (0.0, Some(((MANY - 1) % 7) as f64)));
        let cells = line(&some).cells(&Axis::new(0, MANY - 1), 500.0);
        assert!(cells.len() <= 501, "{}", cells.len());
        assert!(cells.iter().any(|c| c.2 == 99.0));
    }

    #[test]
    fn a_line_runs_on_over_the_edges_and_unsorted_readings_are_sorted() {
        let mut axis = Axis::new(0, 100_000);
        axis.show(30_000.0, 50_000.0);
        let l = line(&[
            (80_000, Some(8.0)),
            (0, Some(0.0)),
            (20_000, Some(2.0)),
            (40_000, Some(4.0)),
            (60_000, Some(6.0)),
        ]);
        assert_eq!(l.parts(&axis, 100.0), [[(-50.0, 2.0), (50.0, 4.0), (150.0, 6.0)]]);
        assert_eq!(l.last(), Some(Reading::new(80_000, 8.0)));
        // Nothing within the part, and still the line goes through it.
        axis.show(41_000.0, 49_000.0);
        assert_eq!(l.parts(&axis, 100.0).concat().len(), 2);
    }

    #[test]
    fn the_cursor_finds_readings() {
        let l = line(&[(0, Some(0.0)), (100, None), (200, Some(2.0))]);
        let near = |at| l.nearest(at).map(|r| (r.at, r.value));
        assert_eq!(
            [near(-50), near(60), near(149), near(151), near(9999)],
            [
                Some((0, Some(0.0))),
                Some((100, None)),
                Some((100, None)),
                Some((200, Some(2.0))),
                Some((200, Some(2.0)))
            ]
        );
        assert_eq!([l.next(0, true), l.next(50, true), l.next(200, true)], [Some(100), Some(100), None]);
        assert_eq!(
            [l.next(0, false), l.next(50, false), l.next(200, false)],
            [None, Some(0), Some(100)]
        );
        assert_eq!((line(&[]).nearest(3), line(&[]).next(3, true)), (None, None));
    }

    /// A day begins at its left side, and the cursor belongs to the whole of it.
    #[test]
    fn a_cell_holds_its_time_and_the_cursor_stands_in_its_middle() {
        let l = line(&[(0, Some(1.0)), (1000, None), (2000, Some(3.0))]);
        let holds = |at| l.holding(at).map(|r| r.at);
        assert_eq!(
            [holds(-5), holds(0), holds(999), holds(1000), holds(1999), holds(9999)],
            [Some(0), Some(0), Some(0), Some(1000), Some(1000), Some(2000)]
        );
        assert_eq!(line(&[]).holding(5), None);
        let mut axis = Axis::new(0, 100_000);
        axis.show(500.0, 5_500.0);
        let of = |at| l.cell_x(at, &axis, 100.0);
        // The first one is seen by half, and there its middle is the edge.
        assert_eq!([of(0), of(1000), of(2000), of(1500)], [Some(0.0), Some(20.0), Some(40.0), None]);
        assert_eq!(l.middles(&axis, 100.0), [(0, 0.0), (1000, 20.0), (2000, 40.0)]);
        axis.show(50_000.0, 60_000.0);
        assert_eq!(l.cell_x(2000, &axis, 100.0), None);
    }

    #[test]
    fn a_cell_reaches_to_the_next_reading_and_not_over_a_gap() {
        let l = line(&[(0, Some(1.0)), (1000, Some(2.0)), (2000, Some(3.0)), (7000, Some(4.0))]);
        let cells = l.cells(&Axis::new(0, 10_000), 100.0);
        assert_eq!(cells, [(0.0, 10.0, 1.0), (10.0, 20.0, 2.0), (20.0, 30.0, 3.0), (70.0, 80.0, 4.0)]);
        let one = line(&[(5000, Some(1.0))]).cells(&Axis::new(0, 10_000), 100.0);
        assert_eq!(one, [(50.0, 51.0, 1.0)]);
    }
}
