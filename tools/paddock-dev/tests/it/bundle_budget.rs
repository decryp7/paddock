//! Positive control of the `bundle-budget` row (user decision 416, ER-33): the row's checking command, run on a fixture whose main window
//! is over the budget the fixture's own `paddock.conformance.json` declares, exits red, and on a fixture under it exits green. The build
//! half (`ng build`) is not started: the fixture holds the stats it would write. The fixture is a temp folder (ER-45).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::pre_push::bundle_budget::CHECK_SCRIPT;
use paddock_dev::pre_push::ts_rows::sh;
use paddock_testkit::TestCommand;
use std::path::{Path, PathBuf};
use std::process::Output;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().to_path_buf()
}

const KB: u64 = 1024;

/// An app folder `<tmp>/app` (the row's cwd) with `<tmp>/paddock.conformance.json` and the stats of a build whose main window loads `main_kb`.
fn fixture(main_kb: u64, budget_kb: u64) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let out = |entry: &str, kb: u64| serde_json::json!({"entryPoint": entry, "bytes": kb * KB, "imports": [], "inputs": {}});
    let stats = serde_json::json!({"outputs": {
        "dist/main.js": out("src/main.ts", main_kb),
        "dist/bootstrap.js": out("src/bootstrap.ts", 1),
        "dist/app.js": out("src/app/app.ts", 1),
        "dist/config.js": out("src/app/app.config.ts", 1),
    }});
    std::fs::create_dir_all(dir.path().join("app/dist/app")).unwrap();
    std::fs::write(dir.path().join("app/dist/app/browser-stats.json"), stats.to_string()).unwrap();
    let config = serde_json::json!({"windowWeight": {"windows": {"main": {"maxKb": budget_kb}}}});
    std::fs::write(dir.path().join("paddock.conformance.json"), config.to_string()).unwrap();
    dir
}

/// The test starts the very program a row starts, in a fixture folder, from the testkit's curated environment (ER-14), and waits for it.
fn run(dir: &Path) -> Output {
    let args = sh(CHECK_SCRIPT, &[repo().to_string_lossy().into_owned(), "fixture".into()]);
    TestCommand::new("sh")
        .args(args)
        .current_dir(dir.join("app"))
        .output()
        .expect("sh starts")
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

#[test]
fn an_over_budget_window_goes_red_and_one_under_budget_goes_green() {
    if TestCommand::new("node").arg("--version").output().is_err() {
        paddock_testkit::not_measured!("node is not installed");
    }
    let over = run(fixture(2000, 1355).path());
    assert_eq!(over.status.code(), Some(1), "over budget must fail: {}", text(&over));
    assert!(
        text(&over).contains("exceeds the 1355 kB budget for the \"main\" window"),
        "{}",
        text(&over)
    );
    let under = run(fixture(1000, 1355).path());
    assert!(under.status.success(), "under budget must pass: {}", text(&under));
}

#[test]
fn stats_that_are_missing_are_an_error_never_a_pass() {
    if TestCommand::new("node").arg("--version").output().is_err() {
        paddock_testkit::not_measured!("node is not installed");
    }
    let dir = fixture(1000, 1355);
    std::fs::remove_file(dir.path().join("app/dist/app/browser-stats.json")).unwrap();
    let out = run(dir.path());
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
}
