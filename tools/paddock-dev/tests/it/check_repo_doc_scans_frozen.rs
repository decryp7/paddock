//! The real-tree golden of the repository and workflow checks of WP-13 (C06, C114, C116, C117, C167, C172), ported from the JavaScript
//! host (decision 371): `tests/fixtures/check/repo-doc-tree.json` holds the files of this repository those checks read and the answer the
//! JavaScript host gave over them as `paddock` at the port's base (bd9b8950f). It was made by
//! `tests/fixtures/check/harvest/freeze-repo-doc-scans.mjs`, which also proved the frozen answer equal to the answer over the real tree.
//! The frozen copy is a git checkout with every file added, as there (C114 and C116 list the files through git). It never changes with
//! the repository, so comparing with it cannot fail for a later change; the live tree is held sound by each check's own `live_` test.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{git, shared_part};
use crate::recorded::normal;
use paddock_dev::check::{RunOptions, registry, run_checks};
use serde_json::Value;

#[test]
fn the_frozen_real_tree_of_the_repo_and_workflow_checks_answers_as_the_javascript_host_did() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/check/repo-doc-tree.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let files = v["files"].as_array().unwrap();
    assert!(files.len() > 100, "the frozen tree has its files");
    let run = &v["runs"][0];
    let tree = tempfile::tempdir().unwrap();
    for f in files {
        let to = tree.path().join(f[0].as_str().unwrap());
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, f[1].as_str().unwrap()).unwrap();
    }
    git(tree.path(), &["init", "-q"]);
    git(tree.path(), &["add", "."]);
    let only: Vec<String> = run["only"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect();
    assert_eq!(only, ["C06", "C114", "C116", "C117", "C167", "C172"]);
    let opts = RunOptions {
        root: tree.path().to_path_buf(),
        config: paddock_dev::check::config::Config::load(tree.path(), Some("paddock")).unwrap(),
        scope: None,
        only: Some(only),
        files: None,
        today: "2026-12-12".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
    };
    let got = normal(&shared_part(&run_checks(&opts, &registry()).unwrap().json()));
    let want = normal(&shared_part(&run["js"]));
    assert_eq!(
        got["findings"], want["findings"],
        "the Rust checks differ from the JavaScript answer"
    );
    assert_eq!(got, want);
    assert!(
        !want["findings"].as_array().unwrap().is_empty(),
        "the golden holds the real findings"
    );
}
