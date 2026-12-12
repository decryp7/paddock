//! C193 (production code reads the time through `paddock_env::clock::Clock`): the Rust host over fixture trees, the positive control, a
//! tree with nothing to read and this working tree. Rust only: there is no JavaScript twin.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::check::{LIVE_STALL, repo_root};
use paddock_dev::check::tree::Tree;
use paddock_dev::check::{RunOptions, registry, run_checks, run_checks_in};
use std::path::Path;

fn options(root: &Path, app: &str) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::bare(app),
        scope: None,
        only: Some(vec!["C193".into()]),
        files: None,
        today: "2026-12-10".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
    }
}

fn tree_of(files: &[(&str, &str)]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for (rel, text) in files {
        let to = d.path().join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    d
}

/// The shape of nightly 10023: code that asks the real clock whether it is inside a window.
const WINDOW: &str = "pub fn in_window() -> bool {\n    let t = jiff::Timestamp::now();\n    t.as_second() % 86400 > 100\n}\n";

/// A bare read is an error at the call (blocking, landed at zero: user decision 375), and names the port.
#[test]
fn c193_reports_a_bare_clock_read_as_an_error() {
    let tree = tree_of(&[("tools/x/src/window.rs", WINDOW)]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let got: Vec<(&str, usize)> = r.findings.iter().map(|f| (f.file.as_str(), f.line)).collect();
    assert_eq!(got, vec![("tools/x/src/window.rs", 2)], "{:?}", r.findings);
    assert!(r.findings[0].fix.contains("paddock_env::clock::Clock"), "{:?}", r.findings);
    assert_eq!((r.errors(), r.warnings()), (1, 0));
}

/// The adapter, a reasoned waiver, a test module and an app are clean; a waiver without a reason is not.
#[test]
fn c193_passes_the_adapter_a_reasoned_waiver_tests_and_apps() {
    let adapter = "pub fn f() {\n    let _ = std::time::SystemTime::now();\n}\n";
    let waived = "fn g() {\n    // conformance: clock — a hang detector, no test sets it\n    let _ = Instant::now();\n}\n";
    let bare_marker = "fn g() {\n    // conformance: clock\n    let _ = Instant::now();\n}\n";
    let in_tests = "fn real() {}\n#[cfg(test)]\nmod tests {\n    fn t() {\n        let _ = Instant::now();\n    }\n}\n";
    let tree = tree_of(&[
        ("crates/paddock-env/src/clock.rs", adapter),
        ("crates/y/src/a.rs", waived),
        ("crates/z/src/a.rs", bare_marker),
        ("crates/w/src/a.rs", in_tests),
        ("apps/dyno/app/src-tauri/src/lib.rs", WINDOW),
    ]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let open: Vec<(&str, usize)> = r
        .findings
        .iter()
        .filter(|f| f.inline_waiver.is_none())
        .map(|f| (f.file.as_str(), f.line))
        .collect();
    assert_eq!(open, vec![("crates/z/src/a.rs", 3)], "{:?}", r.findings);
}

/// Decision 363: a test asserting how long a call took is an error at the comparison; the same line with a reasoned waiver is clean.
#[test]
fn c193_reports_a_test_that_asserts_elapsed_time_and_accepts_a_reasoned_hang_detector() {
    let bare = "#[test]\nfn t() {\n    let s = Instant::now();\n    assert!(s.elapsed() < Duration::from_secs(8));\n}\n";
    let waived = "#[test]\nfn t() {\n    // conformance: clock — hang detector, wide measured limit\n    assert!(s.elapsed() < Duration::from_secs(120));\n}\n";
    let tree = tree_of(&[("crates/x/tests/it/a.rs", bare), ("crates/y/tests/it/b.rs", waived)]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let open: Vec<(&str, usize)> = r
        .findings
        .iter()
        .filter(|f| f.inline_waiver.is_none())
        .map(|f| (f.file.as_str(), f.line))
        .collect();
    assert_eq!(open, vec![("crates/x/tests/it/a.rs", 4)], "{:?}", r.findings);
    assert_eq!((r.errors() >= 1, r.warnings()), (true, 0), "{:?}", r.findings);
}

/// The positive control (ER-33): the host ran the check over its own planted tree and it saw the clock reads.
#[test]
fn c193_control_sees_a_bare_clock_read() {
    let tree = tree_of(&[("crates/x/src/lib.rs", "pub fn f() {}\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let record = &r.runs.iter().find(|x| x.record.check == "C193").expect("a run record").record;
    assert!(record.control, "the control found its planted reads");
    assert!(record.probes >= 1, "the file was read");
}

/// "Delete the check": it is registered, so the host runs it, and a tree with nothing to read is not a pass.
#[test]
fn c193_is_registered_and_a_tree_with_no_rust_file_is_not_measured() {
    assert!(registry().iter().any(|c| c.id() == "C193"), "C193 is registered");
    let tree = tree_of(&[("docs/other.md", "Instant::now();\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    assert!(r.errors() >= 1, "{:?}", r.findings);
    assert!(
        r.findings.iter().all(|f| f.outcome.is_some_and(|o| o.name() == "not-measured")),
        "{:?}",
        r.findings
    );
}

/// This working tree: the check runs over every Rust file and finds nothing open (blocking, landed at zero: user decision 375), and the
/// rule 54 quiet window and the date it records read the clock through the port (user decision 358).
#[test]
fn live_c193_the_real_tree_has_no_bare_clock_read() {
    let root = repo_root();
    let r = paddock_testkit::guarded("the Rust C193 over the live tree", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let tree = Tree::open(&root).with_progress(move || progress.tick());
            run_checks_in(&tree, &options(&root, "paddock"), &registry()).unwrap()
        }
    });
    assert_eq!(r.errors(), 0, "{:?}", r.findings);
    assert!(r.findings.iter().all(|f| f.inline_waiver.is_some()), "a bare clock read is open: {:?}", r.findings);
    for moved in [
        "tools/paddock-dev/src/ci_runs/rule54/window.rs",
        "tools/paddock-dev/src/ci_runs/rule54/real.rs",
    ] {
        assert!(
            !r.findings.iter().any(|f| f.file == moved && f.inline_waiver.is_none()),
            "{moved} reads the OS clock again: {:?}",
            r.findings
        );
    }
}
