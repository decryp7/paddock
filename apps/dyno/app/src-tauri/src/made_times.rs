//! Times for made-up things that a page groups or names by the day. Only test builds have it.
//!
//! "Three minutes before now" is yesterday when a test runs right after midnight. The page then shows another day heading, and every row
//! below it stands somewhere else (run 15061 began at 00:01). So these times count from a moment that has the same day some minutes back.

use dyno_core::time::{Timestamp, DAY, MINUTE};
use jiff::tz::TimeZone;
use jiff::{ToSpan as _, Zoned};
use std::sync::LazyLock;

/// So far back it is the same day.
const SAME_DAY: i64 = 5 * MINUTE;

/// The moment that the times count from. It is asked once, so that all the times of a test fit together.
static FROM: LazyLock<Zoned> = LazyLock::new(|| count_from(&jiff::Timestamp::now().to_zoned(TimeZone::system())));

/// The time so long ago: some whole days, and less than five minutes more. The minutes stay in their day, and a day is one of the
/// calendar, also when the clocks change.
pub(crate) fn ago(past: i64) -> Timestamp {
    back_from(&FROM, past)
}

/// Now, or the last moment of yesterday while today is too young.
fn count_from(now: &Zoned) -> Zoned {
    let today = now.start_of_day().unwrap();
    if now.timestamp().as_millisecond() - today.timestamp().as_millisecond() >= SAME_DAY {
        now.clone()
    } else {
        today.checked_sub(1.millisecond()).unwrap()
    }
}

fn back_from(from: &Zoned, past: i64) -> Timestamp {
    let (days, more) = (past.div_euclid(DAY), past.rem_euclid(DAY));
    assert!(more < SAME_DAY, "nobody knows on which day {past} ms ago was");
    let day = from.checked_sub(days.days()).unwrap();
    Timestamp(day.timestamp().as_millisecond() - more)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_minutes_before_now_are_of_one_day_also_right_after_midnight() {
        let days = |now: &str, past: &[i64]| -> Vec<String> {
            let from = count_from(&now.parse().unwrap());
            let day = |past: &i64| {
                let at = jiff::Timestamp::from_millisecond(back_from(&from, *past).millis()).unwrap();
                at.to_zoned(from.time_zone().clone()).date().to_string()
            };
            past.iter().map(day).collect()
        };
        let minutes = [0, MINUTE, 4 * MINUTE];
        for (now, day) in [
            // The first minutes of a day, a month and a year.
            ("2027-01-01T00:00:00+08:00[Asia/Singapore]", "2026-12-31"),
            ("2027-01-01T00:01:04+08:00[Asia/Singapore]", "2026-12-31"),
            ("2027-01-01T00:04:59+08:00[Asia/Singapore]", "2026-12-31"),
            ("2027-01-01T00:05:00+08:00[Asia/Singapore]", "2027-01-01"),
            ("2027-01-01T23:59:59+08:00[Asia/Singapore]", "2027-01-01"),
            // The days on which the clocks change.
            ("2026-03-29T00:01:00+01:00[Europe/Berlin]", "2026-03-28"),
            ("2026-03-29T03:01:00+02:00[Europe/Berlin]", "2026-03-29"),
            ("2026-10-25T02:01:00+01:00[Europe/Berlin]", "2026-10-25"),
            // Here this day begins at 01:00.
            ("2026-09-06T01:01:00-03:00[America/Santiago]", "2026-09-05"),
        ] {
            assert_eq!(days(now, &minutes), [day; 3], "{now}");
        }
        // Three times 24 hours back it is still the 26th.
        let monday = "2026-03-30T00:06:00+02:00[Europe/Berlin]";
        assert_eq!(days(monday, &[DAY, 2 * DAY, 3 * DAY]), ["2026-03-29", "2026-03-28", "2026-03-27"]);
    }
}
