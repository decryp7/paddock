//! The real clock is read without importing the `Clock` trait (user decision 358): `SystemClock.system_time()` and `SystemClock.instant()`
//! are inherent, so a call site needs no `use` and a `cfg`-gated function never leaves an unused import behind.

use paddock_env::clock::SystemClock;
use std::time::{Duration, SystemTime};

#[test]
fn the_system_clock_is_read_without_the_trait_in_scope() {
    let wall = SystemClock.system_time();
    let began = SystemClock.instant();
    assert!(
        wall.duration_since(SystemTime::UNIX_EPOCH)
            .is_ok_and(|d| d > Duration::from_secs(1_577_836_800))
    );
    assert!(
        SystemClock.instant() >= began,
        "the monotonic clock does not go back"
    );
}
