//! How long the window's side waits for somebody else.

use std::time::Duration;

/// `limit` in the program. In this crate's own tests it is at least the shared hang guard: a test's machine can stand still for a minute, and
/// there a late answer is an answer; only one that never comes is a fault. A test of a limit gives its own to the function that waits.
pub(crate) fn at_most(limit: Duration) -> Duration {
    #[cfg(test)]
    let limit = limit.max(paddock_testkit::HANG_GUARD);
    limit
}
