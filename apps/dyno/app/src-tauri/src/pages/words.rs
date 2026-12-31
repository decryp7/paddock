//! How the pages write what the agent tells.

use crate::dto::ErrorCode;
use dyno_core::process::UnavailableReason;
use dyno_core::time::{Timestamp, DAY, HOUR, MINUTE};
use gpui::number::{Region, Thousand};
use jiff::tz::TimeZone;

/// What stands for a value that isn't there at all.
pub(crate) const NOTHING: &str = "–";

/// Of 100: "0.4 %", "12 %".
pub(crate) fn percent(value: f64, region: &Region) -> String {
    let tenths = (value * 10.0).round() / 10.0;
    let digits = usize::from(tenths.abs() < 10.0 && tenths.fract() != 0.0);
    format!("{}\u{a0}%", region.number(value, digits))
}

/// Bytes of memory: "1.2 GB".
pub(crate) fn memory(bytes: u64, region: &Region) -> String {
    region.size(bytes, Thousand::Memory)
}

/// Bytes in each second: "2.4 MB/s".
pub(crate) fn rate(bytes: f64, region: &Region) -> String {
    format!("{}/s", region.size(bytes.max(0.0) as u64, Thousand::Memory))
}

/// "1 process", "1,204 processes".
pub(crate) fn count(n: u64, one: &str, many: &str, region: &Region) -> String {
    format!("{}\u{a0}{}", region.number(n as f64, 0), if n == 1 { one } else { many })
}

/// "3.42 GHz".
pub(crate) fn frequency(mhz: u32, region: &Region) -> String {
    format!("{}\u{a0}GHz", region.number(f64::from(mhz) / 1000.0, 2))
}

/// How long ago something was: "just now", "5 minutes ago", "3 days ago".
pub(crate) fn ago(at: Timestamp, now: Timestamp) -> String {
    let past = now.since(at);
    let some = |each: i64, one: &str| {
        let n = past / each;
        format!("{n} {one}{} ago", if n == 1 { "" } else { "s" })
    };
    if past < MINUTE {
        // now: an age. Whoever draws it brings the time of that moment.
        "just now".into()
    } else if past < HOUR {
        some(MINUTE, "minute")
    } else if past < DAY {
        some(HOUR, "hour")
    } else {
        some(DAY, "day")
    }
}

/// The time of day, and the date when it was another day than `now`.
pub(crate) fn moment(at: Timestamp, now: Timestamp, zone: &TimeZone, region: &Region) -> String {
    let civil = |t: Timestamp| {
        // conformance: dropped-error — a time beyond all calendars has no date
        let at = jiff::Timestamp::from_millisecond(t.millis()).ok()?;
        Some(at.to_zoned(zone.clone()).datetime())
    };
    match (civil(at), civil(now)) {
        (Some(at), Some(now)) if at.date() == now.date() => region.time(at.time()),
        (Some(at), _) => region.date_time(at),
        (None, _) => NOTHING.into(),
    }
}

/// Two units at most: "3 min 20 s", "12 d 3 h".
pub(crate) fn duration(seconds: u64) -> String {
    let two = |a: u64, first: &str, b: u64, second: &str| match b {
        0 => format!("{a}\u{a0}{first}"),
        b => format!("{a}\u{a0}{first} {b}\u{a0}{second}"),
    };
    match seconds {
        0..60 => format!("{seconds}\u{a0}s"),
        60..3600 => two(seconds / 60, "min", seconds % 60, "s"),
        3600..86_400 => two(seconds / 3600, "h", seconds / 60 % 60, "min"),
        _ => two(seconds / 86_400, "d", seconds / 3600 % 24, "h"),
    }
}

/// A change: "+3", "−2", "±0".
pub(crate) fn signed(value: i64) -> String {
    match value {
        0 => "±0".into(),
        1.. => format!("+{value}"),
        _ => format!("−{}", value.unsigned_abs()),
    }
}

/// "a", "a and b", "a, b and c".
pub(crate) fn list(items: &[impl AsRef<str>]) -> String {
    let items: Vec<&str> = items.iter().map(AsRef::as_ref).collect();
    match items.as_slice() {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// Why a value of a process was not read.
pub(crate) fn why(reason: UnavailableReason) -> &'static str {
    match reason {
        UnavailableReason::NeedsAdmin => "Needs administrator rights to read",
        UnavailableReason::NotPermitted => "The system does not let Dyno read this process",
        UnavailableReason::NotSupported => "This system does not give Dyno this value",
        UnavailableReason::ResidentMemoryOnly => "Linux gives Dyno only resident memory for these",
    }
}

/// What to do about an error, below its message.
pub(crate) fn hint(code: ErrorCode) -> Option<&'static str> {
    match code {
        ErrorCode::AgentUnavailable => Some("The Dyno agent is not running. It starts again by itself. Try again in a moment."),
        ErrorCode::AccessDenied => Some("The system refused. This reading needs administrator rights."),
        ErrorCode::Timeout => Some("It took too long. Try again."),
        ErrorCode::Busy => Some("Dyno is busy with another task. Try again when it is done."),
        ErrorCode::Stale => Some("It was changed in another window. Try again."),
        ErrorCode::NotFound => Some("It is no longer there. The process may have ended."),
        ErrorCode::Unsupported | ErrorCode::BadRequest | ErrorCode::Internal | ErrorCode::NeedsConsent => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_as_the_region_writes_them() {
        let british = Region::new("en-GB").unwrap();
        let percents = [0.0, 0.04, 0.44, 3.0, 9.94, 9.96, 34.4, 100.0].map(|v| percent(v, &british).replace('\u{a0}', " "));
        assert_eq!(percents, ["0 %", "0 %", "0.4 %", "3 %", "9.9 %", "10 %", "34 %", "100 %"]);
        assert_eq!(rate(-1.0, &british), "0\u{a0}B/s");
        assert_eq!(count(1, "process", "processes", &british), "1\u{a0}process");
        assert_eq!(count(1204, "process", "processes", &british), "1,204\u{a0}processes");
        assert_eq!(frequency(3420, &british), "3.42\u{a0}GHz");
    }

    #[test]
    fn times_say_how_long_ago_and_when() {
        let now = Timestamp(100 * DAY + 10 * HOUR);
        let before = |past| ago(Timestamp(now.millis() - past), now);
        assert_eq!(
            [before(0), before(MINUTE), before(3 * HOUR), before(2 * DAY), before(-HOUR)],
            ["just now", "1 minute ago", "3 hours ago", "2 days ago", "just now"]
        );
        let british = Region::new("en-GB").unwrap();
        let when = |past| moment(Timestamp(now.millis() - past), now, &TimeZone::UTC, &british);
        assert_eq!(when(HOUR), "09:00");
        assert_eq!(when(DAY), "10 Apr 1970, 10:00");
        assert_eq!(moment(Timestamp(i64::MAX), now, &TimeZone::UTC, &british), NOTHING);
    }

    #[test]
    fn durations_changes_and_lists_are_short() {
        let durations = [7, 60, 200, 3600, 1_048_470].map(|s| duration(s).replace('\u{a0}', " "));
        assert_eq!(durations, ["7 s", "1 min", "3 min 20 s", "1 h", "12 d 3 h"]);
        assert_eq!([3, -7, 0].map(signed), ["+3", "−7", "±0"]);
        assert_eq!(
            [list(&["a"]), list(&["a", "b"]), list(&["a", "b", "c"])],
            ["a", "a and b", "a, b and c"]
        );
    }
}
