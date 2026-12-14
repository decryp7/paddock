//! C190 (a second name for a program is made by `paddock_env::program_file::place`, never by a bare `hard_link`): the Rust host over
//! fixture trees, the positive control, a tree with nothing to read, the registry and this working tree. Rust only: there is no
//! JavaScript twin.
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
        only: Some(vec!["C190".into()]),
        files: None,
        today: "2026-11-28".into(),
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

/// A bare link of a program, as `StandIn::install` made one before rule 112.
const BARE: &str = "pub fn install(stub: &Path, program: &Path) {\n    if std::fs::hard_link(stub, program).is_err() {\n        std::fs::copy(stub, program).unwrap();\n    }\n}\n";

/// A bare link is a warning at the call, never an error (report-only, ER-41), and names the shared function.
#[test]
fn c190_reports_a_bare_hard_link_as_a_warning() {
    let tree = tree_of(&[("crates/x/src/stand_in.rs", BARE)]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let got: Vec<(&str, usize)> = r.findings.iter().map(|f| (f.file.as_str(), f.line)).collect();
    assert_eq!(got, vec![("crates/x/src/stand_in.rs", 2)], "{:?}", r.findings);
    assert!(
        r.findings[0].fix.contains("program_file::place"),
        "the shared function is named: {:?}",
        r.findings
    );
    assert_eq!((r.errors(), r.warnings()), (0, 1));
}

/// The shared function, and a link waived as not a program with a reason, are clean; a waiver without a reason is not.
#[test]
fn c190_passes_the_shared_function_and_a_reasoned_waiver() {
    let shared = "pub fn place(a: &Path, b: &Path) {\n    std::fs::hard_link(a, b).unwrap();\n}\n";
    let waived = "fn lock(a: &Path, b: &Path) {\n    // conformance: not-a-program — a lock file, never run\n    std::fs::hard_link(a, b).unwrap();\n}\n";
    let bare_marker = "fn lock(a: &Path, b: &Path) {\n    // conformance: not-a-program\n    std::fs::hard_link(a, b).unwrap();\n}\n";
    let tree = tree_of(&[
        ("crates/paddock-env/src/program_file.rs", shared),
        ("crates/y/src/lock.rs", waived),
        ("crates/z/src/lock.rs", bare_marker),
    ]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let open: Vec<(&str, usize)> = r
        .findings
        .iter()
        .filter(|f| f.inline_waiver.is_none())
        .map(|f| (f.file.as_str(), f.line))
        .collect();
    assert_eq!(open, vec![("crates/z/src/lock.rs", 3)], "{:?}", r.findings);
}

/// The positive control (ER-33): the host ran the check over its own planted tree and it saw the bare links.
#[test]
fn c190_control_sees_a_bare_hard_link() {
    let tree = tree_of(&[("crates/x/src/lib.rs", "pub fn f() {}\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let record = &r.runs.iter().find(|x| x.record.check == "C190").expect("a run record").record;
    assert!(record.control, "the control found its planted links");
    assert!(record.probes >= 1, "the file was read");
}

/// "Delete the check": it is registered, so the host runs it, and a tree with nothing to read is not a pass.
#[test]
fn c190_is_registered_and_a_tree_with_no_rust_file_is_not_measured() {
    assert!(registry().iter().any(|c| c.id() == "C190"), "C190 is registered");
    let tree = tree_of(&[("docs/other.md", "std::fs::hard_link(a, b);\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    assert!(r.errors() >= 1, "{:?}", r.findings);
    assert!(
        r.findings.iter().all(|f| f.outcome.is_some_and(|o| o.name() == "not-measured")),
        "{:?}",
        r.findings
    );
}

/// This working tree: the check runs over every Rust file and never fails the run (report-only), and the four program sites of
/// decision 283 are gone (the stand-in, `./dev`'s holds, the shim and the Debrief fake).
#[test]
fn live_c190_the_real_tree_runs_and_blocks_nothing() {
    let root = repo_root();
    let r = paddock_testkit::guarded("the Rust C190 over the live tree", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let tree = Tree::open(&root).with_progress(move || progress.tick());
            run_checks_in(&tree, &options(&root, "paddock"), &registry()).unwrap()
        }
    });
    assert_eq!(r.errors(), 0, "report-only: {:?}", r.findings);
    for fixed in [
        "crates/paddock-testkit/src/stand_in.rs",
        "tools/paddock-dev/src/tool_cache.rs",
        "crates/paddock-shim/src/install.rs",
        "apps/debrief/crates/debrief-plugin-host/tests/it/manifests.rs",
    ] {
        assert!(
            !r.findings.iter().any(|f| f.file == fixed && f.inline_waiver.is_none()),
            "{fixed} links a program again: {:?}",
            r.findings
        );
    }
}
