//! C111 (workflows and actions parse as YAML), ported from the JavaScript host (decision 371): the Rust check against the JavaScript
//! check's answers, on fixture trees and on this working tree. The message of a YAML syntax error is the Rust parser's, so the case with
//! one is held by its position and severity only (below), not by `hold`.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold_as, live_tree_sound, rust_answer, tree_of};

const GOOD: &str = "name: ci\non: push\njobs:\n  a:\n    runs-on: x\n    steps:\n      - run: echo hi\n        if: ${{ !cancelled() }}\n";
const BANG: &str = "name: ci\non: push\njobs:\n  a:\n    runs-on: x\n    steps:\n      - run: echo hi\n        if: !cancelled()\n";

#[test]
fn c111_files_that_parse_pass() {
    let d = tree_of(&[
        (".gitea/workflows/ci.yml", GOOD),
        (
            ".gitea/actions/x/action.yml",
            "name: x\nruns:\n  using: composite\n  steps:\n    - run: echo\n      shell: bash\n      if: '!cancelled()'\n",
        ),
        (".gitea/workflows/not-a-workflow.txt", "a: [1\n"),
    ]);
    hold_as("c111-good", "C111", d.path(), "paddock");
}

#[test]
fn c111_an_unquoted_bang_and_a_duplicate_key_are_errors_in_workflows_and_nested_actions() {
    let d = tree_of(&[
        (".gitea/workflows/b.yaml", BANG),
        (".gitea/actions/deep/er/action.yml", "x: 1\nx: 2\n"),
        (".gitea/workflows/ok.yml", GOOD),
    ]);
    hold_as("c111-bad", "C111", d.path(), "paddock");
}

#[test]
fn c111_a_syntax_error_is_one_error_at_its_file() {
    let d = tree_of(&[(".gitea/workflows/a.yml", "a: [1\n"), (".gitea/workflows/ok.yml", GOOD)]);
    let r = rust_answer("C111", d.path(), "paddock");
    let f = r["findings"].as_array().unwrap();
    assert_eq!(f.len(), 1, "{r}");
    assert_eq!(f[0]["file"], ".gitea/workflows/a.yml");
    assert_eq!(f[0]["severity"], "error");
    assert!(f[0]["line"].as_u64().unwrap() >= 1);
}

#[test]
fn c111_a_tree_with_nothing_to_parse_is_check_broken_not_a_pass() {
    hold_as("c111-none", "C111", tree_of(&[("README.md", "x")]).path(), "paddock");
}

#[test]
fn live_c111_tree_run_is_sound() {
    live_tree_sound("C111");
}
