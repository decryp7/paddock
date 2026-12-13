//! C171 (Rust tests build absolute paths with `paddock_testkit::path`, never from a Unix-style literal), ported from the JavaScript host
//! (decision 371): the Rust check against the JavaScript check's answers, on fixture repositories (the added-line split reads git) and on
//! this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{git, hold, live_tree_sound, options, rust_answer};
use paddock_dev::check::finding::Severity;
use paddock_dev::check::{registry, run_checks};
use std::path::Path;

fn put(root: &Path, rel: &str, text: &str) {
    let to = root.join(rel);
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::write(to, text).unwrap();
}

/// A clone whose `origin/main` holds `base` and whose HEAD (branch `topic`) holds `topic` on top: the shape of a branch under review.
fn branch(base: &[(&str, &str)], topic: &[(&str, &str)]) -> (tempfile::TempDir, std::path::PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let remote = d.path().join("remote.git");
    std::fs::create_dir_all(&remote).unwrap();
    git(&remote, &["init", "-q", "--bare", "-b", "main"]);
    let work = d.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    for (rel, text) in base {
        put(&work, rel, text);
    }
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "base"]);
    git(&work, &["remote", "add", "origin", remote.to_str().unwrap()]);
    git(&work, &["push", "-q", "origin", "main"]);
    git(&work, &["fetch", "-q", "origin"]);
    git(&work, &["checkout", "-q", "-b", "topic"]);
    for (rel, text) in topic {
        put(&work, rel, text);
    }
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "topic"]);
    (d, work)
}

const OLD: &str = "fn t() {\n    let a = Path::new(\"/srv/old\");\n}\n";
const NEW: &str = "fn t() {\n    let a = Path::new(\"/srv/old\");\n    let b = PathBuf::from(\"/srv/new\");\n}\n";

#[test]
fn c171_a_literal_on_an_added_line_is_an_error_and_an_existing_one_a_warning() {
    let (_d, work) = branch(&[("crates/a/tests/t.rs", OLD)], &[("crates/a/tests/t.rs", NEW)]);
    hold("c171-added", "C171", &work);
}

#[test]
fn c171_each_way_a_literal_is_or_is_not_an_argument_and_each_waiver_and_skip() {
    let all = "fn t() {\n    let a = Path::new(\"/srv/a\");\n    let b = std::path::Path::new(\"/srv/b\");\n    let c = Path::new(abs(\"/srv/c\"));\n    let d = dev_targets_of(\"x\", \"/srv/d\");\n    let e = Path::new(Some(\"/srv/e\"));\n    let f = Path::new(\"relative/f\");\n    let g = Path::new(\"/\");\n    // conformance: abs-path — a Unix case\n    let h = Path::new(\"/srv/h\");\n    let i = Path::new(\"/srv/i\"); // conformance: abs-path — a Unix case\n    // conformance: abs-path\n    let j = Path::new(\"/srv/j\");\n    // conformance: abs-path — spread out by rustfmt\n    let k = dev_targets_of(\n        \"x\",\n        \"/srv/k\",\n    );\n    // Path::new(\"/srv/l\")\n    let m = \"Path::new(\\\"/srv/m\\\")\";\n    let n = my_Path::new(\"/srv/n\");\n    #[cfg(unix)]\n    let o = Path::new(\"/srv/o\");\n    #[cfg(not(windows))]\n    fn p() { Path::new(\"/srv/p\"); }\n}\n";
    let (_d, work) = branch(&[("README.md", "x")], &[("crates/a/tests/t.rs", all)]);
    hold("c171-shapes", "C171", &work);
}

#[test]
fn c171_test_items_of_a_source_file_are_read_and_production_code_and_skipped_paths_are_not() {
    let (_d, work) = branch(
        &[("README.md", "x")],
        &[
            (
                "crates/a/src/lib.rs",
                "fn prod() { let a = Path::new(\"/srv/prod\"); }\n#[cfg(test)]\nmod tests {\n    fn t() { let a = Path::new(\"/srv/in-test\"); }\n}\n",
            ),
            ("crates/a/src/tests.rs", "fn t() { let a = Path::new(\"/srv/tests-rs\"); }\n"),
            ("crates/a/src/thing_test.rs", "fn t() { let a = Path::new(\"/srv/thing-test\"); }\n"),
            (
                "crates/a/src/unix_only.rs",
                "#![cfg(unix)]\n#[cfg(test)]\nmod tests { fn t() { let a = Path::new(\"/dev/null\"); } }\n",
            ),
            ("crates/a/fixtures/f_test.rs", "fn t() { let a = Path::new(\"/srv/fixture\"); }\n"),
            ("crates/a/tests/note.md", "Path::new(\"/srv/md\")\n"),
        ],
    );
    hold("c171-items", "C171", &work);
}

#[test]
fn c171_without_a_readable_base_the_added_lines_are_unknown_a_warning_and_in_ci_a_not_measured_error() {
    let d = tempfile::tempdir().unwrap();
    put(d.path(), "crates/a/tests/t.rs", NEW);
    // Not a repository: no merge base. Rust-only (the JavaScript twin names its own file in the finding).
    let r = rust_answer("C171", d.path(), "fixture");
    let msgs: Vec<String> = r["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["message"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(r["errors"], 0, "{msgs:?}");
    assert!(
        msgs[0].contains("shrink-only rule is not enforced here: no merge base or diff (Command failed: git"),
        "{msgs:?}"
    );
    assert_eq!(msgs.len(), 3, "{msgs:?}");
    let mut o = options("C171", d.path(), "fixture");
    o.ci = Some(true);
    let ci = run_checks(&o, &registry()).unwrap();
    let blocking: Vec<&str> = ci
        .findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .map(|f| f.message.as_str())
        .collect();
    assert_eq!(blocking.len(), 1, "{blocking:?}");
    assert!(
        blocking[0].starts_with("not measured: the added-line block's shrink-only rule cannot be checked"),
        "{blocking:?}"
    );
}

#[test]
fn live_c171_tree_run_is_sound() {
    live_tree_sound("C171");
}
