//! C192 (a unit test reads its own fixture, never a live config or register file): the Rust host over fixture trees, the positive control and
//! the registry. Rust only: there is no JavaScript twin.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::check::{RunOptions, registry, run_checks};
use std::path::Path;

fn options(root: &Path) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::bare("fixture"),
        scope: None,
        only: Some(vec!["C192".into()]),
        files: None,
        today: "2026-12-07".into(),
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

/// A test that reads the live register is a warning at the literal, never an error (report-only, ER-41); a test that says `live` is clean.
#[test]
fn c192_reports_a_test_reading_a_live_register_as_a_warning() {
    let bad = "#[test]\nfn t() {\n    let _ = std::fs::read_to_string(root.join(\"docs/ci-active-apps.toml\"));\n}\n";
    let live = "#[test]\nfn the_live_register_parses() {\n    let _ = std::fs::read_to_string(root.join(\"docs/ci-rule54.toml\"));\n}\n";
    let tree = tree_of(&[
        ("crates/x/tests/it/a.rs", bad),
        ("crates/x/tests/it/b.rs", live),
        ("crates/x/src/lib.rs", "pub fn f() { let _ = \"docs/ci-rule54.toml\"; }\n"),
    ]);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    let got: Vec<(&str, usize)> = r.findings.iter().map(|f| (f.file.as_str(), f.line)).collect();
    assert_eq!(got, vec![("crates/x/tests/it/a.rs", 3)], "{:?}", r.findings);
    assert_eq!((r.errors(), r.warnings()), (0, 1));
}

/// The positive control (ER-33): the host ran the check over its own planted tree and it saw the live reads.
#[test]
fn c192_control_sees_a_live_read() {
    let tree = tree_of(&[("crates/x/src/lib.rs", "pub fn f() {}\n")]);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    let record = &r.runs.iter().find(|x| x.record.check == "C192").expect("a run record").record;
    assert!(record.control, "the control found its planted reads");
    assert!(record.probes >= 1, "the file was read");
}

/// "Delete the check": it is registered, and a tree with no Rust file is not a pass.
#[test]
fn c192_is_registered_and_a_tree_with_no_rust_file_is_not_measured() {
    assert!(registry().iter().any(|c| c.id() == "C192"), "C192 is registered");
    let tree = tree_of(&[("docs/other.md", "docs/ci-rule54.toml\n")]);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    assert!(r.errors() >= 1, "{:?}", r.findings);
}
