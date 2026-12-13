//! C07 (release consistency and tag preflight), ported from the JavaScript host (decision 371): the static part against the JavaScript
//! check's answers on fixture trees and on this working tree; the preflight (`--preflight vX.Y.Z`, which the JavaScript check took from
//! its command line) on real git repositories.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{git, hold, live_tree_runs, options, tree_of};
use paddock_dev::check::{registry, run_checks};
use std::path::Path;

const TAURI: &str = "app/src-tauri/tauri.conf.json";
const CARGO: &str = "app/src-tauri/Cargo.toml";
const WF: &str = ".gitea/workflows/release.yml";

#[test]
fn c07_agreeing_versions_and_a_release_job_that_needs_every_gate_are_clean() {
    let d = tree_of(&[
        (TAURI, "{\"version\": \"1.2.3\"}"),
        ("app/package.json", "{\"version\": \"1.2.3\"}"),
        (CARGO, "[package]\nname = \"x\"\nversion = \"1.2.3\"\n"),
        ("CHANGELOG.md", "# Changelog\n\n## [1.2.3] - 2026-01-01\n"),
        (
            WF,
            "jobs:\n  lint:\n    runs-on: x\n  test:\n    needs: [lint]\n    runs-on: x\n  release:\n    needs: [test]\n    runs-on: x\n  after:\n    needs: [release]\n    runs-on: x\n",
        ),
    ]);
    hold("c07-good", "C07", d.path());
}

#[test]
fn c07_differing_versions_a_missing_gate_in_needs_and_a_tree_with_no_version_are_errors() {
    let d = tree_of(&[
        (TAURI, "{\"version\": \"1.2.3\"}"),
        ("app/package.json", "{\"version\": \"1.2.4\"}"),
        (CARGO, "[package]\nversion = \"1.2.5\"\n"),
        (
            WF,
            "jobs:\n  lint:\n    runs-on: x\n  nongate:\n    runs-on: x\n  publish-site:\n    runs-on: x\n  ship:\n    runs-on: x\n    steps:\n      - run: node release/publish.mjs\n  release:\n    needs: [lint]\n    runs-on: x\n",
        ),
        ("paddock.conformance.json", "{\"nonGates\": [\"nongate\"]}"),
    ]);
    hold("c07-bad", "C07", d.path());
    hold("c07-none", "C07", tree_of(&[("a.txt", "x")]).path());
}

fn preflight_repo() -> tempfile::TempDir {
    let d = tree_of(&[(TAURI, "{\"version\": \"1.0.0\"}"), ("README.md", "x")]);
    git(d.path(), &["init", "-q", "-b", "main"]);
    git(d.path(), &["add", "."]);
    git(d.path(), &["commit", "-q", "-m", "release 1.0.0"]);
    git(d.path(), &["tag", "v1.0.0"]);
    d
}

fn preflight(root: &Path, tag: &str) -> Vec<String> {
    let mut o = options("C07", root, "fixture");
    o.config = o.config.with_run_input("preflight", tag);
    run_checks(&o, &registry())
        .unwrap()
        .findings
        .iter()
        .map(|f| f.message.clone())
        .collect()
}

#[test]
fn c07_the_preflight_passes_a_complete_tag_and_names_each_way_a_tag_is_not_ready() {
    let d = preflight_repo();
    assert_eq!(preflight(d.path(), "v1.0.0"), Vec::<String>::new());
    assert_eq!(preflight(d.path(), "1.0.0"), ["1.0.0 is not a vX.Y.Z tag"]);
    assert_eq!(preflight(d.path(), "v9.9.9"), ["tag v9.9.9 does not exist in this checkout"]);
    // The file says 1.0.0, the tag says 1.1.0.
    git(d.path(), &["tag", "v1.1.0"]);
    assert_eq!(preflight(d.path(), "v1.1.0"), [format!("{TAURI} says 1.0.0, the tag says 1.1.0")]);
}

#[test]
fn c07_the_preflight_flags_a_skip_ci_commit_and_a_fix_branch_with_commits_the_tag_lacks() {
    let d = preflight_repo();
    git(d.path(), &["checkout", "-q", "-b", "fix/late"]);
    std::fs::write(d.path().join("fix.txt"), "x").unwrap();
    git(d.path(), &["add", "."]);
    git(d.path(), &["commit", "-q", "-m", "a late fix"]);
    git(d.path(), &["checkout", "-q", "main"]);
    std::fs::write(d.path().join("README.md"), "y").unwrap();
    git(d.path(), &["commit", "-q", "-a", "-m", "release 1.0.1 [skip ci]"]);
    std::fs::write(d.path().join(TAURI), "{\"version\": \"1.0.1\"}").unwrap();
    git(d.path(), &["commit", "-q", "-a", "-m", "bump [skip ci]"]);
    git(d.path(), &["tag", "v1.0.1"]);
    let got = preflight(d.path(), "v1.0.1");
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(
        got[0].starts_with("the tagged commit ") && got[0].ends_with(" is [skip ci]: no run exists for it"),
        "{got:?}"
    );
    assert!(got[1].starts_with("fix/late has 1 commit(s) the tag does not contain ("), "{got:?}");
}

#[test]
fn live_c07_tree_run_completes() {
    live_tree_runs("C07", "", "paddock");
}
