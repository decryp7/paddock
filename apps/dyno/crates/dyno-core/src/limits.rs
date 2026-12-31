//! How long one part of Dyno waits for another, or for the system.

use std::time::Duration;

/// `limit` in the program: nobody waits longer for a folder, a counter or an answer that may never come. A build for tests has at least the
/// shared hang guard, because there a short limit would only measure how busy the machine is: a late answer is an answer, and only one that
/// never comes is a fault. Run 14611 on Windows: "That folder did not answer in time" for a folder of the test's own. A test of a limit gives
/// its own limit to the function that waits.
pub fn at_most(limit: Duration) -> Duration {
    chosen(limit, cfg!(any(test, feature = "test-support")))
}

fn chosen(limit: Duration, for_tests: bool) -> Duration {
    if for_tests && !crate::red::old() {
        limit.max(paddock_env::hang_guard::HANG_GUARD)
    } else {
        limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_keeps_its_limit_and_a_test_waits_for_what_is_late() {
        let (short, long) = (Duration::from_secs(10), Duration::from_secs(3600));
        assert_eq!([chosen(short, false), chosen(long, false)], [short, long]);
        assert_eq!([chosen(short, true), chosen(long, true)], [Duration::from_secs(300), long]);
        assert_eq!(at_most(short), chosen(short, true));
    }
}
