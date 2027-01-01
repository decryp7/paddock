//! How long a bar is. A bar always begins at a whole step since 1970, so a picture that is moved keeps its bars, and each count is exact.

use super::view::Span;

const SECOND: i64 = 1_000_000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// From a second on, each is a multiple of a step that the store keeps (1 s, 10 s, 1 min, 10 min, 1 h), or of 1 s.
const STEPS: [i64; 38] = [
    1,
    2,
    5,
    10,
    20,
    50,
    100,
    200,
    500,
    1_000,
    2_000,
    5_000,
    10_000,
    20_000,
    50_000,
    100_000,
    200_000,
    500_000,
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
    6 * HOUR,
    12 * HOUR,
    DAY,
    7 * DAY,
    30 * DAY,
    365 * DAY,
];

/// The bars that a tile holds: the piece in which counts are asked for and kept.
pub const TILE: i64 = 256;

/// The length of a bar, in microseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Step(i64);

impl Step {
    /// The shortest one that is this long. Above a year each is twice the one before.
    pub fn at_least(micros: f64) -> Self {
        let listed = STEPS.into_iter().find(|s| *s as f64 >= micros);
        let mut step = listed.unwrap_or(STEPS[STEPS.len() - 1]);
        while (step as f64) < micros && step < i64::MAX / (TILE * 8) {
            step *= 2;
        }
        Self(step)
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
            (500.0, 1000.0, 50),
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
    fn bars_and_tiles_begin_at_whole_steps_also_before_1970() {
        let step = Step::at_least(1e6);
        assert_eq!(step.bar(-1), Span::new(-SECOND, 0));
        assert_eq!(step.bar(SECOND), Span::new(SECOND, 2 * SECOND));
        assert_eq!(step.tiles(Span::new(-1, 1)), -1..1);
        assert_eq!(step.tiles(Span::new(0, 256 * SECOND)), 0..1);
        assert_eq!(step.tile(-1), Span::new(-256 * SECOND, 0));
    }

    #[test]
    fn the_longest_time_still_has_a_step() {
        let all = Span::new(i64::MIN, i64::MAX);
        let step = Step::for_picture(all.long() as f64, 1000.0, 50, 50_000);
        assert!(step.tiles(all).count() <= 6, "{step:?}");
    }
}
