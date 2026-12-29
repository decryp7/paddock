//! Starting a program that something still holds open for writing (a child forked in the middle of its write, CI run 8174's
//! class): every start of this crate retries `ETXTBSY` for a bounded time instead of reporting a crash. Linux only: macOS lets
//! such a file run, which the precondition below would show.
#![cfg(target_os = "linux")]

use paddock_env::text_busy::{before_pause_for, is_text_busy, retries_for};
use paddock_proc::{Limits, Supervised, run_bounded};
use std::fs::OpenOptions;
use std::path::PathBuf;
use std::process::Stdio;

/// A copy of `echo` of its own (a program the kernel maps, not a script), and a write handle on it that is let go when the first start has
/// failed: the release is a hook of the retry itself ([`paddock_env::text_busy::before_pause_for`]), so it happens before the next try and
/// no thread races the pause.
fn held_program() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prog");
    std::fs::copy("/bin/echo", &path).unwrap();
    let f = OpenOptions::new().write(true).open(&path).unwrap();
    // The precondition (ER-33): while the handle is held, a plain start really fails with ETXTBSY.
    let raw = paddock_proc::command(&path).stdin(Stdio::null()).spawn();
    assert!(
        raw.as_ref().is_err_and(is_text_busy),
        "the held write handle must make a plain start fail with ETXTBSY, got {raw:?}"
    );
    // The label `spawn_retrying` logs for this program: only a retry of this very start lets the handle go.
    let label = format!("start {}", path.display());
    before_pause_for(&label, move || drop(f));
    (dir, path)
}

#[test]
fn a_bounded_run_of_a_program_held_open_for_writing_starts_after_the_retry() {
    let (_dir, path) = held_program();
    let mut cmd = paddock_proc::command(&path);
    cmd.arg("started");
    let out = run_bounded(cmd, Limits::new(paddock_testkit::HANG_GUARD)).unwrap();
    assert!(out.success(), "{out:?}");
    assert_eq!(out.stdout().text().unwrap().trim(), "started");
    assert!(
        retries_for(&format!("start {}", path.display())) >= 1,
        "the start was refused and tried again"
    );
}

/// The run's own limit holds for the tries too: 5, 10, 20, 40 and 25 ms, and not five minutes.
#[test]
fn a_run_with_a_limit_gives_up_a_busy_program_at_that_limit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prog");
    std::fs::copy("/bin/echo", &path).unwrap();
    let held = OpenOptions::new().write(true).open(&path).unwrap();
    // clock: expires — the program stays busy, because the handle is held to the end
    let limits = Limits::new(std::time::Duration::from_millis(100));
    let ran = run_bounded(paddock_proc::command(&path), limits);
    drop(held);
    assert!(
        matches!(&ran, Err(paddock_proc::RunError::Spawn(_, e)) if is_text_busy(e)),
        "{ran:?}"
    );
    assert_eq!(retries_for(&format!("start {}", path.display())), 5);
}

#[test]
fn a_supervised_child_held_open_for_writing_starts_after_the_retry() {
    let (_dir, path) = held_program();
    let mut child = Supervised::spawn(paddock_proc::command(&path)).unwrap();
    child.wait();
}
