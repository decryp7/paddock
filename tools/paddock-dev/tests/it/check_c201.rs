//! C201 (no real clock decides a Rust test's verdict): the Rust host over fixture trees, the positive control, the config, a tree with
//! nothing to read, the shape of the sccache probe (the live control), and a sample repository that is not Paddock (ER-62).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::check::{RunOptions, registry, run_checks};
use std::path::Path;

fn options(root: &Path) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::bare("sample"),
        scope: None,
        only: Some(vec!["C201".into()]),
        files: None,
        today: "2026-12-21".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
        main_run: false,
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

const PROBE: &str = "#[test]\nfn probe() {\n    let l = Limits { probe: Duration::from_millis(300), ..quick() };\n    restart_with(&env, Duration::from_secs(5), &look, Duration::ZERO);\n    assert!(t.elapsed() < Duration::from_secs(5));\n    let _ = cv.wait_timeout(g, w);\n}\n";

/// The probe's shapes are findings at their lines, as errors: the check blocks.
#[test]
fn c201_reports_the_probe_shapes_as_errors() {
    let tree = tree_of(&[("pkg/tests/it/a.rs", PROBE)]);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    let got: Vec<usize> = r.findings.iter().map(|f| f.line).collect();
    assert_eq!(got, vec![3, 4, 5, 6], "{:?}", r.findings);
    assert_eq!((r.errors(), r.warnings()), (4, 0));
}

/// The same test with a hang guard and a marker is clean.
#[test]
fn c201_passes_a_test_with_a_hang_guard_and_a_marker() {
    let text = "#[test]\nfn t() {\n    let l = Limits { probe: HANG_GUARD, ..quick() };\n    // clock: expires — a peer that never answers\n    let m = Limits { probe: Duration::from_millis(50) };\n}\n";
    let tree = tree_of(&[
        ("conformance/c201.toml", "hang_guard = [\"HANG_GUARD\"]\n"),
        ("pkg/tests/it/a.rs", text),
    ]);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    assert!(r.findings.is_empty(), "{:?}", r.findings);
}

/// The config lists the areas: a file outside them is not read, and a sample repository with its own words works (nothing of Paddock is in the check).
#[test]
fn c201_reads_only_the_configured_areas_and_words() {
    let cfg = "areas = [\"cleared/\"]\nhang_guard = [\"BOUND\"]\n";
    let tree = tree_of(&[
        ("conformance/c201.toml", cfg),
        (
            "cleared/tests/a.rs",
            "fn t() {\n    let s = TcpStream::connect(a);\n    run(BOUND);\n    run(Duration::from_secs(1));\n}\n",
        ),
        ("elsewhere/tests/a.rs", PROBE),
    ]);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    let got: Vec<(&str, usize)> = r.findings.iter().map(|f| (f.file.as_str(), f.line)).collect();
    assert_eq!(got, vec![("cleared/tests/a.rs", 4)], "{:?}", r.findings);
}

/// The positive control (ER-33): the host ran the check over its planted tree and saw the probe shapes.
#[test]
fn c201_control_sees_the_probe_shapes() {
    let tree = tree_of(&[("pkg/tests/it/a.rs", "fn a() {}\n")]);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    let record = &r.runs.iter().find(|x| x.record.check == "C201").expect("a run record").record;
    assert!(record.control, "the control found its planted shapes");
    assert!(record.probes >= 1, "the file was read");
}

/// "Delete the files": a tree with no Rust file did not look at anything, which is never a pass.
#[test]
fn c201_without_a_rust_file_is_not_measured() {
    let tree = tree_of(&[("docs/other.md", "x\n")]);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    assert!(
        r.findings.iter().all(|f| f.outcome.is_some_and(|o| o.name() == "not-measured")) && !r.findings.is_empty(),
        "{:?}",
        r.findings
    );
}

/// The live control (ER-33): the sccache probe's tests as they were when a 300 ms real limit decided their verdict (the commit that
/// the research note names) are findings at the lines of the limit. A clone too shallow to hold the commit is not measured.
#[test]
fn live_c201_sees_the_probe_tests_that_flaked() {
    let root = super::check::repo_root();
    let mut cmd = paddock_proc::command("git");
    cmd.args([
        "-C",
        &root.display().to_string(),
        "show",
        "2f169af60a:tools/paddock-dev/src/local_sccache/probe/tests.rs",
    ]);
    let blob = paddock_proc::run_bounded(cmd, paddock_proc::Limits::new(paddock_testkit::HANG_GUARD));
    let Some(text) = blob.ok().filter(|o| o.success()).map(|o| o.stdout_text().to_string()) else {
        paddock_testkit::not_measured!("the commit 2f169af60a is not in this clone", "fetch the full history");
    };
    let tree = tree_of(&[("tools/x/src/probe/tests.rs", &text)]);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    let lines: Vec<usize> = r.findings.iter().map(|f| f.line).collect();
    for want in [15, 16, 521, 796] {
        assert!(lines.contains(&want), "line {want} is a finding: {lines:?}");
    }
}
