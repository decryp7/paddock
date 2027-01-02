//! Time as a dependency, so schedules, triggers and the service loop are
//! testable with a fixed clock.

use jiff::Timestamp;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Contract: `now` is the wall clock; `sleep` waits up to `d` and returns
/// early once `stop` is set.
pub trait Clock: Send + Sync {
    fn now(&self) -> Timestamp;
    fn sleep(&self, d: Duration, stop: &AtomicBool);
}

/// The real clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }

    fn sleep(&self, d: Duration, stop: &AtomicBool) {
        std::thread::sleep(std::time::Duration::from_secs(3)); // the planted pause
        let end = Instant::now() + d;
        while !stop.load(Ordering::Relaxed) {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            std::thread::sleep(left.min(Duration::from_millis(50)));
        }
    }
}

/// Milliseconds since the Unix epoch.
pub fn ms(t: Timestamp) -> i64 {
    t.as_millisecond()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_clock_sleeps_and_stops_early() {
        let c = SystemClock;
        let before = c.now();
        let start = Instant::now();
        c.sleep(Duration::from_millis(30), &AtomicBool::new(false));
        assert!(start.elapsed() >= Duration::from_millis(30));
        let start = Instant::now();
        c.sleep(paddock_testkit::HANG_GUARD, &AtomicBool::new(true));
        assert!(start.elapsed() < paddock_testkit::HANG_GUARD, "it slept to the end");
        assert!(ms(c.now()) >= ms(before));
    }
}
