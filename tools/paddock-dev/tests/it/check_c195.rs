//! C195 (the npm audit exceptions, `scripts/npm-audit-allow.json`, only shrink): the growth test of the script `dev audit npm` replaced
//! (user decision 379), on fixture repositories whose merge base is `main`. The Rust test of the same thing cannot resolve a base against the
//! real remote (ER-14), so the check measures it and these trees hold its answers.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::check::finding::BaseFinding;
use paddock_dev::check::{RunOptions, registry, run_checks};
use std::path::Path;
use std::process::Command;

const FILE: &str = "scripts/npm-audit-allow.json";

fn entry(id: &str, approved: &str) -> String {
    format!(r#"{{"id":"{id}","reason":"build tool only","approvedBy":"user","approved":"{approved}"}}"#)
}

fn list(es: &[String]) -> String {
    format!(r#"{{"allow":[{}]}}"#, es.join(","))
}

fn write(root: &Path, text: &str) {
    let to = root.join(FILE);
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::write(to, text).unwrap();
}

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

/// A repository whose merge base (`main`) has the list `base` and whose `topic` commit has `now`.
fn tree(base: &str, now: &str) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), base);
    git(d.path(), &["init", "-q", "-b", "main"]);
    git(d.path(), &["add", "."]);
    git(d.path(), &["commit", "-q", "-m", "base"]);
    git(d.path(), &["checkout", "-q", "-b", "topic"]);
    write(d.path(), now);
    git(d.path(), &["commit", "-q", "-a", "--allow-empty", "-m", "topic"]);
    d
}

fn run(root: &Path, base: &str) -> paddock_dev::check::RunResult {
    run_in(root, base, false)
}

fn run_in(root: &Path, base: &str, ci: bool) -> paddock_dev::check::RunResult {
    let o = RunOptions {
        only: Some(vec!["C195".into()]),
        config: paddock_dev::check::config::Config::bare("fixture"),
        root: root.to_path_buf(),
        scope: None,
        files: None,
        today: "2026-11-20".into(),
        base_ref: Some(base.into()),
        ci: Some(ci),
        main_run: false,
    };
    run_checks(&o, &registry()).unwrap()
}

#[test]
fn a_new_id_and_a_changed_approval_day_are_growth() {
    let a = entry("GHSA-aaaa-bbbb-cccc", "2026-11-18");
    let base = list(std::slice::from_ref(&a));
    for (what, now) in [
        ("a new id", list(&[a.clone(), entry("GHSA-zzzz-zzzz-zzzz", "2026-11-18")])),
        ("a changed approval day", list(&[entry("GHSA-aaaa-bbbb-cccc", "2026-11-19")])),
    ] {
        let d = tree(&base, &now);
        let r = run(d.path(), "main");
        assert_eq!(
            r.findings.len(),
            1,
            "{what}: {:?}",
            r.findings.iter().map(|f| &f.message).collect::<Vec<_>>()
        );
        let f = &r.findings[0];
        assert!(
            f.unwaivable && f.base == Some(BaseFinding::Growth) && f.file == FILE,
            "{what}: {f:?}"
        );
        assert!(f.message.contains("the exception list grew: 1 entry is"), "{what}: {}", f.message);
    }
}

#[test]
fn removing_an_entry_and_rewording_one_are_not_growth() {
    let a = entry("GHSA-aaaa-bbbb-cccc", "2026-11-18");
    let base = list(std::slice::from_ref(&a));
    for now in [list(&[]), list(&[a.replace("build tool only", "other words")]), base.clone()] {
        let d = tree(&base, &now);
        let r = run(d.path(), "main");
        assert!(
            r.findings.is_empty(),
            "{:?}",
            r.findings.iter().map(|f| &f.message).collect::<Vec<_>>()
        );
    }
}

/// An exception for a known security hole that comes back by a pure revert needs the user all the same (ER-41).
#[test]
fn a_revert_brings_no_exception_back() {
    let a = list(&[entry("GHSA-aaaa-bbbb-cccc", "2026-11-18")]);
    let d = tree(&a, &list(&[]));
    git(d.path(), &["checkout", "-q", "main"]);
    git(d.path(), &["merge", "-q", "--ff-only", "topic"]);
    git(d.path(), &["checkout", "-q", "-b", "undo"]);
    git(d.path(), &["revert", "--no-edit", "HEAD"]);
    let r = run(d.path(), "main");
    assert_eq!(r.findings.len(), 1, "{:?}", r.findings);
    assert_eq!(r.findings[0].base, Some(BaseFinding::Growth));
}

#[test]
fn a_base_that_cannot_be_found_is_not_measured_never_an_empty_list() {
    let a = list(&[entry("GHSA-aaaa-bbbb-cccc", "2026-11-18")]);
    let d = tree(&a, &a);
    let r = run_in(d.path(), "no-such-branch", true);
    assert_eq!(
        r.findings.len(),
        1,
        "{:?}",
        r.findings.iter().map(|f| &f.message).collect::<Vec<_>>()
    );
    assert_eq!(
        r.findings[0].outcome.map(|o| o.name()),
        Some("not-measured"),
        "{}",
        r.findings[0].message
    );
    let outside_ci = run(d.path(), "no-such-branch");
    assert!(
        outside_ci
            .findings
            .iter()
            .all(|f| f.severity != paddock_dev::check::finding::Severity::Error),
        "outside CI it only warns"
    );
}

#[test]
fn a_list_that_is_missing_or_broken_is_check_broken() {
    let d = tempfile::tempdir().unwrap();
    let r = run(d.path(), "main");
    assert_eq!(r.findings.len(), 1);
    assert_eq!(r.findings[0].outcome.map(|o| o.name()), Some("check-broken"));
    write(d.path(), r#"{"allow":[{"id":"nope"}]}"#);
    let r = run(d.path(), "main");
    assert_eq!(r.findings[0].outcome.map(|o| o.name()), Some("check-broken"));
    assert!(r.findings[0].message.contains("broken"), "{}", r.findings[0].message);
}
