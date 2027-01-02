//! `load_manifests` against plugins binaries that misbehave: one that stands still is ended, one that
//! writes past the cap is stopped there, one that crashes or prints garbage is reported. How fast it returns on an exit is
//! the start-up benchmark's job (apps/debrief/docs/performance.md, 2026-11-15), not a test's.

use debrief_plugin_host::builtins::{load_manifests, load_manifests_within};
use paddock_proc::Limits;
use std::path::{Path, PathBuf};
use std::time::Duration;

const FAKE: &str = env!("CARGO_BIN_EXE_debrief-plugin-host-fake");

/// The fake under a name that selects `mode`, in a folder of its own under cargo's target scratch, put there by
/// `paddock_env::program_file::place`: a hard link to the binary already built and run (a fresh copy is a new program to Windows
/// Defender's first-run scan), a copy on macOS (a removed hard link of a starting program gets its siblings killed there: rule
/// 112) and where links are not possible.
pub(crate) fn fake_as(mode: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let exe = dir
        .path()
        .join(format!("debrief-plugin-host-fake-{mode}{}", std::env::consts::EXE_SUFFIX));
    paddock_env::program_file::place(Path::new(FAKE), &exe).unwrap();
    (dir, exe)
}

#[test]
fn the_fake_describes_itself() {
    assert_eq!(load_manifests(Path::new(FAKE)).unwrap().len(), 1);
}

#[test]
fn plugins_that_stand_still_instead_of_describing_themselves_are_ended() {
    let (_dir, hang) = fake_as("hang");
    let said = hang.with_extension("pid");
    // The time without movement runs while the fake starts too. A run that was ended before the fake said that it hangs shows nothing, so
    // the next one may stand still for twice as long.
    let mut stall = Duration::from_secs(1);
    loop {
        // clock: expires — the fake never describes itself
        let err = load_manifests_within(&hang, Limits::hang_guarded().stall(stall)).unwrap_err();
        assert_eq!(err, "the plugins stood still while they described themselves, and were ended");
        if said.try_exists().unwrap() {
            break;
        }
        assert!(stall < paddock_testkit::HANG_GUARD, "the fake never said that it hangs");
        stall *= 2;
    }
    // Precondition (ER-33): the fake ran far enough to say who it was, so "gone" below means it was stopped.
    // Read as a record (rule 53, C128): a pid handed on since the fake ended reads as ended, never as the fake.
    let fake = paddock_testkit_start::recorded::look_pid_file(&said).expect("the hanging fake did not start within the bound");
    // Stopped and reaped before load_manifests returned: nothing of that process is left.
    assert!(fake.has_ended(), "the hanging plugins binary (pid {}) is still there", fake.pid());
}

#[test]
fn plugins_that_write_past_the_cap_are_stopped_there() {
    // The fake writes 5 MiB and then never exits: only the cap ends the run so soon.
    let (_dir, huge) = fake_as("huge");
    let err = load_manifests(&huge).unwrap_err();
    assert_eq!(err, "the plugins wrote more than 4 MiB");
}

#[test]
fn plugins_that_crash_or_print_garbage_say_so() {
    let (_dir, crash) = fake_as("crash");
    let err = load_manifests(&crash).unwrap_err();
    assert!(err.starts_with("the plugins could not describe themselves ("), "{err}");
    let (_dir, garbage) = fake_as("garbage");
    let err = load_manifests(&garbage).unwrap_err();
    assert!(err.starts_with("the plugins' manifests are not valid: "), "{err}");
}
