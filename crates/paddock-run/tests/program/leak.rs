//! A test leaves no holder behind (ER-14): the holders the tests start are released when their world ends, a panicking test included,
//! and a holder whose folder is gone or that has waited for ever ends by itself. Unix only: the holders are `sh` loops.
#![cfg(unix)]

use crate::procutil::*;
use paddock_testkit::TestCommand;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

// The leak: a test that panicked before its `release()` left `sh -c 'while [ ! -e "$0" ]...'` polling with parent pid 1 for ever.
#[test]
fn a_test_that_panics_before_releasing_its_holder_leaves_no_holder() {
    let mut dir = PathBuf::new();
    let r = catch_unwind(AssertUnwindSafe(|| {
        let w = World::new();
        dir = w.dir.path().to_path_buf();
        let (flag, out) = (w.flag(), w.path("out"));
        let a = run(
            &w,
            &hold_args("A", flag.to_str().unwrap(), out.to_str().unwrap()),
        );
        wait_until("A runs", || w.running() == 1);
        let _keep = a;
        panic!("the test fails before it releases A");
    }));
    assert!(r.is_err());
    assert!(!dir.as_os_str().is_empty());
    // The world's own drop did the waiting; a second look names what is left (the folder is unique to this run).
    let left = leaked_in(&dir);
    assert!(left.is_empty(), "holders left alive: {left:?}");
}

/// Set for the test program that is killed: the folder of its programs.
const KILLED: &str = "DEVKIT_TEST_KILLED";

/// Not a test of its own: a run that goes on, in a test program that is killed.
#[test]
fn a_run_of_a_killed_test() {
    let Some(dir) = std::env::var_os(KILLED).map(PathBuf::from) else {
        return;
    };
    let (state, flag, out) = (dir.join("state"), dir.join("flag"), dir.join("out"));
    let mut c = TestCommand::new(BIN);
    c.env("DEVKIT_RUN_DIR", state).env("HOLD_MAX", "9000");
    c.args(hold_args(
        "A",
        flag.to_str().unwrap(),
        out.to_str().unwrap(),
    ));
    let mut g = Guard {
        child: Held::start(c),
        label: "run".into(),
    };
    g.finish();
}

/// A test run that is stopped from outside kills its tests, and no clean-up of theirs runs.
#[test]
fn a_killed_test_leaves_no_run_and_no_command_behind() {
    if paddock_proc::effective_uid() == 0 {
        paddock_testkit::not_measured!(
            "the guard of a step's programs does not run as root",
            "run this test as another user"
        );
    }
    let w = World::new();
    let mut killed = paddock_proc::command(std::env::current_exe().unwrap())
        .args(["--exact", "leak::a_run_of_a_killed_test"])
        .env(KILLED, w.dir.path())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    // The run and its command.
    wait_until("both run", || leaked_in(w.dir.path()).len() >= 2);
    killed.kill().unwrap();
    killed.wait().unwrap();
    let gone =
        paddock_testkit::poll_until_within(HANG_GUARD, || leaked_in(w.dir.path()).is_empty());
    assert!(gone, "programs of a killed test still run");
}

// Positive control (ER-33): the check sees a process that mentions the folder and ignores the flag, and sees it gone afterwards.
#[test]
fn the_leak_check_sees_a_process_that_ignores_the_flag() {
    let w = World::new();
    let marker = w.path("marker");
    let mut c = TestCommand::new("sh");
    c.args(["-c", "read line; :", marker.to_str().unwrap()])
        .stdin(std::process::Stdio::piped());
    let mut g = Guard {
        child: Held::start(c),
        label: "sleeper that ignores the flag".into(),
    };
    wait_until("the check sees it", || !leaked_in(w.dir.path()).is_empty());
    g.child.kill();
    wait_until("the check sees it gone", || {
        leaked_in(w.dir.path()).is_empty()
    });
}

// The loop itself is bounded: its folder deleted, a holder ends without the flag and writes nothing.
#[test]
fn a_holder_ends_by_itself_when_its_folder_is_gone() {
    let w = World::new();
    let sub = w.path("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let (flag, out) = (sub.join("flag"), w.path("out"));
    let mut holder = hold(&flag, &out, &[]);
    std::fs::remove_dir_all(&sub).unwrap();
    let st = holder
        .wait(HANG_GUARD)
        .expect("ended after its folder went");
    assert!(!st.success(), "gave up, not released");
    assert!(
        !out.try_exists().unwrap(),
        "a holder that gave up writes nothing"
    );
}

// The lifetime limit: a holder with a present folder and no flag gives up after HOLD_MAX polls and writes nothing.
#[test]
fn a_holder_gives_up_after_its_maximum_lifetime() {
    let w = World::new();
    let (flag, out) = (w.flag(), w.path("out"));
    let mut h = hold(&flag, &out, &[("HOLD_MAX", "3")]);
    let st = h.wait(HANG_GUARD).expect("gave up");
    assert!(!st.success(), "gave up, not released");
    assert!(
        !out.try_exists().unwrap(),
        "a holder that gave up writes nothing"
    );
}

// A released holder still writes its name (the normal path of every other test).
#[test]
fn a_released_holder_writes_its_name() {
    let w = World::new();
    let (flag, out) = (w.flag(), w.path("out"));
    let mut h = hold(&flag, &out, &[]);
    w.release();
    assert!(h.wait(HANG_GUARD).expect("released").success());
    assert_eq!(w.out_words(), ["H"]);
}

fn hold(flag: &std::path::Path, out: &std::path::Path, env: &[(&str, &str)]) -> Guard {
    let mut c = TestCommand::new("sh");
    c.args([
        "-c",
        HOLD,
        flag.to_str().unwrap(),
        out.to_str().unwrap(),
        "H",
    ]);
    for (k, v) in env {
        c.env(k, v);
    }
    Guard {
        child: Held::start(c),
        label: "holder".into(),
    }
}
