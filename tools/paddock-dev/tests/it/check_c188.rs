//! C188 (a test that prints NOT MEASURED goes through `paddock_testkit::not_measured`): the Rust host over fixture trees, the positive control,
//! a tree with nothing to read. Rust only: there is no JavaScript twin.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::check::{LIVE_STALL, repo_root};
use paddock_dev::check::tree::Tree;
use paddock_dev::check::{RunOptions, registry, run_checks, run_checks_in};
use std::path::Path;

const WORD: &str = concat!("NOT ", "MEASURED");

fn options(root: &Path, app: &str) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::bare(app),
        scope: None,
        only: Some(vec!["C188".into()]),
        files: None,
        today: "2026-12-04".into(),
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

fn bare() -> String {
    format!("#[test]\nfn t() {{\n    eprintln!(\"{WORD}: no browser\");\n    return;\n}}\n")
}

/// Reported, never blocking (report-only, ER-41): a warning, no error, and the exit does not fail.
#[test]
fn c188_reports_a_bare_not_measured_print_in_a_test_as_a_warning() {
    let tree = tree_of(&[("crates/x/tests/it/a.rs", &bare()), ("crates/x/src/lib.rs", "pub fn f() {}\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let got: Vec<(&str, usize)> = r.findings.iter().map(|f| (f.file.as_str(), f.line)).collect();
    assert_eq!(got, vec![("crates/x/tests/it/a.rs", 3)], "{:?}", r.findings);
    assert_eq!((r.errors(), r.warnings()), (0, 1));
}

/// The same test written through the kit is clean.
#[test]
fn c188_passes_a_test_that_goes_through_the_kit() {
    let text = "#[test]\nfn t() {\n    paddock_testkit::not_measured!(\"no browser\");\n}\n";
    let tree = tree_of(&[("crates/x/tests/it/a.rs", text)]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    assert!(r.findings.is_empty(), "{:?}", r.findings);
}

/// The positive control (ER-33): the host ran the check over its own planted tree and it saw the bare print.
#[test]
fn c188_control_sees_a_bare_print() {
    let tree = tree_of(&[("crates/x/tests/it/a.rs", "fn a() {}\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let record = &r.runs.iter().find(|x| x.record.check == "C188").expect("a run record").record;
    assert!(record.control, "the control found its planted print");
    assert!(record.probes >= 1, "the file was read");
}

/// "Delete the files": a whole-tree run that reads no Rust file did not look at anything, which is never a pass.
#[test]
fn c188_without_a_rust_file_is_not_measured() {
    let tree = tree_of(&[("docs/other.md", "eprintln!(\"x\");\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    assert!(r.errors() >= 1, "{:?}", r.findings);
    assert!(
        r.findings.iter().all(|f| f.outcome.is_some_and(|o| o.name() == "not-measured")),
        "{:?}",
        r.findings
    );
}

/// This working tree: the check runs over every source file and never fails the run (report-only); the count is what the register records.
#[test]
fn live_c188_the_real_tree_runs_and_blocks_nothing() {
    let root = repo_root();
    let r = paddock_testkit::guarded("the Rust C188 over the live tree", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let tree = Tree::open(&root).with_progress(move || progress.tick());
            run_checks_in(&tree, &options(&root, "paddock"), &registry()).unwrap()
        }
    });
    assert_eq!(r.errors(), 0, "report-only: {:?}", r.findings);
}
