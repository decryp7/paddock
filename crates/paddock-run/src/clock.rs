//! The clock port: wall time and sleeping. The real clock sleeps; the fake one advances instead, so waits take no time.

use std::sync::OnceLock;
#[cfg(any(test, feature = "test-support"))]
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Time and sleeping.
pub trait Clock: Send + Sync {
    /// The time since some moment, which only grows: for how long something took. Nobody can set it.
    fn passed(&self) -> Duration;
    /// The time of day, in microseconds since the Unix epoch: for when something was. It can be set, and jump.
    fn now_micros(&self) -> u64;
    /// Waits `d` (the fake clock advances by `d`).
    fn sleep(&self, d: Duration);
    /// Whole seconds since the Unix epoch.
    fn now_secs(&self) -> u64 {
        self.now_micros() / 1_000_000
    }
}

/// The system clock.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn passed(&self) -> Duration {
        static BEGUN: OnceLock<Instant> = OnceLock::new();
        BEGUN.get_or_init(Instant::now).elapsed()
    }
    fn now_micros(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX))
    }
    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// A clock that only moves when told to or when something sleeps.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug)]
pub struct FakeClock {
    of_day: AtomicU64,
    passed: AtomicU64,
}

#[cfg(any(test, feature = "test-support"))]
impl FakeClock {
    /// A fake clock at `secs` since the epoch.
    pub fn at_secs(secs: u64) -> FakeClock {
        FakeClock {
            of_day: AtomicU64::new(secs * 1_000_000),
            passed: AtomicU64::new(0),
        }
    }
    /// Sets the time of day, as the owner of a machine can.
    pub fn set_secs(&self, secs: u64) {
        self.of_day.store(secs * 1_000_000, Ordering::SeqCst);
    }
    /// Moves time forward.
    pub fn advance(&self, d: Duration) {
        let micros = u64::try_from(d.as_micros()).unwrap_or(0);
        self.of_day.fetch_add(micros, Ordering::SeqCst);
        self.passed.fetch_add(micros, Ordering::SeqCst);
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Clock for FakeClock {
    fn passed(&self) -> Duration {
        // clock: data — the fake's own time, which only the test moves
        Duration::from_micros(self.passed.load(Ordering::SeqCst))
    }
    fn now_micros(&self) -> u64 {
        self.of_day.load(Ordering::SeqCst)
    }
    fn sleep(&self, d: Duration) {
        self.advance(d);
    }
}
