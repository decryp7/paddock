//! C08 (shared release scripts used; release artifacts consistent), ported from the JavaScript host (decision 371): the static part
//! against the JavaScript check's answers on fixture trees (which carry the real shared scripts) and on this working tree; the
//! artifacts part (`--artifacts <folder>`) on folders made here.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::check::repo_root;
use crate::ported::{hold, live_tree_runs, options, tree_of};
use paddock_dev::check::{registry, run_checks};
use std::path::Path;

fn shared(name: &str) -> String {
    std::fs::read_to_string(repo_root().join("conformance/release").join(name)).unwrap()
}

fn with_shared(extra: &[(&str, &str)]) -> tempfile::TempDir {
    let (publish, latest) = (shared("publish.mjs"), shared("latest-json.mjs"));
    let mut files: Vec<(&str, &str)> = vec![
        ("conformance/release/publish.mjs", &publish),
        ("conformance/release/latest-json.mjs", &latest),
    ];
    files.extend_from_slice(extra);
    tree_of(&files)
}

#[test]
fn c08_a_copy_that_differs_only_in_its_comment_header_is_fine_and_a_drifted_one_is_an_error() {
    let publish = shared("publish.mjs");
    let body: String = publish
        .split('\n')
        .skip_while(|l| l.starts_with("#!") || l.starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    let same = format!("#!/usr/bin/env node\n// this app's note\n{body}");
    let crlf = format!("// header\r\n{}", body.replace('\n', "\r\n"));
    let drifted = format!("{body}\nextra();\n");
    let d = with_shared(&[
        ("apps/a/release/publish.mjs", &same),
        ("apps/b/release/publish.mjs", &crlf),
        ("apps/c/release/publish.mjs", &drifted),
        ("apps/c/release/latest-json.mjs", "different();\n"),
        ("apps/d/release/other.mjs", "x"),
    ]);
    hold("c08-copies", "C08", d.path());
    hold("c08-none", "C08", with_shared(&[]).path());
}

fn run(root: &Path, artifacts: &Path, version: Option<&str>) -> Vec<String> {
    let mut o = options("C08", root, "fixture");
    o.config = o.config.with_run_input("artifacts", artifacts.to_str().unwrap());
    if let Some(v) = version {
        o.config = o.config.with_run_input("version", v);
    }
    run_checks(&o, &registry())
        .unwrap()
        .findings
        .iter()
        .map(|f| f.message.clone())
        .collect()
}

fn put(dir: &Path, rel: &str, text: &str) {
    let to = dir.join(rel);
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::write(to, text).unwrap();
}

const LATEST_OK: &str =
    "{\"version\": \"1.2.3\", \"platforms\": {\"darwin-aarch64\": {\"url\": \"https://x/y.tar.gz\", \"signature\": \"sig\"}}}";

#[test]
fn c08_a_complete_artifacts_folder_is_clean() {
    let root = with_shared(&[]);
    let out = tempfile::tempdir().unwrap();
    put(out.path(), "App_1.2.3_x64.dmg", "x");
    put(out.path(), "notes/RELEASE_NOTES.md", "## First launch\n");
    put(out.path(), "latest.json", LATEST_OK);
    assert_eq!(run(root.path(), out.path(), Some("v1.2.3")), Vec::<String>::new());
}

#[test]
fn c08_each_artifact_defect_is_an_error_at_its_file() {
    let root = with_shared(&[]);
    let out = tempfile::tempdir().unwrap();
    put(out.path(), "App_1.2.2_x64.dmg", "x");
    put(out.path(), "App_1.2.3_x64.dmg", "x");
    put(out.path(), "App_1.2.2.txt", "not an installer");
    put(out.path(), "RELEASE_NOTES.md", "no such section\n");
    put(
        out.path(),
        "latest.json",
        "{\"version\": \"1.2.2\", \"platforms\": {\"a\": {\"url\": \"http://x\", \"signature\": \"s\"}, \"b\": {\"url\": \"https://x\"}, \"c\": {\"url\": \"https://x\", \"signature\": \"\"}}}",
    );
    let got = run(root.path(), out.path(), Some("1.2.3"));
    assert_eq!(
        got,
        [
            "App_1.2.2_x64.dmg is version 1.2.2, the release is 1.2.3 (a stale installer from an earlier build)",
            "the release notes have no \"First launch\" section (until the apps are signed)",
            "latest.json says 1.2.2, the release is 1.2.3",
            "a: the url is not https (http://x)",
            "b: no signature",
            "c: no signature",
        ]
    );
}

#[test]
fn c08_an_empty_missing_or_unversioned_artifacts_folder_and_broken_json_are_errors() {
    let root = with_shared(&[]);
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(run(root.path(), empty.path(), Some("1.2.3")), ["the artifacts folder is empty"]);
    let absent = empty.path().join("nope");
    assert!(run(root.path(), &absent, Some("1.2.3"))[0].starts_with("cannot read the artifacts folder: "));
    put(empty.path(), "x.txt", "x");
    assert_eq!(
        run(root.path(), empty.path(), None),
        ["the app version is unknown (--version vX.Y.Z)"]
    );
    let broken = tempfile::tempdir().unwrap();
    put(broken.path(), "latest.json", "{nope");
    let got = run(root.path(), broken.path(), Some("1.2.3"));
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(got[0], "no RELEASE_NOTES.md in the artifacts");
    assert!(got[1].starts_with("latest.json is not valid JSON: "), "{got:?}");
    let none = tempfile::tempdir().unwrap();
    put(none.path(), "RELEASE_NOTES.md", "First Launch\n");
    assert_eq!(run(root.path(), none.path(), Some("1.2.3")), ["no latest.json in the artifacts"]);
}

#[test]
fn live_c08_tree_run_completes() {
    live_tree_runs("C08", "", "paddock");
}
