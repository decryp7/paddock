//! Timestamps of the Gitea API (`2026-11-10T17:49:12+08:00`) and the calendar, without a date crate.

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

use crate::rfc3339::parse_ms;

/// A timestamp of the API as milliseconds, `None` for a missing one or Gitea's zero time (`1970-01-01T08:00:00+08:00`, `0001-...`).
pub fn ts(s: &str) -> Option<f64> {
    if s.is_empty() || s.starts_with("1970") || s.starts_with("0001") {
        None
    } else {
        parse_ms(s)
    }
}

/// `YYYY-MM-DD` (UTC) of a Unix time in seconds.
pub fn date_of(secs: i64) -> String {
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// The clock: seconds since the epoch.
pub fn now_secs() -> i64 {
    i64::try_from(paddock_env::clock::Clock::unix_secs(&paddock_env::clock::SystemClock)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gitea_zero_times_are_no_time() {
        assert_eq!(ts("1970-01-01T08:00:00+08:00"), None);
        assert_eq!(ts("0001-01-01T00:00:00Z"), None);
        assert_eq!(ts(""), None);
        assert_eq!(ts("2026-11-10T00:00:00Z"), Some(1_794_268_800_000.0));
    }

    #[test]
    fn the_calendar_date_is_utc() {
        assert_eq!(date_of(1_794_268_800), "2026-11-10");
        assert_eq!(date_of(1_794_268_799), "2026-11-09");
        assert_eq!(date_of(0), "1970-01-01");
        assert_eq!(date_of(1_709_164_800), "2024-02-29");
    }
}
