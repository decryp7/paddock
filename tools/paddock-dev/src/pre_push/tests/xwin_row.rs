//! The Windows Clippy row through the real executor, with a stand-in `cargo` (ER-14: no real xwin, no real build). The environment
//! `cargo xwin env` prints is read once per process under one lock (`xwin_env`), so each test of this file is its own process (nextest).
use super::*;
use crate::pre_push::exec::{RealExec, decide_with};
use paddock_testkit::{Actions, Case, StandIn};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

const MARK: &str = "XWIN_STAND_IN_MARK";

/// A `cargo` that prints `export XWIN_STAND_IN_MARK="from-xwin-env";` for `xwin env` (or fails it) and records every call with the variable.
fn stand_in(d: &Path, env_ok: bool) -> (RealExec, paddock_testkit::Installed) {
    let bin = d.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let env_call = Case::new().args_start_with(&["xwin", "env"]);
    let answer = if env_ok {
        Actions::new().stdout(&format!("export {MARK}=\"from-xwin-env\";"))
    } else {
        Actions::new().stderr("error: no windows sdk").exit(1)
    };
    let cargo = StandIn::new(&bin, "cargo")
        .records_env(&[MARK])
        .when(&env_call, answer)
        .when_args(&["clippy"], Actions::new());
    let cargo = cargo.install().unwrap();
    let ex = RealExec {
        root: d.to_path_buf(),
        env: HashMap::from([
            (
                "PATH".to_string(),
                format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()),
            ),
            ("HOME".to_string(), d.display().to_string()),
        ]),
        logs: d.join("logs"),
        stop: Arc::new(AtomicBool::new(false)),
        wrapper: crate::local_sccache::Lazy::off(),
        watchdog: Arc::new(crate::pre_push::watchdog::Never),
        row_cap: crate::run_step::ROW_CAP,
        folder_limit: crate::run_step::ROW_CAP,
        state: d.join("state"),
        open_log: |log| std::fs::File::create(log),
        around: crate::run_step::around_in(d),
    };
    (ex, cargo)
}

fn windows_clippy() -> Gate {
    Gate {
        id: "clippy-windows crates".into(),
        cwd: String::new(),
        program: "cargo".into(),
        args: ["xwin", "clippy", "--target", "x86_64-pc-windows-msvc"].map(String::from).to_vec(),
        env: Vec::new(),
        heavy: false,
        need: Need::Nothing,
        rank: 2,
        next: "fix it".into(),
        workspaces: Vec::new(),
        notice: None,
        progress: crate::pre_push::progress::Progress::Lines,
        build_dir: None,
        ci_env: false,
        child_builds: false,
        reads_not_measured: false,
        flaky: None,
    }
}

fn calls(cargo: &paddock_testkit::Installed) -> Vec<(Vec<String>, Option<String>)> {
    cargo
        .invocations()
        .unwrap()
        .into_iter()
        .map(|i| (i.args, i.env.into_iter().next().and_then(|(_, v)| v)))
        .collect()
}

const LIMITS: Limits = Limits {
    stall: Duration::from_secs(30),
};

/// The row runs plain `cargo clippy` (no `xwin` word) with the variables `cargo xwin env` printed once: fails when `apply` is never called.
#[test]
fn the_windows_row_runs_plain_cargo_with_the_environment_xwin_env_printed() {
    let d = tempfile::tempdir().unwrap();
    let (ex, cargo) = stand_in(d.path(), true);
    let row = decide_with(&windows_clippy(), &ex, LIMITS, &test_subject(), &mut |_| {});
    assert_eq!(row.kind(), Kind::Passed, "{}", row.reason());
    let seen = calls(&cargo);
    assert_eq!(seen.len(), 2, "one `xwin env` and one row call: {seen:?}");
    assert_eq!(&seen[0].0[..2], ["xwin", "env"], "{seen:?}");
    assert_eq!(seen[1].0[0], "clippy", "the row calls plain cargo: {seen:?}");
    assert_eq!(
        seen[1].1.as_deref(),
        Some("from-xwin-env"),
        "the prepared environment reached the row: {seen:?}"
    );
}

/// A failed preparation is not measured, with its cause, and the row never starts (no fallback into `cargo xwin` itself).
#[test]
fn a_failed_xwin_env_is_not_measured_and_the_row_never_starts() {
    let d = tempfile::tempdir().unwrap();
    let (ex, cargo) = stand_in(d.path(), false);
    let row = decide_with(&windows_clippy(), &ex, LIMITS, &test_subject(), &mut |_| {});
    assert_eq!(row.kind(), Kind::NotMeasured, "{}", row.reason());
    assert!(row.reason().contains("could not be prepared"), "{}", row.reason());
    let seen = calls(&cargo);
    assert!(
        seen.iter().all(|(a, _)| a[0] == "xwin"),
        "only the `xwin env` call, never the row: {seen:?}"
    );
}

/// The preparation runs under the lock: while another holds it, nothing is prepared, and a push that is stopped then leaves the row not
/// measured.
#[test]
fn nothing_is_prepared_while_another_holds_the_xwin_lock() {
    let d = tempfile::tempdir().unwrap();
    let (ex, cargo) = stand_in(d.path(), true);
    std::fs::create_dir_all(&ex.state).unwrap();
    let held = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(ex.state.join("xwin-cache.lock"))
        .unwrap();
    let held = paddock_env::held_lock::HeldLock::lock(held, paddock_env::held_lock::Mode::Exclusive).unwrap();
    ex.stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let row = decide_with(&windows_clippy(), &ex, LIMITS, &test_subject(), &mut |_| {});
    assert_eq!(row.kind(), Kind::NotMeasured, "{}", row.reason());
    assert!(row.reason().contains("xwin-cache.lock was stopped"), "{}", row.reason());
    assert!(calls(&cargo).is_empty(), "nothing ran while the lock was held: {:?}", calls(&cargo));
    drop(held);
}
