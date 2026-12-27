//! `not_measured`: a test that could not look says so, and a gate never counts the run as a pass (ER-33).
//!
//! nextest has no "not measured" state, so a test that returns early with a `NOT MEASURED` line passes (a test that fell to that path under
//! nextest was noticed only by its run time, 0.03 s instead of 1.4 s). Such a test calls [`not_measured!`] instead:
//!
//! ```ignore
//! let Some(browser) = pinned_browser() else {
//!     paddock_testkit::not_measured!("no pinned test browser was found", "install it with conformance/ci/install-test-browser.mjs");
//! };
//! ```
//!
//! The call prints the line and, when a gate named a file in [`paddock_env::not_measured::VAR`], appends a record to it (the test, its
//! package, the reason and the next step). The push gate's host-test rows and `ci test-cache run` read it after nextest ends and report
//! the row `not measured: <n> tests (<names>)`; the test cache stores no pass for the package. With the variable unset (a plain
//! `cargo nextest run`) the call only prints.

use paddock_env::not_measured::{GROUP_VAR, Record, append, path_from_env};
use std::path::Path;

/// The next step a record names when the caller gives none.
pub const DEFAULT_NEXT: &str =
    "make the test's precondition true (it is named above) and run the test again";

/// The line a test prints for a record.
#[must_use]
pub fn line(r: &Record) -> String {
    format!(
        "NOT MEASURED: {} ({}): {}. Next step: {}",
        r.test, r.package, r.reason, r.next
    )
}

/// The name of the running test, as its thread is named by the test harness (`module::test`); a thread with no name is `unnamed test`.
fn current_test() -> String {
    std::thread::current()
        .name()
        .filter(|n| *n != "main")
        .unwrap_or("unnamed test")
        .to_string()
}

/// Records and prints that the running test, of Cargo package `package`, could not measure. The one writer: [`not_measured!`] calls it
/// with the caller's package. `file` is where the record goes (`None`: only print).
///
/// # Panics
/// A gate named `file` and the record cannot be written to it: nextest would count the test as passed and the gate would not know better, so
/// the test fails.
pub fn record_to(file: Option<&Path>, package: &str, reason: &str, next: &str) {
    let r = Record {
        test: current_test(),
        package: package.to_string(),
        reason: reason.to_string(),
        next: next.to_string(),
        group: std::env::var(GROUP_VAR).unwrap_or_default(),
    };
    println!("{}", line(&r));
    if let Some(path) = file
        && let Err(e) = append(path, &r)
    {
        panic!(
            "this test could not look, and the file that the gate reads could not be written: {}: {e}. Next step: look at the rights and the \
             free space there, then run the test again",
            path.display()
        );
    }
}

/// [`record_to`] with the file the gate named in the environment. Use [`not_measured!`], which also returns from the test.
pub fn record(package: &str, reason: &str, next: &str) {
    record_to(path_from_env().as_deref(), package, reason, next);
}

/// A test that could not measure: records it ([`record`]) and returns from the test at once, so no assertion after it runs on nothing.
/// `not_measured!(reason)` or `not_measured!(reason, next_step)`. The package is the caller's `CARGO_PKG_NAME`.
#[macro_export]
macro_rules! not_measured {
    ($reason:expr) => {{
        $crate::not_measured::record(
            env!("CARGO_PKG_NAME"),
            $reason,
            $crate::not_measured::DEFAULT_NEXT,
        );
        return;
    }};
    ($reason:expr, $next:expr) => {{
        $crate::not_measured::record(env!("CARGO_PKG_NAME"), $reason, $next);
        return;
    }};
}
