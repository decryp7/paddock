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

/// Shipped code is read where `product_areas` says so; the test code in it is not.
#[test]
fn c201_asks_shipped_code_for_the_reason_of_a_time() {
    let shipped = "fn f() {\n    rx.recv_timeout(LIMIT);\n    // clock: matter — a person gave it\n    rx.recv_timeout(max);\n}\n#[cfg(test)]\nmod tests {\n    fn t() {\n        rx.recv_timeout(HANG_GUARD);\n    }\n}\n";
    let tree = tree_of(&[
        (
            "conformance/c201.toml",
            "areas = [\"nothing/\"]\nproduct_areas = [\"tool/\"]\nhang_guard = [\"HANG_GUARD\"]\n",
        ),
        ("tool/src/a.rs", shipped),
        ("elsewhere/src/a.rs", shipped),
    ]);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    let got: Vec<(&str, usize)> = r.findings.iter().map(|f| (f.file.as_str(), f.line)).collect();
    assert_eq!(got, [("tool/src/a.rs", 2)], "{:?}", r.findings);
    assert_eq!((r.errors(), r.warnings()), (1, 0));
}

/// Whether a file is a test comes from how it is built, not from its name. The live control is the shipped file that the name rule left out:
/// with a fixed time put into it, the check sees it.
#[test]
fn live_c201_reads_a_shipped_file_whose_name_says_tests() {
    let real = include_str!("../../src/ci_setup_windows.rs");
    let planted = format!("fn planted() {{\n    rx.recv_timeout(LIMIT);\n}}\n{real}");
    let tree = tree_of(&[
        ("conformance/c201.toml", "areas = [\"nothing/\"]\nproduct_areas = [\"tool/\"]\n"),
        ("tool/src/lib.rs", "pub mod ci_setup_windows_tests;\n#[cfg(test)]\nmod tests;\n"),
        ("tool/src/ci_setup_windows_tests.rs", &planted),
        ("tool/src/tests.rs", "fn t() {\n    rx.recv_timeout(LIMIT);\n}\n"),
        ("tool/tests/it/a.rs", "fn t() {\n    rx.recv_timeout(LIMIT);\n}\n"),
    ]);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    let got: Vec<(&str, usize)> = r.findings.iter().map(|f| (f.file.as_str(), f.line)).collect();
    let file = "tool/src/ci_setup_windows_tests.rs";
    assert_eq!(got, [(file, 2), (file, 1)], "{:?}", r.findings);
    assert!(r.findings[1].message.contains("its name says test"), "{:?}", r.findings);
}

/// By how it is built, also when the run is asked for this one file.
#[test]
fn a_shipped_file_with_the_name_of_a_test_is_a_finding() {
    let tree = tree_of(&[
        (
            "a/src/lib.rs",
            "mod host_tests;\n#[cfg(all(test, feature = \"ts\"))]\nmod ts_tests;\nmod b;\n#[cfg(test)]\nmod tests;\n",
        ),
        ("a/src/host_tests.rs", "fn f() {}\n"),
        ("a/src/ts_tests.rs", "fn f() {}\n"),
        ("a/src/tests.rs", "fn f() {}\n"),
        ("a/src/b.rs", "#[cfg(test)]\nmod tests {\n    mod saved;\n}\n"),
        ("a/src/b/tests/saved.rs", "fn f() {}\n"),
        ("a/tests/it/x_tests.rs", "fn f() {}\n"),
    ]);
    let mut o = options(tree.path());
    for files in [
        None,
        Some(["host_tests", "ts_tests", "tests"].map(|f| format!("a/src/{f}.rs")).to_vec()),
    ] {
        o.files = files;
        let r = run_checks(&o, &registry()).unwrap();
        let got: Vec<(&str, usize)> = r.findings.iter().map(|f| (f.file.as_str(), f.line)).collect();
        assert_eq!(got, [("a/src/host_tests.rs", 1)], "{:?}", r.findings);
    }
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

/// The repository's own list: in each area that it names a test with a fixed time is a finding, and the folder is there. Without this an area
/// with a slip in its name, or one that has moved, would be read as clean for good.
#[test]
fn tree_live_c201_reads_each_area_that_the_repository_lists() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let config = std::fs::read_to_string(root.join("conformance/c201.toml")).unwrap();
    let listed: toml::Table = config.parse().unwrap();
    let areas: Vec<&str> = listed["areas"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
    assert!(areas.len() > 20, "the list has no areas: {areas:?}");
    for area in &areas {
        let found = std::fs::metadata(root.join(area)).unwrap_or_else(|e| panic!("the area {area}: {e}"));
        assert!(found.is_dir(), "the area {area} is no folder");
    }
    let probe = format!("#[cfg(test)]\nmod tests {{\n{PROBE}}}\n");
    let planted: Vec<String> = areas.iter().map(|a| format!("{a}planted.rs")).collect();
    let mut files: Vec<(&str, &str)> = planted.iter().map(|f| (f.as_str(), probe.as_str())).collect();
    files.extend([
        ("conformance/c201.toml", config.as_str()),
        ("apps/not-listed/src/planted.rs", probe.as_str()),
    ]);
    let tree = tree_of(&files);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    let mut seen: Vec<&str> = r.findings.iter().map(|f| f.file.as_str()).collect();
    seen.dedup();
    seen.sort_unstable();
    let mut want: Vec<&str> = planted.iter().map(String::as_str).collect();
    want.sort_unstable();
    assert_eq!(seen, want, "{:?}", r.findings);
}

/// The live control (ER-33): the sccache probe's tests as they were when a 300 ms real limit decided their verdict, stored as a
/// fixture (`tests/fixtures/c201/probe_tests_2f169af60a.rs.txt`, copied from commit 2f169af60a with a 3-line header), so it runs in a
/// shallow clone too. The known lines 15, 16, 521 and 796 of the original are lines 18, 19, 524 and 799 here.
#[test]
fn live_c201_sees_the_probe_tests_that_flaked() {
    const HEADER: usize = 3;
    let text = include_str!("../fixtures/c201/probe_tests_2f169af60a.rs.txt");
    let tree = tree_of(&[
        ("tools/x/src/probe.rs", "#[cfg(test)]\nmod tests;\n"),
        ("tools/x/src/probe/tests.rs", text),
    ]);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    let lines: Vec<usize> = r.findings.iter().map(|f| f.line).collect();
    for want in [15, 16, 521, 796] {
        assert!(
            lines.contains(&(want + HEADER)),
            "line {want} of the original is a finding: {lines:?}"
        );
    }
}
