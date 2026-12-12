//! `tests/fixtures/check/harvest/retire.mjs`, the repository side of retiring JavaScript checks after their port (user decision 379), on
//! a temporary repository: it drops the tooling-files.json entries of the retired modules and tests, and only theirs, and adds the
//! checkout-profiles `mention` a golden needs when its text names a path the lean checkout leaves out, once. WP-14 and WP-13 each left
//! both behind and only the push gate found them (C173's stale entries; conformance/test/kept-clone.test.mjs's unexplained mention).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_testkit::TestCommand;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/check/harvest/retire.mjs")
}

const PROFILES: &str = "# header\nexclude lean docs/screenshots reviewed screenshots\nexclude lean apps/*/docs/images diagrams\n\nmention tools/x/old.json an earlier golden\n\nbootstrap tools\n";

fn entry(path: &str) -> Value {
    json!({ "path": path, "site": "tooling file", "reason": "baseline" })
}

/// A repository with the two files the helper edits and two goldens, one naming an excluded path.
fn repo() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let tooling = json!({
        "$comment": "c",
        "review_by": "2026-12-26",
        "allow": [
            entry("conformance/src/checks/C06-key-strip.mjs"),
            entry("conformance/src/checks/C07-release-preflight.mjs"),
            entry("conformance/src/checks/C1-a.mjs"),
            entry("conformance/src/checks/C10-b.mjs"),
            entry("conformance/test/c06-key-strip.test.mjs"),
            entry("conformance/test/c07-release.test.mjs"),
            entry("conformance/test/c1-a.test.mjs"),
            entry("conformance/test/c10-b.test.mjs"),
            entry("conformance/src/util/fs.mjs"),
        ]
    });
    let w = |rel: &str, text: &str| {
        let p = d.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    w(
        "conformance/tooling-files.json",
        &format!("{}\n", serde_json::to_string_pretty(&tooling).unwrap()),
    );
    w("conformance/ci/checkout-profiles.txt", PROFILES);
    w("tools/x/names.json", "{\"files\":[[\"a.ts\",\"see docs/screenshots/x.png\"]]}\n");
    w("tools/x/plain.json", "{\"files\":[[\"a.ts\",\"see docs/screenshotsx\"]]}\n");
    d
}

#[allow(clippy::disallowed_methods, reason = "a test spawns node; it waits for it itself")]
fn retire(root: &Path, args: &[&str]) -> String {
    let out = TestCommand::new("node")
        .arg(script())
        .arg(root)
        .args(args)
        .output()
        .expect("node must be installed: the helper cannot be measured without it (ER-33)");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
}

fn paths(root: &Path) -> Vec<String> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(root.join("conformance/tooling-files.json")).unwrap()).unwrap();
    v["allow"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn it_drops_the_retired_twins_entries_and_adds_the_goldens_mention_once() {
    let d = repo();
    let args = [
        "--golden",
        "tools/x/names.json",
        "--golden",
        "tools/x/plain.json",
        "C06",
        "C1",
        "C99",
    ];
    let said = retire(d.path(), &args);

    // The module and test of C06 and C1 go; C07, C10 (not C1) and a util stay, in order.
    assert_eq!(
        paths(d.path()),
        [
            "conformance/src/checks/C07-release-preflight.mjs",
            "conformance/src/checks/C10-b.mjs",
            "conformance/test/c07-release.test.mjs",
            "conformance/test/c10-b.test.mjs",
            "conformance/src/util/fs.mjs",
        ]
    );
    assert!(said.contains("C99: no entry in conformance/tooling-files.json"), "{said}");

    // A mention for the golden that names docs/screenshots, after the last mention; none for the look-alike.
    let profiles = std::fs::read_to_string(d.path().join("conformance/ci/checkout-profiles.txt")).unwrap();
    let mention = "mention tools/x/names.json a frozen copy of source files whose text names docs/screenshots; the frozen-tree test writes them to a temporary folder and reads no folder of the checkout";
    assert_eq!(
        profiles,
        PROFILES.replace(
            "mention tools/x/old.json an earlier golden\n",
            &format!("mention tools/x/old.json an earlier golden\n{mention}\n")
        )
    );
    assert!(said.contains("tools/x/plain.json: no mention needed"), "{said}");

    // Run again: nothing more to drop, and the mention is not repeated.
    let again = retire(d.path(), &args);
    assert_eq!(
        std::fs::read_to_string(d.path().join("conformance/ci/checkout-profiles.txt")).unwrap(),
        profiles
    );
    assert!(
        again.contains("C06: no entry") && again.contains("tools/x/names.json: no mention needed"),
        "{again}"
    );
}

#[allow(clippy::disallowed_methods, reason = "a test spawns node; it waits for it itself")]
#[test]
fn a_word_that_is_not_a_check_id_is_refused_and_nothing_is_written() {
    let d = repo();
    let before = std::fs::read_to_string(d.path().join("conformance/tooling-files.json")).unwrap();
    let out = TestCommand::new("node")
        .arg(script())
        .arg(d.path())
        .arg("key-strip")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("not a check id: key-strip"));
    assert_eq!(
        std::fs::read_to_string(d.path().join("conformance/tooling-files.json")).unwrap(),
        before
    );
}
