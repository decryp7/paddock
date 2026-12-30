//! Starting a program that was written a moment ago: the `ETXTBSY` ("text file busy") retry.
//!
//! Linux (and the BSDs) refuse to execute a file that is open for writing, and to open for writing a file that is being
//! executed. Two things make that refusal outlive the program that caused it:
//!
//! - **A leaked write descriptor.** A thread that opens a file, writes a program into it and closes it can still lose to a
//!   concurrent `fork` in another thread: the child holds a copy of the write descriptor (even with `O_CLOEXEC`, which only acts
//!   at the child's `exec`) until it execs, so an `exec` of the new file in between fails with `ETXTBSY`. The kernel gives no
//!   way to wait for the child (Go issue 22315, Linux `__fput` thread of August 2025; Austin Group bug 1318 asks for
//!   `O_CLOFORK`).
//! - **A program that just ended.** The kernel lets go of the executed file when the dead process's address space is torn
//!   down, which can happen a moment after `wait` returned, so reopening the file for writing right away can fail too (CI run
//!   8174, `a_program_changed_after_install...`: no process holds the file in `/proc` when it fails).
//!
//! Neither has a condition to wait on, so established projects retry that one error for a bounded time: Go's `os/exec` and
//! `cmd/go` tests and its script runner (golang/go 22220, 56811, 62221: three attempts, 100 + 200 + 400 ms),
//! and the Go tool when it starts a binary it just built. [`retry`] is that, for the Paddock programs: it retries only
//! `ETXTBSY` (any other error returns at once), with a doubling pause, until the pauses add up to [`crate::patience::STALL`] (16
//! retries), counts and logs each retry, and returns the last error then. It never hides a product defect: a file that stays busy
//! (a program that really runs) fails after that time with the same error.
//!
//! Measured (ER-12; Linux container, 4 CPU spinners, 2026-11-16): the write of a program right after its process was killed and
//! reaped needed one retry in 300 of 300 runs, and that one is the retry the test forces by writing while the program still
//! runs; none needed a second. The bound was 1.3 s until December 2026. A child that is not started yet on a full machine can hold the
//! file for longer, and that says nothing about the program, so the bound is now the one after which nothing of ours goes on.

use std::io;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// The pause before the first retry; it doubles each time.
pub const FIRST_PAUSE: Duration = Duration::from_millis(5);

static RETRIES: AtomicU64 = AtomicU64::new(0);
static BY_LABEL: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());

/// What a test runs once, in the retry named by its label, after the failed try is counted and before the pause: the event "the first
/// try failed" as a call, so a test releases what held the file (a write handle) before the next try with no thread racing the pause.
type Hook = Box<dyn FnOnce() + Send>;
static BEFORE_PAUSE: Mutex<Vec<(String, Hook)>> = Mutex::new(Vec::new());

/// Test seam: runs `hook` once, in the retry named `what`, right after its first failed try is counted and before the pause. A start that
/// is never refused never runs it. The table is empty in a program that registers nothing; one lock per retry is the only cost.
#[doc(hidden)]
pub fn before_pause_for(what: &str, hook: impl FnOnce() + Send + 'static) {
    BEFORE_PAUSE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .push((what.to_string(), Box::new(hook)));
}

/// Whether `error` is `ETXTBSY`: the file is being executed (or held open for writing by a child that has not exec'd yet).
pub fn is_text_busy(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::ExecutableFileBusy
}

/// How many retries this process has made so far, all operations together (a test that waits for its own retry uses
/// [`retries_for`]).
pub fn retries_so_far() -> u64 {
    RETRIES.load(Ordering::SeqCst)
}

/// How many retries were made for an operation named exactly `what` (the label [`retry`] logs): a test waits on its own label,
/// so another test's retry cannot stand in for it.
pub fn retries_for(what: &str) -> u64 {
    let by = BY_LABEL.lock().unwrap_or_else(|p| p.into_inner());
    by.iter().find(|(w, _)| w == what).map_or(0, |(_, n)| *n)
}

/// Runs `op`, again after a pause while it fails with `ETXTBSY` (see the module text), for five minutes of pauses at most.
/// `what` names the operation in the log line of each retry.
///
/// # Errors
/// The first error that is not `ETXTBSY`, or the last `ETXTBSY` when the bound is reached.
pub fn retry<T>(what: &str, op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    retry_within(what, crate::patience::STALL, op)
}

/// [`retry`] for a caller with a limit of its own: the pauses add up to `most` when that is less than five minutes.
///
/// # Errors
/// As [`retry`].
pub fn retry_within<T>(
    what: &str,
    most: Duration,
    op: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    retry_pausing(what, most, op, &mut |pause| std::thread::sleep(pause))
}

/// [`retry_within`] with the pause given (a test's own does not wait).
fn retry_pausing<T>(
    what: &str,
    most: Duration,
    mut op: impl FnMut() -> io::Result<T>,
    sleep: &mut dyn FnMut(Duration),
) -> io::Result<T> {
    for (n, pause) in (1..).zip(crate::patience::pauses_within(FIRST_PAUSE, most)) {
        match op() {
            Err(e) if is_text_busy(&e) => {
                RETRIES.fetch_add(1, Ordering::SeqCst);
                {
                    let mut by = BY_LABEL.lock().unwrap_or_else(|p| p.into_inner());
                    match by.iter_mut().find(|(w, _)| w == what) {
                        Some((_, n)) => *n += 1,
                        None => by.push((what.to_string(), 1)),
                    }
                }
                log::warn!(
                    "{what}: text file busy ({e}); a program was written or ended a moment ago, trying again in {pause:?} (retry {n})"
                );
                let hook = {
                    let mut hooks = BEFORE_PAUSE.lock().unwrap_or_else(|p| p.into_inner());
                    hooks
                        .iter()
                        .position(|(w, _)| w == what)
                        .map(|i| hooks.remove(i).1)
                };
                if let Some(hook) = hook {
                    hook();
                }
                sleep(pause);
            }
            other => return other,
        }
    }
    op()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_stays_busy_fails_after_five_minutes_of_pauses_with_the_same_error() {
        let (mut calls, mut slept) = (0, Vec::new());
        let got: io::Result<()> = retry_pausing(
            "stays-busy",
            crate::patience::STALL,
            || {
                calls += 1;
                Err(io::Error::from(io::ErrorKind::ExecutableFileBusy))
            },
            &mut |p| slept.push(p),
        );
        assert!(is_text_busy(&got.unwrap_err()));
        assert_eq!((calls, slept.len(), slept[0]), (17, 16, FIRST_PAUSE));
        assert_eq!(slept.iter().sum::<Duration>(), crate::patience::STALL);
    }
}
