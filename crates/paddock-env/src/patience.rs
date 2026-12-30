//! How long our programs go on with something that does not get on: one number, and the pauses between the tries.

use std::time::Duration;

/// Nothing gets on for this long: a program whose whole process tree does nothing is a hang (user decision 699), a server that sends no byte
/// is given up, and a try that can still work is not made again. The one number for all of them (`paddock_proc::STALL` is this one).
pub const STALL: Duration = Duration::from_secs(5 * 60);

/// The pauses between the tries of something that can pass by itself: `first`, then twice as long each time, together exactly [`STALL`].
///
/// They count the time that was waited, not the time that has passed: a slow machine gets as many tries as a fast one.
pub fn pauses(first: Duration) -> impl Iterator<Item = Duration> {
    pauses_within(first, STALL)
}

/// [`pauses`] that add up to `most` when that is less, for a caller with a limit of its own.
pub fn pauses_within(first: Duration, most: Duration) -> impl Iterator<Item = Duration> {
    let (mut next, mut left) = (first, most.min(STALL));
    std::iter::from_fn(move || {
        let pause = next.min(left);
        next = next.saturating_mul(2);
        left -= pause;
        (!pause.is_zero()).then_some(pause)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pauses_double_and_end_at_five_minutes() {
        let seconds: Vec<u64> = pauses(Duration::from_secs(1))
            .map(|p| p.as_secs())
            .collect();
        assert_eq!(seconds, [1, 2, 4, 8, 16, 32, 64, 128, 45]);
        let short = Duration::from_millis(5);
        assert_eq!(pauses(short).next(), Some(short));
        for first in [short, STALL, STALL * 3] {
            assert_eq!(pauses(first).sum::<Duration>(), STALL, "{first:?}");
        }
        assert_eq!(pauses(Duration::ZERO).next(), None, "never an endless loop");
        let own = |most| pauses_within(short, most).sum::<Duration>();
        assert_eq!((own(short * 20), own(Duration::MAX)), (short * 20, STALL));
    }
}
