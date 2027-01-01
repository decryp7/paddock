//! The one hang detector of every wait in a test (user decision 711; ER-12: a time limit is a hang detector, never a speed limit).
//!
//! It is defined here, below every crate's tests, so that a crate the test kit itself depends on (`paddock-jobs`) has the same value
//! as the rest; `paddock_testkit::HANG_GUARD` is this constant. No test has a wait clock of its own (conformance C71, "one wait
//! value"). The machine's settings reader is to give the value later (user decision 746); until then this constant is the value.
//!
//! One wait ends later, just before nextest ends the test: the one for another test that builds a git fixture
//! (`paddock_testkit::git_fixture`, `LONGEST_WAIT`). That work may be slow and still be right.

use std::time::Duration;

/// How long a wait in a test may go on before it is a hang. It only stops a wait that never ends; it judges no speed.
///
/// The value: 300 s. The slowest correct wait measured is CI run 10812, job 76232 (a loaded Windows runner, every test of the binary
/// about 52 s): a job's event came after more than 30 s, so a local 30 s bound failed a healthy test (docs/benchmarks.md, "The one wait
/// value"). 300 s is more than five times that whole test, and under half of nextest's 15-minute stop (`slow-timeout` 60 s x 15,
/// conformance C114), so two chained waits that both hang still fail with the wait's own message, not the runner's.
pub const HANG_GUARD: Duration = Duration::from_secs(300);
