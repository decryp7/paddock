//! C199 (a scanner reads production Rust through the shared test-item helper, never by cutting at a `#[cfg(test)]` landmark): the Rust host
//! over fixture trees, the positive control, the exceptions list that only shrinks, and the live tree, which must hold zero findings (ER-41).
//! Rust only: there is no JavaScript twin.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::check::{LIVE_STALL, repo_root};
use paddock_dev::check::c199::EXCEPTIONS;
use paddock_dev::check::tree::Tree;
use paddock_dev::check::{RunOptions, registry, run_checks, run_checks_in};
use std::path::Path;

fn options(root: &Path, app: &str) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::bare(app),
        scope: None,
        only: Some(vec!["C199".into()]),
        files: None,
        today: "2026-12-19".into(),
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

fn cutter() -> String {
    format!(
        "fn scan(t: &str) -> &str {{\n    t.split(\"#[cfg({}\").next().unwrap()\n}}\n",
        "test)]\")"
    )
}

/// Blocking: an error at the cut, in Rust and in JavaScript.
#[test]
fn c199_reports_a_landmark_cut_in_a_rust_and_a_javascript_scanner_as_an_error() {
    let js = format!("const at = text.search(/^#\\[cfg\\({}/m);\n", "test\\)\\]");
    let tree = tree_of(&[
        ("tools/paddock-dev/src/scan.rs", &cutter()),
        ("conformance/src/checks/C1-x.mjs", &js),
        ("crates/x/src/lib.rs", "pub fn f() {}\n"),
    ]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let mut got: Vec<(&str, usize)> = r.findings.iter().map(|f| (f.file.as_str(), f.line)).collect();
    got.sort_unstable();
    assert_eq!(
        got,
        vec![("conformance/src/checks/C1-x.mjs", 1), ("tools/paddock-dev/src/scan.rs", 2)],
        "{:?}",
        r.findings
    );
    assert_eq!((r.errors(), r.warnings()), (2, 0));
}

/// A scanner that goes through the shared reader is clean.
#[test]
fn c199_passes_a_scanner_that_reads_item_by_item() {
    let text = "use paddock_dev::check::lex::rust::production_lines;\nfn scan(t: &str) -> usize {\n    production_lines(t).len()\n}\n";
    let tree = tree_of(&[("tools/paddock-dev/src/scan.rs", text)]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    assert!(r.findings.is_empty(), "{:?}", r.findings);
}

/// The positive control (ER-33): the host ran the check over its own planted tree and it saw the cut.
#[test]
fn c199_control_sees_a_landmark_cut() {
    let tree = tree_of(&[("crates/x/src/lib.rs", "pub fn f() {}\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let record = &r.runs.iter().find(|x| x.record.check == "C199").expect("a run record").record;
    assert!(record.control, "the control found its planted cut");
    assert!(record.probes >= 1, "the file was read");
}

/// "Delete the files": a whole-tree run that reads no source file did not look at anything, which is never a pass.
#[test]
fn c199_without_a_source_file_is_not_measured() {
    let tree = tree_of(&[("docs/other.md", concat!("t.find(\"mod ", "tests\")\n"))]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    assert!(r.errors() >= 1, "{:?}", r.findings);
    assert!(
        r.findings.iter().all(|f| f.outcome.is_some_and(|o| o.name() == "not-measured")),
        "{:?}",
        r.findings
    );
}

/// A listed exception is accepted while its file cuts, and is a finding once the file reads item by item (the list only shrinks).
#[test]
fn c199_an_exception_stays_only_while_its_file_cuts() {
    let (path, _) = EXCEPTIONS[0];
    let cutting = tree_of(&[(path, &cutter())]);
    let r = run_checks(&options(cutting.path(), "fixture"), &registry()).unwrap();
    assert!(r.findings.is_empty(), "{:?}", r.findings);
    let moved = tree_of(&[(path, "fn scan() { production_lines(t); }\n")]);
    let r = run_checks(&options(moved.path(), "fixture"), &registry()).unwrap();
    assert_eq!(
        r.findings.iter().map(|f| f.file.as_str()).collect::<Vec<_>>(),
        vec![path],
        "{:?}",
        r.findings
    );
}

/// This working tree: the check runs over every source file and finds nothing outside its listed exceptions.
#[test]
fn live_c199_the_real_tree_runs_and_blocks_nothing() {
    let root = repo_root();
    let r = paddock_testkit::guarded("the Rust C199 over the live tree", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let tree = Tree::open(&root).with_progress(move || progress.tick());
            run_checks_in(&tree, &options(&root, "paddock"), &registry()).unwrap()
        }
    });
    assert!(r.findings.is_empty(), "{:?}", r.findings);
}
