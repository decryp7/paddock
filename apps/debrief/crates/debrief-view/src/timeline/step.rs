//! How long a bar is. A bar always begins at a whole step since 1970, so a picture that is moved keeps its bars, and each count is exact.

use super::view::Span;

const MILLI: i64 = 1_000;
const SECOND: i64 = 1_000 * MILLI;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// The steps of the store (`debrief_core::ports::timeline::Step::ALL`). From a second on, each is a multiple of one for which it keeps counts (1 s, 10 s, 1 min, 10 min, 1 h).
const STEPS: [i64; 38] = [
    MILLI,
    2 * MILLI,
    5 * MILLI,
    10 * MILLI,
    20 * MILLI,
    50 * MILLI,
    100 * MILLI,
    200 * MILLI,
    500 * MILLI,
    SECOND,
    2 * SECOND,
    5 * SECOND,
    10 * SECOND,
    20 * SECOND,
    30 * SECOND,
    MINUTE,
    2 * MINUTE,
    5 * MINUTE,
    10 * MINUTE,
    20 * MINUTE,
    30 * MINUTE,
    HOUR,
    2 * HOUR,
    3 * HOUR,
    6 * HOUR,
    12 * HOUR,
    DAY,
    2 * DAY,
    5 * DAY,
    10 * DAY,
    20 * DAY,
    50 * DAY,
    100 * DAY,
    200 * DAY,
    500 * DAY,
    1_000 * DAY,
    2_000 * DAY,
    5_000 * DAY,
];

/// The bars that a tile holds: the piece in which counts are asked for and kept.
pub const TILE: i64 = 256;

/// The length of a bar, in microseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Step(i64);

impl Step {
    /// The shortest one that is this long, or the longest that there is.
    pub fn at_least(micros: f64) -> Self {
        let listed = STEPS.into_iter().find(|s| *s as f64 >= micros);
        Self(listed.unwrap_or(STEPS[STEPS.len() - 1]))
    }

    /// The one for a picture `width` points wide that shows `len` microseconds in so many lanes: at least a point for each bar, and never more
    /// than `most` bars in all.
    pub fn for_picture(len: f64, width: f32, lanes: usize, most: usize) -> Self {
        let bars = (most / lanes.max(1)).max(2) as f64;
        // A step that begins before the picture and one that ends after it are seen too.
        Self::at_least(len / f64::from(width.max(1.0)).min(bars - 1.0))
    }

    /// How long it is.
    pub fn micros(self) -> i64 {
        self.0
    }

    /// The bar that holds a time.
    pub fn bar(self, at: i64) -> Span {
        let from = at.div_euclid(self.0) * self.0;
        Span::new(from, from + self.0)
    }

    /// The tiles that hold a time.
    pub fn tiles(self, span: Span) -> std::ops::Range<i64> {
        let long = self.0 * TILE;
        span.from().div_euclid(long)..(span.to() - 1).div_euclid(long) + 1
    }

    /// The time of a tile.
    pub fn tile(self, tile: i64) -> Span {
        let long = self.0 * TILE;
        Span::new(tile.saturating_mul(long), tile.saturating_add(1).saturating_mul(long))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_is_at_least_a_point_wide_and_there_are_never_too_many() {
        for (len, width, lanes) in [
            (1e6, 1000.0, 50),
            (1e9, 1000.0, 50),
            (6e11, 1800.0, 50),
            (6e11, 3000.0, 120),
            (3e15, 300.0, 5),
        ] {
            let step = Step::for_picture(len, width, lanes, 50_000);
            let bars = len / step.micros() as f64;
            assert!(bars <= f64::from(width), "{len} {width}: {bars}");
            assert!((bars + 1.0) * lanes as f64 <= 50_000.0, "{len} {width} {lanes}: {bars}");
            assert!(
                bars * 10.0 > f64::from(width).min(50_000.0 / lanes as f64),
                "{len} {width} {lanes}: only {bars}"
            );
        }
    }

    #[test]
    fn a_step_from_a_second_on_can_be_added_up_from_one_that_the_store_keeps() {
        let kept = [SECOND, 10 * SECOND, MINUTE, 10 * MINUTE, HOUR];
        for step in STEPS.into_iter().filter(|s| *s >= SECOND) {
            assert!(kept.iter().any(|k| step % k == 0 && step / k < 60) || step >= DAY, "{step}");
        }
        assert!(STEPS.windows(2).all(|two| two[0] < two[1]));
    }

    #[test]
    fn every_step_is_one_that_the_store_has() {
        let years = Span::new(-62_135_596_800 * SECOND, 253_402_300_800 * SECOND);
        let longest = 5_000 * DAY;
        for (micros, want) in [
            (0.0, MILLI),
            ((50 * DAY) as f64, 50 * DAY),
            ((50 * DAY) as f64 + 1.0, 100 * DAY),
            ((2_000 * DAY) as f64 + 1.0, longest),
            (f64::MAX, longest),
        ] {
            assert_eq!(Step::at_least(micros).micros(), want, "{micros}");
        }
        // Programs write the year 1 for "no time", so a log can go from there to the year 9999.
        assert_eq!(Step(longest).tiles(years).count(), 4);
    }

    #[test]
    fn bars_and_tiles_begin_at_whole_steps_also_before_1970() {
        let step = Step::at_least(1e6);
        assert_eq!(step.bar(-1), Span::new(-SECOND, 0));
        assert_eq!(step.bar(SECOND), Span::new(SECOND, 2 * SECOND));
        assert_eq!(step.tiles(Span::new(-1, 1)), -1..1);
        assert_eq!(step.tiles(Span::new(0, 256 * SECOND)), 0..1);
        assert_eq!(step.tile(-1), Span::new(-256 * SECOND, 0));
    }

    #[test]
    fn a_log_with_a_damaged_time_still_has_few_tiles() {
        let all = Span::new(i64::MIN, i64::MAX);
        let step = Step::for_picture(all.long() as f64, 1000.0, 50, 50_000);
        assert_eq!(step.tiles(all).count(), 42, "{step:?}");
    }
}
