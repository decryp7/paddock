//! C191 (a probe whose failure cannot reach the log, decision 291): fixture trees for every flagged and every allowed form, the positive
//! control, the "check deleted" and "nothing to read" tests (ER-33), and this working tree. Rust only: no JavaScript twin.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::check::{LIVE_STALL, repo_root};
use paddock_dev::check::tree::Tree;
use paddock_dev::check::{RunOptions, registry, run_checks, run_checks_in};
use std::path::Path;

fn options(root: &Path) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::bare("fixture"),
        scope: None,
        only: Some(vec!["C191".into()]),
        files: None,
        today: "2026-12-06".into(),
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

/// The findings of a fixture tree as (file, line), and its error and warning counts.
fn found(files: &[(&str, &str)]) -> (Vec<(String, usize)>, usize, usize) {
    let tree = tree_of(files);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    let got = r.findings.iter().map(|f| (f.file.clone(), f.line)).collect();
    (got, r.errors(), r.warnings())
}

/// Each flagged form, one fixture each: red, as an error (blocking since its first green run on the real tree, 2026-12-16; ER-41).
#[test]
fn c191_flags_every_form_as_an_error() {
    let forms: [(&str, &str, usize); 9] = [
        ("scripts/a.sh", "if ! df /x 2>/dev/null; then :; fi\n", 1),
        ("scripts/a.sh", "free=\"$(df /x 2>/dev/null)\"\n", 1),
        ("scripts/a.sh", "df /x 2>/dev/null && echo up\n", 1),
        ("scripts/a.sh", "df /x 2>/dev/null\nrc=$?\n", 1),
        ("conformance/release/a.sh", "if git fetch &>/dev/null; then :; fi\n", 1),
        (
            ".gitea/actions/a/action.yml",
            "runs:\n  steps:\n    - run: |\n        if ! df /x 2>/dev/null; then exit 1; fi\n",
            4,
        ),
        (
            "tools/t/src/lib.rs",
            "pub fn a() {\n    let o = c.output().unwrap();\n    let _s = o.stdout;\n}\n",
            2,
        ),
        ("crates/t/src/lib.rs", "pub fn a() -> bool {\n    c.status().ok().is_some()\n}\n", 2),
        ("crates/t/src/lib.rs", "pub fn a() {\n    let _ = c.status();\n}\n", 2),
    ];
    for (file, text, line) in forms {
        let (got, errors, warnings) = found(&[(file, text)]);
        assert_eq!(got, vec![(file.to_string(), line)], "{file}: {text}");
        assert_eq!((errors, warnings), (1, 0), "{file}: {text}");
    }
}

/// Each allowed form, one fixture each: green. Includes the waiver and the shared `probe` and `probe_failure`.
#[test]
fn c191_passes_every_allowed_form() {
    let allowed: [(&str, &str); 10] = [
        ("scripts/a.sh", "rm -f /x 2>/dev/null\n"),
        ("scripts/a.sh", "df /x 2>/dev/null || true\n"),
        (
            "scripts/a.sh",
            "# probe-quiet: the volume may not exist yet\nif ! df /x 2>/dev/null; then :; fi\n",
        ),
        (
            "scripts/a.sh",
            "free=\"$(df /x 2>/dev/null)\" # probe-quiet: empty is handled below\n",
        ),
        ("scripts/a.sh", "probe \"df\" df -P /x\n"),
        ("scripts/a.sh", "if command -v jq 2>/dev/null; then :; fi\n"),
        ("docs/a.sh", "if ! df /x 2>/dev/null; then :; fi\n"),
        (
            "crates/t/src/lib.rs",
            "pub fn a() {\n    // probe-quiet: best effort, the caller logs\n    let _ = c.status();\n}\n",
        ),
        (
            "crates/t/src/lib.rs",
            "pub fn a() {\n    let ran = r();\n    let _ = c.status();\n    probe_failure(\"x\", &ran);\n}\n",
        ),
        ("crates/t/tests/it/a.rs", "pub fn a() {\n    let _ = c.status();\n}\n"),
    ];
    for (file, text) in allowed {
        // A second file that is read keeps the run from being "nothing to read" when the fixture itself is skipped.
        let (got, errors, warnings) = found(&[(file, text), ("scripts/ok.sh", "echo ok\n")]);
        assert!(got.is_empty(), "{file}: {text}: {got:?}");
        assert_eq!((errors, warnings), (0, 0));
    }
}

/// A waiver with no reason waives nothing and is a finding itself, in shell and in Rust.
#[test]
fn c191_a_waiver_without_a_reason_is_a_finding() {
    let (got, _, _) = found(&[("scripts/a.sh", "# probe-quiet:\nif ! df /x 2>/dev/null; then :; fi\n")]);
    assert_eq!(got, vec![("scripts/a.sh".to_string(), 1), ("scripts/a.sh".to_string(), 2)]);
    let (got, _, _) = found(&[(
        "crates/t/src/lib.rs",
        "pub fn a() {\n    // probe-quiet:\n    let _ = c.status();\n}\n",
    )]);
    assert_eq!(
        got,
        vec![("crates/t/src/lib.rs".to_string(), 2), ("crates/t/src/lib.rs".to_string(), 3)]
    );
}

/// The positive control (ER-33): the host ran the check over its own planted tree, saw every flagged form and none of the allowed ones.
/// Deleting the check removes its run record, so this fails.
#[test]
fn c191_control_sees_every_flagged_form_and_the_check_is_registered() {
    let tree = tree_of(&[("scripts/a.sh", "echo ok\n")]);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    let record = &r
        .runs
        .iter()
        .find(|x| x.record.check == "C191")
        .expect("C191 is registered and ran")
        .record;
    assert!(record.control, "the control found its planted sites and no allowed one");
    assert!(record.probes >= 1, "the file was read");
}

/// "Delete the files": a whole-tree run that reads no shell, workflow or Rust file did not look at anything, which is never a pass.
#[test]
fn c191_without_a_file_to_read_is_not_measured() {
    let tree = tree_of(&[("docs/other.md", "df 2>/dev/null\n")]);
    let r = run_checks(&options(tree.path()), &registry()).unwrap();
    assert!(r.errors() >= 1, "{:?}", r.findings);
    assert!(
        r.findings.iter().all(|f| f.outcome.is_some_and(|o| o.name() == "not-measured")),
        "{:?}",
        r.findings
    );
}

/// A script that does not parse is reported as not read, never as clean.
#[test]
fn c191_a_script_the_parser_cannot_read_says_so() {
    let (got, errors, warnings) = found(&[("scripts/a.sh", "if df /x 2>/dev/null; then\n")]);
    assert!(errors + warnings >= 1 && !got.is_empty(), "{got:?}");
}

/// This working tree: the check runs over every file and finds nothing (it blocks since 2026-12-16; the fixes and the reasoned `probe-quiet`
/// waivers are in the sources).
#[test]
fn live_c191_the_real_tree_is_clean() {
    let root = repo_root();
    let r = paddock_testkit::guarded("the Rust C191 over the live tree", LIVE_STALL, {
        let root = root.clone();
        move |progress| {
            let tree = Tree::open(&root).with_progress(move || progress.tick());
            run_checks_in(&tree, &options(&root), &registry()).unwrap()
        }
    });
    assert!(r.findings.is_empty(), "C191 blocks: {:?}", r.findings);
}
