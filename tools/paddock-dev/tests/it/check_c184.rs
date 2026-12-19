//! C184 (a composite action reads only the expression contexts an action gets): the Rust host over fixture trees, the positive
//! control, a tree with nothing to read and this working tree. Rust only: there is no JavaScript twin.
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
        only: Some(vec!["C184".into()]),
        files: None,
        today: "2026-11-29".into(),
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

/// Run 9416's setup-rust (vars in an input default) and run 9420's build-folder (env in a description).
const INCIDENTS: &str = "name: x\ninputs:\n  endpoint:\n    description: \"the folder ${{ env.PADDOCK_WORKSPACE || github.workspace }}\"\n    default: ${{ vars.PADDOCK_SCCACHE_S3_ENDPOINT }}\nruns:\n  using: composite\n  steps:\n    - shell: bash\n      run: echo\n";
const GOOD: &str = "name: ok\ninputs:\n  b:\n    default: ${{ github.event.inputs.x || 's3' }}\nruns:\n  using: composite\n  steps:\n    - if: runner.os == 'Windows'\n      shell: bash\n      working-directory: ${{ env.PADDOCK_WORKSPACE || github.workspace }}\n      run: echo ${{ inputs.b }}\n";

/// Both incidents are warnings at their lines, never errors (report-only, ER-41), and the fix says how to pass the value in.
#[test]
fn c184_reports_both_incidents_as_warnings() {
    let tree = tree_of(&[(".gitea/actions/a/action.yml", INCIDENTS)]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let got: Vec<(&str, usize)> = r.findings.iter().map(|f| (f.file.as_str(), f.line)).collect();
    assert_eq!(
        got,
        vec![(".gitea/actions/a/action.yml", 4), (".gitea/actions/a/action.yml", 5)],
        "{:?}",
        r.findings
    );
    assert!(r.findings[1].message.contains("`vars`"), "{:?}", r.findings);
    assert!(r.findings[0].fix.contains("with:"), "{:?}", r.findings);
    assert_eq!((r.errors(), r.warnings()), (2, 0));
}

/// The contexts an action gets stay green, `env` in a step field included; a workflow may read `vars`.
#[test]
fn c184_passes_allowed_contexts_and_ignores_workflows() {
    let tree = tree_of(&[
        (".gitea/actions/ok/action.yml", GOOD),
        (
            ".gitea/workflows/w.yml",
            "jobs:\n  a:\n    steps:\n      - run: echo ${{ vars.X }}\n",
        ),
    ]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    assert!(r.findings.is_empty(), "{:?}", r.findings);
}

/// The positive control (ER-33): the host ran the check over its own planted tree and it saw the planted contexts.
#[test]
fn c184_control_sees_its_planted_contexts() {
    let tree = tree_of(&[(".gitea/actions/ok/action.yml", GOOD)]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    let record = &r.runs.iter().find(|x| x.record.check == "C184").expect("a run record").record;
    assert!(record.control, "the control found its planted contexts");
    assert!(record.probes >= 1, "the file was read");
}

/// "Delete the check": it is in the registry, reserved, and runs from the conformance contract; removing it fails here.
#[test]
fn c184_is_registered_reserved_and_listed() {
    assert!(registry().iter().any(|c| c.id() == "C184"), "C184 is not in the registry");
    let root = repo_root();
    assert!(
        std::fs::read_dir(root.join("conformance/reserved")).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("C184-"))
    );
    let ci = std::fs::read_to_string(root.join("conformance/paddock.ci.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&ci).unwrap();
    assert!(
        v["conformance"]["rust"].to_string().contains("C184"),
        "C184 is not in conformance.rust"
    );
}

/// "Delete the files": a whole-tree run that reads no action file did not look at anything, which is never a pass.
#[test]
fn c184_without_an_action_is_not_measured() {
    let tree = tree_of(&[("docs/other.md", "default: ${{ vars.X }}\n")]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    assert!(r.errors() >= 1, "{:?}", r.findings);
    assert!(
        r.findings.iter().all(|f| f.outcome.is_some_and(|o| o.name() == "not-measured")),
        "{:?}",
        r.findings
    );
}

/// An action the YAML reader cannot read was not looked at: not measured, never a pass.
#[test]
fn c184_an_action_that_does_not_parse_is_not_measured() {
    let tree = tree_of(&[
        (".gitea/actions/bad/action.yml", "runs: [\n  steps: x\n"),
        (".gitea/actions/ok/action.yml", GOOD),
    ]);
    let r = run_checks(&options(tree.path(), "fixture"), &registry()).unwrap();
    assert!(r.errors() >= 1, "{:?}", r.findings);
}

/// This working tree: the check runs over every composite action and has no finding (blocking, ER-41). After the composite fix
/// (setup-rust, build-folder) the report is empty.
#[test]
fn live_c184_the_real_actions_read_only_the_contexts_they_get() {
    let root = repo_root();
    let r = paddock_testkit::guarded("the Rust C184 over the live tree", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let tree = Tree::open(&root).with_progress(move || progress.tick());
            run_checks_in(&tree, &options(&root, "paddock"), &registry()).unwrap()
        }
    });
    assert_eq!(r.errors(), 0, "blocking, no error: {:?}", r.findings);
    assert!(r.findings.is_empty(), "a context a composite action does not get: {:?}", r.findings);
}
