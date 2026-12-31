//! A planned time of day: when it comes next, and whether it may still be acted on. The scheduled wakes and the timed actions share it.
//! Nothing is caught up: what came too late is missed.

use crate::time::{starts_of, to_local, LocalZone, Timestamp, DAY, MINUTE};
use serde::{Deserialize, Serialize};

/// How late a planned time may still be acted on (the agent was busy or just started): ten minutes. Later than that it is missed.
pub const GRACE_MS: i64 = 10 * MINUTE;

/// On which local days a planned time comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Days {
    /// Each day.
    Every,
    /// Bit 0 Monday to bit 6 Sunday.
    Of(u8),
}

impl Days {
    fn has(self, epoch_day: i64) -> bool {
        match self {
            Days::Every => true,
            // 1970-01-01 was a Thursday.
            Days::Of(mask) => mask & (1 << (epoch_day + 3).rem_euclid(7)) != 0,
        }
    }
}

/// The first time after `after` at which the local clock shows `minute`. When the clocks go forward over it, it is the moment they do; when
/// they go back over it, it is the first of the two. `None`: there is no such day.
pub fn next_time(minute: u16, days: Days, after: Timestamp, zone: &dyn LocalZone) -> Option<Timestamp> {
    // The day before too: the clocks can go back over midnight.
    let today = to_local(after, zone).div_euclid(DAY);
    (today - 1..today + 9)
        .filter(|day| days.has(*day))
        .filter_map(|day| starts_of(day * DAY + i64::from(minute) * MINUTE, zone).first().copied())
        .find(|at| *at > after)
}

/// Whether the clock of this zone still shows `minute` at the planned time `at`, and it is no further away than the time after the next.
/// Otherwise the zone was changed since it was planned, or the clock was set back by days.
pub fn still_stands(at: Timestamp, minute: u16, days: Days, now: Timestamp, zone: &dyn LocalZone) -> bool {
    let next = next_time(minute, days, now, zone);
    let far = next
        .and_then(|next| next_time(minute, days, next, zone))
        .is_some_and(|second| at > second);
    !far && next_time(minute, days, at.minus(1), zone) == Some(at)
}

/// Whether what is planned for a time happens now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Due {
    /// Its time has not come, or it has none.
    NotYet,
    /// Its time came, and it is not too late.
    Now,
    /// Its time passed more than [`GRACE_MS`] ago. It is not caught up.
    Missed,
}

/// Whether what is planned for `next_at` happens at `now`.
pub fn due(next_at: Option<Timestamp>, now: Timestamp) -> Due {
    match next_at {
        Some(at) if now.since(at) > GRACE_MS => Due::Missed,
        Some(at) if now >= at => Due::Now,
        _ => Due::NotYet,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_weekday_of_a_day_counts_from_monday() {
        // 1970-01-01 was a Thursday.
        for (day, bit) in [(0, 3), (4, 0), (-3, 0), (3, 6)] {
            assert!(Days::Of(1 << bit).has(day), "{day}");
            assert!(!Days::Of(!(1 << bit)).has(day), "{day}");
            assert!(Days::Every.has(day));
        }
    }
}
