//! C196 (a generic tool names no Paddock path): the Rust host over fixture trees, the positive control, a tree with nothing to read,
//! the registry and this working tree. Rust only: there is no JavaScript twin.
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
        only: Some(vec!["C196".into()]),
        files: None,
        today: "2026-12-13".into(),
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

/// A Paddock path in the generic tool is a warning at its line, never an error (report-only, ER-41), and says where the path goes instead.
#[test]
fn c196_reports_a_paddock_path_in_devkit_as_a_warning() {
    let tree = tree_of(&[("tools/devkit/src/lib.rs", "fn f() {\n    let _p = \"docs/rules.md\";\n}\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let got: Vec<(&str, usize)> = r.findings.iter().map(|f| (f.file.as_str(), f.line)).collect();
    assert_eq!(got, vec![("tools/devkit/src/lib.rs", 2)], "{:?}", r.findings);
    assert!(r.findings[0].fix.contains("devkit.toml"), "the way out is named: {:?}", r.findings);
    assert_eq!((r.errors(), r.warnings()), (0, 1));
}

/// A Paddock path outside the generic folders, a reasoned waiver and a comment are clean; a waiver without a reason is not.
#[test]
fn c196_leaves_paddock_dev_a_waiver_with_a_reason_and_comments_alone() {
    let waived = "fn f() {\n    // conformance: paddock-path \u{2014} a test proving the tool refuses it\n    let _p = \"apps/x\";\n}\n";
    let bare = "fn f() {\n    // conformance: paddock-path\n    let _p = \"apps/x\";\n}\n";
    let tree = tree_of(&[
        ("tools/paddock-dev/src/lib.rs", "fn f() { let _p = \"paddock.ci.json\"; }\n"),
        ("crates/paddock-tool/src/a.rs", waived),
        ("crates/paddock-tool/src/b.rs", bare),
        ("crates/paddock-tool/src/c.rs", "// reads paddock.ci.json\nfn f() {}\n"),
    ]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let open: Vec<(&str, usize)> = r
        .findings
        .iter()
        .filter(|f| f.inline_waiver.is_none())
        .map(|f| (f.file.as_str(), f.line))
        .collect();
    assert_eq!(open, vec![("crates/paddock-tool/src/b.rs", 3)], "{:?}", r.findings);
}

/// The positive control (ER-33): the host ran the check over its own planted tree and it saw the planted paths.
#[test]
fn c196_control_sees_a_paddock_path() {
    let tree = tree_of(&[("tools/devkit/src/lib.rs", "pub fn f() {}\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let record = &r.runs.iter().find(|x| x.record.check == "C196").expect("a run record").record;
    assert!(record.control, "the control found its planted literals");
    assert!(record.probes >= 1, "the file was read");
}

/// "Delete the check": it is registered, so the host runs it, and a tree with no generic-tool source is not a pass.
#[test]
fn c196_is_registered_and_a_tree_with_no_generic_tool_is_not_measured() {
    assert!(registry().iter().any(|c| c.id() == "C196"), "C196 is registered");
    let tree = tree_of(&[("docs/other.md", "paddock.ci.json\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    assert!(r.errors() >= 1, "{:?}", r.findings);
    assert!(
        r.findings.iter().all(|f| f.outcome.is_some_and(|o| o.name() == "not-measured")),
        "{:?}",
        r.findings
    );
}

/// This working tree: the check runs over the generic tools' sources and never fails the run (report-only).
#[test]
fn live_c196_the_real_tree_runs_and_blocks_nothing() {
    let root = repo_root();
    let r = paddock_testkit::guarded("the Rust C196 over the live tree", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let tree = Tree::open(&root).with_progress(move || progress.tick());
            run_checks_in(&tree, &options(&root, "paddock"), &registry()).unwrap()
        }
    });
    assert_eq!(r.errors(), 0, "report-only: {:?}", r.findings);
}
