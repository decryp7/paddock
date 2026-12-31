//! The axes of a chart: which part of the time is seen, where a time or a value stands, and the round places that get a word.

use gpui::EntityId;
use jiff::civil::{DateTime, Time};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};

/// The shortest time that a chart shows, in milliseconds.
const LEAST: f64 = 5_000.0;
const SECOND: i64 = 1000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// The time of a chart, and the part of it that is seen. Several charts may share one: then they zoom together, and the cursor stands at the
/// same time in all of them. Times are milliseconds since 1970, as [`Timestamp::as_millisecond`] gives them.
#[derive(Debug, Clone)]
pub struct Axis {
    whole: (f64, f64),
    seen: (f64, f64),
    cursor: Option<i64>,
    /// The chart that the pointer is in.
    under: Option<EntityId>,
    zone: TimeZone,
    /// Whether a click chooses a time, and the chosen one.
    chooses: bool,
    chosen: Option<i64>,
}

/// The distance between two words of a time axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// So many milliseconds, a part of a day.
    Part(i64),
    /// So many days.
    Days(i64),
    /// So many months.
    Months(i64),
}

impl Step {
    fn least(self) -> f64 {
        let millis = match self {
            Self::Part(millis) => millis,
            Self::Days(days) => days * DAY,
            Self::Months(months) => months * 30 * DAY,
        };
        millis as f64
    }

    /// The last round place at or before `at`.
    fn floor(self, at: DateTime) -> Option<DateTime> {
        let day = at.date();
        match self {
            Self::Part(millis) => {
                let into = at.duration_since(day.to_datetime(Time::midnight())).as_millis() as i64;
                day.to_datetime(Time::midnight())
                    .checked_add((into - into % millis).milliseconds())
                    // conformance: dropped-error — a time that no calendar holds has no mark
                    .ok()
            }
            Self::Days(days) => {
                // A Monday: weeks begin there.
                let since = day.duration_since(jiff::civil::date(1970, 1, 5)).as_hours() / 24;
                // conformance: dropped-error — a time that no calendar holds has no mark
                Some(day.checked_sub(since.rem_euclid(days).days()).ok()?.to_datetime(Time::midnight()))
            }
            Self::Months(months) => {
                let month = i64::from(day.year()) * 12 + i64::from(day.month()) - 1;
                let back = month.rem_euclid(months);
                // conformance: dropped-error — a time that no calendar holds has no mark
                Some(day.first_of_month().checked_sub(back.months()).ok()?.to_datetime(Time::midnight()))
            }
        }
    }

    fn next(self, at: DateTime) -> Option<DateTime> {
        let span = match self {
            Self::Part(millis) => millis.milliseconds(),
            Self::Days(days) => days.days(),
            Self::Months(months) => months.months(),
        };
        // conformance: dropped-error — a time that no calendar holds has no mark
        at.checked_add(span).ok()
    }
}

const STEPS: [Step; 26] = [
    Step::Part(SECOND),
    Step::Part(2 * SECOND),
    Step::Part(5 * SECOND),
    Step::Part(10 * SECOND),
    Step::Part(15 * SECOND),
    Step::Part(30 * SECOND),
    Step::Part(MINUTE),
    Step::Part(2 * MINUTE),
    Step::Part(5 * MINUTE),
    Step::Part(10 * MINUTE),
    Step::Part(15 * MINUTE),
    Step::Part(30 * MINUTE),
    Step::Part(HOUR),
    Step::Part(2 * HOUR),
    Step::Part(4 * HOUR),
    Step::Part(6 * HOUR),
    Step::Part(12 * HOUR),
    Step::Days(1),
    Step::Days(2),
    Step::Days(4),
    Step::Days(7),
    Step::Days(14),
    Step::Months(1),
    Step::Months(3),
    Step::Months(12),
    Step::Months(120),
];

impl Axis {
    /// The time from `from` to `to`, all of it seen, in the time zone of this computer.
    pub fn new(from: i64, to: i64) -> Self {
        let whole = whole(from, to);
        Self {
            whole,
            seen: whole,
            cursor: None,
            under: None,
            zone: TimeZone::system(),
            chooses: false,
            chosen: None,
        }
    }

    /// A click in one of its charts, or Enter at the cursor, chooses the time there. A line stands at it in all of them, also when the
    /// pointer is elsewhere.
    pub fn choosing(mut self) -> Self {
        self.chooses = true;
        self
    }

    /// The same in another time zone.
    pub fn in_zone(mut self, zone: TimeZone) -> Self {
        self.zone = zone;
        self
    }

    /// The part that is seen.
    pub fn seen(&self) -> (f64, f64) {
        self.seen
    }

    /// All of the time, from its first to its last millisecond.
    pub(super) fn all(&self) -> (i64, i64) {
        (self.whole.0 as i64, self.whole.1 as i64)
    }

    /// Whether only a part is seen.
    pub fn is_zoomed(&self) -> bool {
        self.seen != self.whole
    }

    /// Another time, as when new readings come. Without a zoom all of it is seen. A part that reached to the end goes along with the end, any
    /// other part stays where it is.
    pub fn set_whole(&mut self, from: i64, to: i64) {
        let (zoomed, at_end) = (self.is_zoomed(), self.seen.1 >= self.whole.1);
        self.whole = whole(from, to);
        match (zoomed, at_end) {
            (false, _) => self.seen = self.whole,
            (true, true) => self.show(self.whole.1 - self.span(), self.whole.1),
            (true, false) => self.show(self.seen.0, self.seen.1),
        }
    }

    /// How long the part is that is seen.
    pub fn span(&self) -> f64 {
        self.seen.1 - self.seen.0
    }

    /// Where a time stands in a chart of this width.
    pub fn x(&self, at: f64, width: f32) -> f32 {
        ((at - self.seen.0) / self.span() * f64::from(width)) as f32
    }

    /// The time at a place.
    pub fn at(&self, x: f32, width: f32) -> f64 {
        self.seen.0 + f64::from(x) / f64::from(width.max(1.0)) * self.span()
    }

    /// Shows `from` to `to`, moved and shortened until it lies within the whole.
    pub fn show(&mut self, from: f64, to: f64) {
        let whole = self.whole.1 - self.whole.0;
        let (from, to) = (from.min(to), from.max(to));
        if !from.is_finite() || !to.is_finite() {
            return;
        }
        let span = (to - from).clamp(LEAST.min(whole), whole);
        if span >= whole {
            return self.show_whole();
        }
        let start = ((from + to - span) / 2.0).clamp(self.whole.0, self.whole.1 - span);
        self.seen = (start, start + span);
    }

    /// Shows all.
    pub fn show_whole(&mut self) {
        self.seen = self.whole;
    }

    /// Makes the part that is seen `factor` times as long, and keeps the time `at` where it is.
    pub fn zoom(&mut self, at: f64, factor: f64) {
        let whole = self.whole.1 - self.whole.0;
        let span = (self.span() * factor).clamp(LEAST.min(whole), whole);
        let start = at - (at - self.seen.0) / self.span() * span;
        self.show(start, start + span);
    }

    /// Moves the part that is seen by so many milliseconds.
    pub fn pan(&mut self, by: f64) {
        self.show(self.seen.0 + by, self.seen.1 + by);
    }

    /// The time that the cursor points to.
    pub fn cursor(&self) -> Option<i64> {
        self.cursor
    }

    /// Where the cursor stands in a chart of this width, when its time is seen. At an edge half a pixel more is the edge too.
    pub(super) fn cursor_x(&self, width: f32) -> Option<f32> {
        self.place(self.cursor?, width)
    }

    fn place(&self, at: i64, width: f32) -> Option<f32> {
        let x = self.x(at as f64, width);
        (-0.5..=width + 0.5).contains(&x).then(|| x.clamp(0.0, width))
    }

    /// The chosen time.
    pub fn chosen(&self) -> Option<i64> {
        self.chosen
    }

    /// Chooses a time, or none.
    pub fn choose(&mut self, at: Option<i64>) {
        self.chosen = at;
    }

    /// Chooses a time when the person can do that here.
    pub(super) fn clicked(&mut self, at: Option<i64>) {
        if self.chooses && at.is_some() {
            self.chosen = at;
        }
    }

    /// Where the chosen time stands, when it is seen.
    pub(super) fn chosen_x(&self, width: f32) -> Option<f32> {
        self.place(self.chosen?, width)
    }

    /// Points to a time, or to none.
    pub fn point_to(&mut self, at: Option<i64>) {
        self.cursor = at;
    }

    /// The pointer is in this chart, at this time.
    pub(super) fn point_in(&mut self, chart: EntityId, at: Option<i64>) {
        self.cursor = at;
        self.under = Some(chart);
    }

    /// The pointer left this chart. It may be in another one already, and that one tells first.
    pub(super) fn leave(&mut self, chart: EntityId) {
        if self.under == Some(chart) {
            self.cursor = None;
            self.under = None;
        }
    }

    /// Points to a time and moves the part that is seen until it holds that time.
    pub fn point_at(&mut self, at: i64) {
        self.cursor = Some(at);
        let (from, to, at) = (self.seen.0, self.seen.1, at as f64);
        self.pan((at - to).max(0.0) + (at - from).min(0.0));
    }

    /// The date and time of day at a time, in the zone of the axis. `None` for a time that no calendar holds.
    pub fn date_time(&self, at: i64) -> Option<DateTime> {
        // conformance: dropped-error — a time that no calendar holds is the answer None
        Some(Timestamp::from_millisecond(at).ok()?.to_zoned(self.zone.clone()).datetime())
    }

    /// Round times that stand at least `apart` pixels from each other, and their distance: whole hours and days of the time zone, also when
    /// its clocks change.
    pub fn ticks(&self, width: f32, apart: f32) -> (Vec<i64>, Step) {
        let least = self.span() * f64::from(apart) / f64::from(width.max(1.0));
        let step = STEPS.into_iter().find(|s| s.least() >= least).unwrap_or(STEPS[STEPS.len() - 1]);
        let first = self.date_time(self.seen.0 as i64).and_then(|at| step.floor(at));
        let times = std::iter::successors(first, |at| step.next(*at));
        // conformance: dropped-error — a time that no calendar holds has no mark
        let millis = times.map_while(|at| Some(at.to_zoned(self.zone.clone()).ok()?.timestamp().as_millisecond()));
        let mut ticks: Vec<i64> = Vec::new();
        // In an hour that the clocks leave out, two places are the same time.
        for at in millis.take(1000).take_while(|at| *at as f64 <= self.seen.1) {
            if at as f64 >= self.seen.0 && ticks.last().is_none_or(|last| at > *last) {
                ticks.push(at);
            }
        }
        (ticks, step)
    }
}

/// A time that is at least a moment long, so that a place in it can be computed.
fn whole(from: i64, to: i64) -> (f64, f64) {
    (from as f64, to.max(from.saturating_add(1)) as f64)
}

/// Where a chart's values begin and end.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scale {
    /// From zero to this value, or without one to the highest reading. Readings below zero stay in the chart.
    Zero(Option<f64>),
    /// Close around the readings, for a level that hardly moves: at least `least` high, and not above `most` or below zero while no reading is.
    Around {
        /// The least height.
        least: f64,
        /// The highest value there should be. A reading above it stays in the chart.
        most: f64,
    },
}

impl Scale {
    /// The lowest and the highest value of the axis for readings between `low` and `high`, and the round values between them that get a word:
    /// at most `count` steps. In `unit`s they are round, for example in gigabytes.
    pub fn range(self, readings: Option<(f64, f64)>, unit: f64, count: usize) -> (f64, f64, Vec<f64>) {
        let (low, high) = readings.unwrap_or((0.0, 0.0));
        let (from, to, rounds) = match self {
            Self::Zero(Some(most)) => (low.min(0.0), most.max(high), false),
            Self::Zero(None) => (low.min(0.0), if high > 0.0 { high } else { unit }, true),
            Self::Around { least, most } => {
                let span = ((high - low) * 1.3).max(least).min(most.max(least));
                let floor = if low < 0.0 { f64::MIN } else { 0.0 };
                let from = ((low + high - span) / 2.0).min(most - span).max(floor);
                (from.min(low), (from + span).max(high), false)
            }
        };
        let to = if to > from { to } else { from + unit };
        let step = step(to - from, unit, count);
        let to = if rounds { (to / step - 1e-9).ceil() * step } else { to };
        let first = (from / step - 1e-9).ceil();
        let ticks = (0..=count).map(|i| (first + i as f64) * step);
        (from, to, ticks.take_while(|v| *v <= to + step * 1e-9).collect())
    }
}

/// A round step that needs at most `count` of itself for `span`.
fn step(span: f64, unit: f64, count: usize) -> f64 {
    let raw = span / unit / count.max(1) as f64;
    if !raw.is_finite() || raw <= 0.0 {
        return unit;
    }
    let power = 10f64.powf(raw.log10().floor());
    let round = [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().find(|m| m * power >= raw * (1.0 - 1e-9));
    round.unwrap_or(10.0) * power * unit
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;

    fn zone(name: &str) -> TimeZone {
        TimeZone::get(name).unwrap()
    }

    fn at(text: &str, name: &str) -> i64 {
        text.parse::<DateTime>()
            .unwrap()
            .to_zoned(zone(name))
            .unwrap()
            .timestamp()
            .as_millisecond()
    }

    fn axis(from: &str, to: &str, name: &str) -> Axis {
        Axis::new(at(from, name), at(to, name)).in_zone(zone(name))
    }

    #[test]
    fn zoom_keeps_the_time_under_the_cursor() {
        let mut a = Axis::new(0, DAY);
        let under = a.at(300.0, 1000.0);
        for _ in 0..5 {
            a.zoom(under, 0.8);
            assert!((a.x(under, 1000.0) - 300.0).abs() < 0.01);
        }
        assert!(a.is_zoomed());
        a.zoom(under, 1e-12);
        assert!((a.span() - LEAST).abs() < 1e-3);
        a.zoom(under, 1e12);
        assert!(!a.is_zoomed());
        a.zoom(f64::NAN, 0.5);
        assert!(!a.is_zoomed());
    }

    #[test]
    fn only_the_chart_that_the_pointer_was_in_last_takes_the_cursor_away() {
        let mut a = Axis::new(0, DAY);
        let (first, second) = (EntityId::from(1), EntityId::from(2));
        a.point_in(first, Some(5));
        // The second tells before the first says that the pointer left.
        a.point_in(second, Some(7));
        a.leave(first);
        assert_eq!(a.cursor(), Some(7));
        a.leave(second);
        assert_eq!(a.cursor(), None);
    }

    #[test]
    fn a_part_that_is_moved_stays_as_long_and_within_the_whole() {
        let mut a = Axis::new(0, 100_000);
        a.show(40_000.0, 20_000.0);
        assert_eq!(a.seen(), (20_000.0, 40_000.0));
        a.pan(-5_000.0);
        assert_eq!(a.seen(), (15_000.0, 35_000.0));
        a.pan(-1e12);
        assert_eq!(a.seen(), (0.0, 20_000.0));
        a.pan(1e12);
        assert_eq!(a.seen(), (80_000.0, 100_000.0));
        // Shorter than a chart can show.
        a.show(50_000.0, 50_000.0);
        assert_eq!(a.seen(), (47_500.0, 52_500.0));
        // A time without a length, and one shorter than the shortest part.
        for (from, to) in [(7, 7), (0, 1000), (i64::MAX, i64::MAX)] {
            let mut a = Axis::new(from, to);
            a.zoom(a.at(1.0, 2.0), 0.5);
            assert!(!a.is_zoomed() && a.span() >= 0.0);
        }
    }

    #[test]
    fn new_readings_move_only_a_part_that_reached_to_the_end() {
        let table = [
            (None, (10_000.0, 110_000.0)),
            (Some((80_000.0, 100_000.0)), (90_000.0, 110_000.0)),
            (Some((40_000.0, 60_000.0)), (40_000.0, 60_000.0)),
            // Its time is gone.
            (Some((0.0, 20_000.0)), (10_000.0, 30_000.0)),
        ];
        for (seen, after) in table {
            let mut a = Axis::new(0, 100_000);
            if let Some((from, to)) = seen {
                a.show(from, to);
            }
            a.set_whole(10_000, 110_000);
            assert_eq!(a.seen(), after, "{seen:?}");
        }
    }

    #[test]
    fn times_are_round_in_the_time_zone() {
        let of = |a: &Axis, width, apart| -> Vec<String> {
            let (ticks, _) = a.ticks(width, apart);
            ticks.iter().map(|t| a.date_time(*t).unwrap().to_string()).collect()
        };
        let day = axis("2026-12-29T13:10:00", "2026-12-30T13:10:00", "Asia/Kolkata");
        assert_eq!(
            of(&day, 700.0, 90.0),
            [
                "2026-12-29T16:00:00",
                "2026-12-29T20:00:00",
                "2026-12-30T00:00:00",
                "2026-12-30T04:00:00",
                "2026-12-30T08:00:00",
                "2026-12-30T12:00:00"
            ]
        );
        // The clocks go forward at 02:00, and back at 03:00: noon is noon on both sides.
        let spring = axis("2026-03-28T12:00:00", "2026-03-30T12:00:00", "Europe/Berlin");
        assert_eq!(
            of(&spring, 400.0, 90.0),
            [
                "2026-03-28T12:00:00",
                "2026-03-29T00:00:00",
                "2026-03-29T12:00:00",
                "2026-03-30T00:00:00",
                "2026-03-30T12:00:00"
            ]
        );
        let night = axis("2026-03-29T01:00:00", "2026-03-29T04:00:00", "Europe/Berlin");
        assert_eq!(
            of(&night, 300.0, 90.0),
            ["2026-03-29T01:00:00", "2026-03-29T03:00:00", "2026-03-29T04:00:00"]
        );
        let year = axis("2026-02-10T00:00:00", "2027-01-10T00:00:00", "Europe/Berlin");
        assert_eq!(
            of(&year, 400.0, 90.0),
            [
                "2026-04-01T00:00:00",
                "2026-07-01T00:00:00",
                "2026-10-01T00:00:00",
                "2027-01-01T00:00:00"
            ]
        );
        // Every second day, counted from one fixed day: the words stay at their days while the time moves on.
        for begin in ["2026-12-19T07:00:00", "2026-12-20T07:00:00"] {
            let days = axis(begin, "2026-12-29T13:00:00", "Europe/Berlin");
            let days = of(&days, 700.0, 90.0);
            assert_eq!(
                days,
                ["21", "23", "25", "27", "29"].map(|d| format!("2026-12-{d}T00:00:00")),
                "{begin}"
            );
        }
        // Weeks begin on a Monday.
        let weeks = axis("2026-12-02T07:00:00", "2026-12-30T07:00:00", "Europe/Berlin");
        let mondays = ["07", "14", "21", "28"].map(|d| format!("2026-12-{d}T00:00:00"));
        assert_eq!(of(&weeks, 420.0, 90.0), mondays);
        // A chart that has no width yet, and a time that no calendar holds.
        assert!(day.ticks(0.0, 90.0).0.len() < 2);
        assert!(Axis::new(i64::MAX - 1, i64::MAX).ticks(500.0, 90.0).0.is_empty());
    }

    #[test]
    fn values_get_round_words() {
        const GB: f64 = 1e9;
        const GIB: f64 = 1_073_741_824.0;
        let hundreds = [0.0, 100.0, 200.0, 300.0, 400.0];
        let zero = Scale::Zero(None);
        let table = [
            (
                zero,
                Some((3.0, 357.0)),
                1.0,
                4,
                (0.0, 400.0, vec![0.0, 100.0, 200.0, 300.0, 400.0]),
            ),
            (
                zero,
                Some((3.0 * GB, 7.1 * GB)),
                GB,
                4,
                (0.0, 8.0 * GB, vec![0.0, 2.0 * GB, 4.0 * GB, 6.0 * GB, 8.0 * GB]),
            ),
            // Memory is counted in units of 1024.
            (
                zero,
                Some((0.0, 373.0 * GIB)),
                GIB,
                4,
                (0.0, 400.0 * GIB, hundreds.map(|n| n * GIB).into()),
            ),
            (
                zero,
                Some((0.0, 1204.0 * GIB)),
                1024.0 * GIB,
                4,
                (0.0, 1536.0 * GIB, vec![0.0, 512.0 * GIB, 1024.0 * GIB, 1536.0 * GIB]),
            ),
            (zero, Some((-3.0, 7.0)), 1.0, 4, (-3.0, 7.5, vec![-2.5, 0.0, 2.5, 5.0, 7.5])),
            (zero, Some((0.0, 0.0)), 1.0, 2, (0.0, 1.0, vec![0.0, 0.5, 1.0])),
            (zero, None, 1.0, 2, (0.0, 1.0, vec![0.0, 0.5, 1.0])),
            (
                Scale::Zero(Some(100.0)),
                Some((3.0, 9.0)),
                1.0,
                2,
                (0.0, 100.0, vec![0.0, 50.0, 100.0]),
            ),
            // More than there can be is still seen.
            (Scale::Zero(Some(100.0)), Some((3.0, 104.0)), 1.0, 2, (0.0, 104.0, vec![0.0, 100.0])),
        ];
        for (scale, readings, unit, count, want) in table {
            assert_eq!(scale.range(readings, unit, count), want, "{scale:?} {readings:?}");
        }
        let around = |low, high| {
            let (from, to, _) = Scale::Around { least: 8.0, most: 100.0 }.range(Some((low, high)), 1.0, 2);
            (from, to)
        };
        assert_eq!(around(50.0, 52.0), (47.0, 55.0));
        assert_eq!(around(1.0, 2.0), (0.0, 8.0));
        assert_eq!(around(99.0, 99.0), (92.0, 100.0));
        assert_eq!(around(0.0, 100.0), (0.0, 100.0));
        // A sensor that is too hot or too cold is seen too.
        assert_eq!(around(108.0, 108.0), (92.0, 108.0));
        assert_eq!(around(-60.0, -58.0), (-63.0, -55.0));
        assert_eq!(around(-10.0, 108.0), (-10.0, 108.0));
    }
}
