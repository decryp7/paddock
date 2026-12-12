//! The clock port (user decision 358, 2026-12-10; ER-21, ER-12, ER-22): production code reads the time through a [`Clock`], never by
//! calling `Timestamp::now`, `Zoned::now`, `SystemTime::now` or `Instant::now` itself, so a test sets the time instead of meeting
//! whatever the real clock says (nightly 10023 ran a test at 21:08 UTC, inside the window the code under test refuses).
//!
//! This file is the one adapter for the real clock ([`SystemClock`]): a conformance check (to come, once the reads are migrated) finds a bare read of the clock anywhere
//! else, and its lines are the work list of the migration. A true use that no test needs to set (a hang detector, a log's elapsed time)
//! carries `// conformance: clock — <why>`. Tests use [`ManualClock`].

use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// What the time is now, wall and monotonic.
pub trait Clock: Send + Sync {
    /// The wall clock.
    fn system_time(&self) -> SystemTime;
    /// The monotonic clock, for deadlines and elapsed time.
    fn instant(&self) -> Instant;

    /// Whole seconds since the Unix epoch (0 before it).
    fn unix_secs(&self) -> u64 {
        self.system_time()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
    }

    /// The UTC minute of the day, 0 to 1439 (the quiet window of a nightly is asked in it).
    fn utc_minute_of_day(&self) -> u32 {
        u32::try_from(self.unix_secs() % 86_400 / 60).unwrap_or(0)
    }
}

/// The real clock: the only place that reads it.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl SystemClock {
    /// The wall clock. Inherent, so a call site needs no `use` of [`Clock`] (and a `cfg`-gated function leaves no unused import).
    pub fn system_time(&self) -> SystemTime {
        SystemTime::now()
    }

    /// The monotonic clock, inherent for the same reason.
    pub fn instant(&self) -> Instant {
        Instant::now()
    }
}

impl Clock for SystemClock {
    fn system_time(&self) -> SystemTime {
        SystemClock::system_time(self)
    }

    fn instant(&self) -> Instant {
        SystemClock::instant(self)
    }
}

/// A clock a test sets: it starts at a given Unix time and moves only when told to.
#[derive(Debug)]
pub struct ManualClock {
    base: Instant,
    state: Mutex<(u64, Duration)>,
}

impl ManualClock {
    /// A clock at `unix_secs` seconds since the epoch.
    pub fn at_unix(unix_secs: u64) -> ManualClock {
        ManualClock {
            base: SystemClock.instant(),
            state: Mutex::new((unix_secs, Duration::ZERO)),
        }
    }

    /// A clock at `hour:minute` UTC on 1970-01-01 (the day does not matter to a window of the day).
    pub fn at_utc(hour: u64, minute: u64) -> ManualClock {
        ManualClock::at_unix(hour * 3600 + minute * 60)
    }

    /// Moves both clocks forward.
    pub fn advance(&self, by: Duration) {
        if let Ok(mut s) = self.state.lock() {
            s.0 += by.as_secs();
            s.1 += by;
        }
    }
}

impl Clock for ManualClock {
    fn system_time(&self) -> SystemTime {
        let secs = self.state.lock().map_or(0, |s| s.0);
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn instant(&self) -> Instant {
        self.base + self.state.lock().map_or(Duration::ZERO, |s| s.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manual_clock_says_what_it_was_set_to_and_moves_only_when_told() {
        let c = ManualClock::at_utc(21, 8);
        assert_eq!(c.utc_minute_of_day(), 21 * 60 + 8);
        let (t0, i0) = (c.system_time(), c.instant());
        assert_eq!(
            (c.system_time(), c.instant()),
            (t0, i0),
            "it does not move by itself"
        );
        c.advance(Duration::from_secs(90));
        assert_eq!(c.utc_minute_of_day(), 21 * 60 + 9);
        assert_eq!(c.instant() - i0, Duration::from_secs(90));
    }

    #[test]
    fn the_utc_minute_wraps_at_midnight() {
        let c = ManualClock::at_utc(23, 59);
        c.advance(Duration::from_secs(60));
        assert_eq!(c.utc_minute_of_day(), 0);
    }

    #[test]
    fn the_system_clock_is_after_2020_and_a_dyn_clock() {
        let c: &dyn Clock = &SystemClock;
        assert!(c.unix_secs() > 1_577_836_800);
        assert!(c.utc_minute_of_day() < 1440);
    }
}
