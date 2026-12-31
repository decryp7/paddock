//! How long somebody may wait for the agent.

use std::time::Duration;

/// `limit` in the program: nobody waits longer for a folder, a counter or an answer that may never come. A build for tests has the shared
/// hang guard instead, because there the limit would only measure how busy the machine is. Run 14611 on Windows: "That folder did not answer
/// in time" for a folder of the test's own. A test of a limit gives its own limit to the function that waits.
pub(crate) fn at_most(limit: Duration) -> Duration {
    if cfg!(any(test, feature = "test-support")) && !dyno_core::red::old() {
        paddock_env::hang_guard::HANG_GUARD
    } else {
        limit
    }
}
