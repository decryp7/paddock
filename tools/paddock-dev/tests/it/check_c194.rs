//! C194 (a `./dev` call in CI keeps its stderr): the Rust host over fixture trees, the positive control, a tree with nothing to read, and the
//! live tree, which must hold zero findings (decision 375). Rust only: there is no JavaScript twin.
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
        only: Some(vec!["C194".into()]),
        files: None,
        today: "2026-12-13".into(),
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

/// A discarded stderr on a `./dev` call in a CI script or a workflow step is an error at its line, and blocks.
#[test]
fn c194_fails_a_dev_call_that_discards_stderr_in_a_script_and_in_a_workflow() {
    let script = "#!/usr/bin/env bash\nset -e\nfleet=$(bash ./dev ci host-tools macOS 2>/dev/null) || fleet=\n";
    let workflow = "jobs:\n  a:\n    steps:\n      - run: |\n          ./dev ci x 2>/dev/null\n";
    let tree = tree_of(&[("conformance/ci/b.sh", script), (".gitea/workflows/w.yml", workflow)]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let got: Vec<(&str, usize)> = r.findings.iter().map(|f| (f.file.as_str(), f.line)).collect();
    assert_eq!(
        got,
        vec![(".gitea/workflows/w.yml", 5), ("conformance/ci/b.sh", 3)],
        "{:?}",
        r.findings
    );
    assert_eq!(r.errors(), 2, "a gate, not a warning: {:?}", r.findings);
}

/// The same calls with the stderr kept, or another command with the discard, are clean.
#[test]
fn c194_passes_calls_that_keep_their_stderr() {
    let script = "#!/usr/bin/env bash\n./dev ci x >/dev/null\n./dev ci y 2>\"$log\"\nrm -f z 2>/dev/null\n";
    let tree = tree_of(&[("conformance/ci/a.sh", script)]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    assert!(r.findings.is_empty(), "{:?}", r.findings);
}

/// The positive control (ER-33): the host ran the check over its own planted tree and it saw the planted discards.
#[test]
fn c194_control_sees_a_discarded_stderr() {
    let tree = tree_of(&[("conformance/ci/a.sh", "echo ok\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let record = &r.runs.iter().find(|x| x.record.check == "C194").expect("a run record").record;
    assert!(record.control, "the control found its planted discards");
    assert!(record.probes >= 1, "the file was read");
}

/// "Delete the files": a whole-tree run that reads no CI script or workflow did not look at anything, which is never a pass.
#[test]
fn c194_without_a_script_or_workflow_is_not_measured() {
    let tree = tree_of(&[("docs/other.md", "./dev ci x 2>/dev/null\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    assert!(r.errors() >= 1, "{:?}", r.findings);
    assert!(
        r.findings.iter().all(|f| f.outcome.is_some_and(|o| o.name() == "not-measured")),
        "{:?}",
        r.findings
    );
}

/// This working tree: zero findings. The check lands with none (decision 375: no report-only phase with open findings).
#[test]
fn live_c194_no_dev_call_in_ci_discards_its_stderr() {
    let root = repo_root();
    let r = paddock_testkit::guarded("the Rust C194 over the live tree", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let tree = Tree::open(&root).with_progress(move || progress.tick());
            run_checks_in(&tree, &options(&root, "paddock"), &registry()).unwrap()
        }
    });
    assert_eq!(r.errors(), 0, "{:?}", r.findings);
    assert_eq!(r.warnings(), 0, "{:?}", r.findings);
}
