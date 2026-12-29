//! C58 (the copies register, `docs/known-copies.toml`, rule 55) on fixture repositories: the paths and the markers through the check host,
//! and the delete-by warning through real tags (the in-memory control has no git, so this is where the tag reading is measured).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::check::finding::Severity;
use paddock_dev::check::outcome::Outcome;
use paddock_dev::check::{RunOptions, registry, run_checks};
use std::path::Path;
use std::process::Command;

const REGISTER: &str = "version = 1\n\
[[mechanism]]\nid = \"m\"\ntitle = \"t\"\ncanonical = \"c\"\npaths = [\"crates/c/src/**\"]\nstatus = \"built\"\nmarker = \"COPY-OF-M\"\n\
  [[mechanism.copy]]\n  paths = [\"apps/a/src/m.rs\"]\n  owner = \"a\"\n  delete_by = \"a-v1.2.0\"\n";

fn git(root: &Path, args: &[&str]) {
    #[expect(clippy::disallowed_methods, reason = "git on a repository of the test; the test waits for it")]
    let st = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(st.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&st.stderr));
}

fn write(root: &Path, rel: &str, text: &str) {
    let to = root.join(rel);
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::write(to, text).unwrap();
}

/// A repository holding `files`, committed, with the given tags.
fn tree(files: &[(&str, &str)], tags: &[&str]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for (p, t) in files {
        write(d.path(), p, t);
    }
    git(d.path(), &["init", "-q", "-b", "main"]);
    git(d.path(), &["add", "."]);
    git(d.path(), &["commit", "-q", "-m", "base"]);
    for t in tags {
        git(d.path(), &["tag", t]);
    }
    d
}

fn run(root: &Path) -> paddock_dev::check::RunResult {
    let o = RunOptions {
        only: Some(vec!["C58".into()]),
        config: paddock_dev::check::config::Config::bare("fixture"),
        root: root.to_path_buf(),
        scope: None,
        files: None,
        today: "2026-12-15".into(),
        base_ref: Some("main".into()),
        ci: Some(false),
        main_run: false,
    };
    run_checks(&o, &registry()).unwrap()
}

const GOOD: [(&str, &str); 3] = [
    ("docs/known-copies.toml", REGISTER),
    ("crates/c/src/lib.rs", "pub fn m() {}\n"),
    ("apps/a/src/m.rs", "// COPY-OF-M\n"),
];

#[test]
fn a_complete_register_has_no_finding() {
    let d = tree(&GOOD, &["a-v1.1.0"]);
    assert!(run(d.path()).findings.is_empty());
}

/// The delete-by tag reached is a warning only, from a real tag; the same tree without the tag, and a tag of another owner, give none.
#[test]
fn a_reached_delete_by_tag_is_a_warning_and_never_an_error() {
    let d = tree(&GOOD, &["a-v1.2.0"]);
    let r = run(d.path());
    assert_eq!(
        r.findings.len(),
        1,
        "{:?}",
        r.findings.iter().map(|f| &f.message).collect::<Vec<_>>()
    );
    assert_eq!(r.findings[0].severity, Severity::Warn);
    assert!(
        r.findings[0].message.contains("a-v1.2.0 and the tag a-v1.2.0 exists") || r.findings[0].message.contains("tag a-v1.2.0 exists")
    );
    assert!(run(tree(&GOOD, &["b-v9.0.0", "v9.0.0"]).path()).findings.is_empty());
}

/// Each signal hidden on a real tree: a canonical file gone, a copy's files gone, a marked file with no entry.
#[test]
fn a_missing_canonical_a_gone_copy_and_an_unregistered_marked_file_are_errors() {
    let no_canonical = tree(&[GOOD[0], GOOD[2]], &[]);
    let r = run(no_canonical.path());
    assert_eq!(r.findings.len(), 1);
    assert_eq!(r.findings[0].severity, Severity::Error);
    assert!(
        r.findings[0].message.contains("matches no tracked file"),
        "{}",
        r.findings[0].message
    );
    let no_copy = tree(&[GOOD[0], GOOD[1]], &[]);
    let r = run(no_copy.path());
    assert!(
        r.findings.len() == 1 && r.findings[0].message.contains("leaves with its files"),
        "{:?}",
        r.findings
    );
    let mut with_new = GOOD.to_vec();
    with_new.push(("apps/b/src/new.rs", "// COPY-OF-M\n"));
    let r = run(tree(&with_new, &[]).path());
    assert!(
        r.findings.len() == 1 && r.findings[0].file == "apps/b/src/new.rs",
        "{:?}",
        r.findings
    );
}

/// A register that does not read is one check-broken finding, never a pass (ER-33); a missing one too.
#[test]
fn a_register_that_cannot_be_read_is_check_broken() {
    for files in [
        vec![
            ("docs/known-copies.toml", "version = 1\n[[mechanism]]\nid = \"m\"\n"),
            ("a.txt", "x"),
        ],
        vec![("a.txt", "x")],
    ] {
        let d = tree(&files, &[]);
        let r = run(d.path());
        assert_eq!(r.findings.len(), 1);
        assert!(
            r.findings[0].unwaivable && r.findings[0].message.contains("the check cannot look"),
            "{:?}",
            r.findings[0]
        );
    }
}

/// Git can't list the tags: a tag that was reached would not be seen, so the check does not pass.
#[test]
fn tags_that_cannot_be_read_are_not_measured() {
    let d = tree(&GOOD, &["a-v1.2.0"]);
    std::fs::write(d.path().join(".git/packed-refs"), "no list of refs\n").unwrap();
    let r = run(d.path());
    let said: Vec<_> = r.findings.iter().map(|f| (f.outcome, f.message.as_str())).collect();
    assert!(
        matches!(said[..], [(Some(Outcome::NotMeasured), says)] if says.contains("the tags can't be read")),
        "{said:?}"
    );
}
