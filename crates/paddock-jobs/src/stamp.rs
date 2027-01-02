//! RFC 3339 UTC stamps with a fixed number of fractional digits, the one formatter of the family's logs, reports and
//! trails (it replaces chrono's `to_rfc3339_opts(.., true)`; the text is byte-identical: always `Z`, always the same
//! number of digits, truncated and never rounded).

use crate::time::Clock;
use jiff::Timestamp;

/// How many fractional-second digits a stamp carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Precision {
    /// `2026-10-20T09:00:00Z`.
    Secs,
    /// `2026-10-20T09:00:00.123Z`.
    Millis,
    /// `2026-10-20T09:00:00.123456Z`.
    Micros,
}

impl Precision {
    fn format(self) -> &'static str {
        match self {
            Precision::Secs => "%Y-%m-%dT%H:%M:%SZ",
            Precision::Millis => "%Y-%m-%dT%H:%M:%S.%3fZ",
            Precision::Micros => "%Y-%m-%dT%H:%M:%S.%6fZ",
        }
    }
}

/// Formats `ts` as RFC 3339 in UTC with the given precision.
pub fn rfc3339(ts: Timestamp, precision: Precision) -> String {
    ts.strftime(precision.format()).to_string()
}

/// The calendar time of `clock` as a [`Timestamp`] (a reading outside jiff's range saturates to its bounds).
pub fn wall_timestamp(clock: &dyn Clock) -> Timestamp {
    Timestamp::try_from(clock.wall()).unwrap_or_else(|_| {
        if clock.wall_ms() < 0 {
            Timestamp::MIN
        } else {
            Timestamp::MAX
        }
    })
}
