//! C110 (recorded fixtures hold no real identity), ported from the JavaScript host (decision 371): the Rust check against the JavaScript
//! check's answers, on fixture trees and on this working tree, and where the JavaScript answer was blind, the Rust one is "not measured".
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{git, hold, live_tree_sound, rust_answer, tree_of};

fn tracked(files: &[(&str, &str)]) -> tempfile::TempDir {
    let d = tree_of(files);
    git(d.path(), &["init", "-q"]);
    git(d.path(), &["add", "."]);
    d
}

#[test]
fn c110_a_fixture_with_a_real_identity_is_an_error_and_the_rest_are_not() {
    let d = tracked(&[
        (
            "tools/x/tests/bad/run.json",
            r#"{"actor": {"full_name": "Jane Doe", "email": "j@corp.net"}, "jobs": [{"runner_name": "box-9"}]}"#,
        ),
        (
            "tools/x/tests/good/run.json",
            r#"{"actor": {"full_name": "Example User", "email": "u@example.com"}}"#,
        ),
        ("tools/x/src/data.json", r#"{"full_name": "Jane Doe"}"#),
        ("apps/a/fixtures/h.json", r#"{"hostname": "mac-mini"}"#),
        ("tools/x/tests/broken.json", "{ not json"),
        ("tools/x/tests/lines.json", "{\"login\": \"jdoe\"}\n{\"login\": \"jdoe\"}\n"),
        ("tools/paddock-dev/tests/ci-runs/run-7880-jobs.json", r#"{"runner_name": "box-9"}"#),
        ("tools/x/tests/n.txt", r#"{"login": "jdoe"}"#),
    ]);
    hold("c110-identities", "C110", d.path());
}

#[test]
fn c110_a_folder_that_is_not_a_git_checkout_has_nothing_to_check() {
    let d = tree_of(&[("tools/x/tests/bad/run.json", r#"{"login": "jdoe"}"#)]);
    hold("c110-not-git", "C110", d.path());
}

#[test]
fn c110_a_git_failure_inside_a_checkout_is_not_measured_not_a_pass() {
    let d = tracked(&[("tools/x/tests/bad/run.json", r#"{"login": "jdoe"}"#)]);
    std::fs::write(d.path().join(".git/index"), "not an index").unwrap();
    let r = rust_answer("C110", d.path(), "fixture");
    // The engine's own listing of tracked files fails the same way (check FILES); the check names it in its own words too.
    let own = r["findings"].as_array().unwrap().iter().find(|f| f["check"] == "C110").unwrap();
    assert!(
        own["message"].as_str().unwrap().starts_with("not measured: git could not list"),
        "{r}"
    );
    assert_eq!(
        (own["unwaivable"].clone(), own["outcome"].clone()),
        (true.into(), "not-measured".into()),
        "{r}"
    );
}

#[test]
fn c110_a_tracked_fixture_that_cannot_be_read_is_not_measured_not_skipped() {
    let d = tracked(&[("tools/x/tests/gone.json", r#"{"login": "user"}"#), ("tools/x/tests/ok.json", "{}")]);
    std::fs::remove_file(d.path().join("tools/x/tests/gone.json")).unwrap();
    let r = rust_answer("C110", d.path(), "fixture");
    assert_eq!(r["errors"], 1, "{r}");
    assert!(r["findings"][0]["message"].as_str().unwrap().contains("gone.json"), "{r}");
    assert_eq!(r["findings"][0]["outcome"], "not-measured", "{r}");
}

#[test]
fn live_c110_tree_run_is_sound() {
    live_tree_sound("C110");
}
