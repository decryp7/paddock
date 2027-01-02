//! Stamps read as the family's logs and reports write them.

use jiff::Timestamp;
use paddock_jobs::stamp::{Precision, rfc3339, wall_timestamp};
use paddock_jobs::time::FakeClock;

fn at(secs: i64, nanos: i32) -> Timestamp {
    Timestamp::new(secs, nanos).unwrap()
}

#[test]
fn formats_match_the_text_chrono_wrote() {
    // 2026-10-20T09:00:00Z, with a nanosecond part that must be truncated, not rounded.
    let t = at(1_792_486_800, 123_456_789);
    assert_eq!(rfc3339(t, Precision::Secs), "2026-10-20T09:00:00Z");
    assert_eq!(rfc3339(t, Precision::Millis), "2026-10-20T09:00:00.123Z");
    assert_eq!(rfc3339(t, Precision::Micros), "2026-10-20T09:00:00.123456Z");
}

#[test]
fn a_whole_second_keeps_its_zero_digits() {
    let t = at(1_792_486_800, 0);
    assert_eq!(rfc3339(t, Precision::Millis), "2026-10-20T09:00:00.000Z");
    assert_eq!(rfc3339(t, Precision::Micros), "2026-10-20T09:00:00.000000Z");
}

#[test]
fn the_fake_clock_reads_back_as_a_timestamp() {
    let c = FakeClock::at_wall_ms(1_792_486_800_250);
    assert_eq!(
        rfc3339(wall_timestamp(&c), Precision::Millis),
        "2026-10-20T09:00:00.250Z"
    );
}
