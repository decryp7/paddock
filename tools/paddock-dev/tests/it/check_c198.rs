//! C198 (an accepted ADR's decision changes only by an amendment or a superseding ADR; ER-6, user decisions 761 and 762) on fixture
//! repositories whose merge base is `main`. One template per machine (rule 102: `git_fixture::template`, copied per test with
//! `copy_tree`) holds a family ADR, a proposed one, an app ADR with Dyno's `NNNN-amendments.md`, and a real ADR copied from this
//! repository (ADR 0127, the positive control on real input: red when its Decision is edited, green with an amendment). Each test copies
//! it, writes its change and commits it on `topic` (three git starts).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::check::finding::BaseFinding;
use paddock_dev::check::{RunOptions, registry, run_checks};
use paddock_testkit::git_fixture;
use std::path::{Path, PathBuf};
use std::process::Command;

const ADR_0125: &str = "docs/adr/0125-tests-always-run.md";
const ACCEPTED: &str = "# 0125. Tests always run\n\n- Status: **Accepted** 2026-11-27 by the user: **D1 = stays excluded permanently**.\n- Date: 2026-11-27\n\n## Decision\n\n- **D1 = permanent exclusion plus (e).** paddock-dev is never reused by the test cache.\n\n## Work packages\n\nWP-1.\n";
const PROPOSED: &str = "docs/adr/0126-p.md";
const DYNO: &str = "apps/dyno/docs/adr/0027-x.md";
const DYNO_AMENDMENTS: &str = "apps/dyno/docs/adr/0027-amendments.md";
const DYNO_ADR: &str = "# 27. X\n\n- Status: Accepted (2026-11-01)\n\n## Decision\n\nDyno decides X.\n";
/// A real accepted ADR of this repository, copied at build time.
const REAL: &str = "docs/adr/0127-a-file-watcher-test-asserts-what-the-watch-promises-the-logic-on-the-fake-source-the-os-watch-in-one-smoke-test-per-os-in-a-quiet-lane.md";
const REAL_TEXT: &str = include_str!(
    "../../../../docs/adr/0127-a-file-watcher-test-asserts-what-the-watch-promises-the-logic-on-the-fake-source-the-os-watch-in-one-smoke-test-per-os-in-a-quiet-lane.md"
);
const REAL_D1: &str = "in chat): option C.** Fallback: B";

fn write(root: &Path, rel: &str, text: &str) {
    let to = root.join(rel);
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::write(to, text).unwrap();
}

#[allow(clippy::disallowed_methods, reason = "a test spawns git; it ends it itself")]
fn git(root: &Path, args: &[&str]) {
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

/// The template: `repo/` with one commit on `main` holding every base file.
fn build(scratch: &Path, _fin: &Path) {
    let repo = scratch.join("repo");
    let proposed = ACCEPTED.replace("**Accepted**", "proposed");
    for (p, t) in [
        (ADR_0125, ACCEPTED),
        (PROPOSED, proposed.as_str()),
        ("docs/adr/README.md", "| # |\n"),
        ("docs/adr/amendments/rule-54-2026-12-16.md", "# A rule amendment\n"),
        (REAL, REAL_TEXT),
        (DYNO, DYNO_ADR),
        (DYNO_AMENDMENTS, "# Amendments to ADR 0027\n"),
    ] {
        write(&repo, p, t);
    }
    std::fs::write(repo.join(".gitattributes"), "* text eol=lf\n").unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::OpenOptions::new()
        .append(true)
        .open(repo.join(".git/config"))
        .and_then(|mut f| std::io::Write::write_all(&mut f, git_fixture::LF_CONFIG.as_bytes()))
        .unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "base"]);
}

/// A private copy of the template with `now` (path, text; an empty text deletes the file) committed on `topic`.
fn tree(now: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let tpl = git_fixture::template("c198", include_str!("check_c198.rs"), build);
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("repo");
    git_fixture::copy_tree(&tpl.join("repo"), &repo);
    for (p, t) in now {
        if t.is_empty() {
            std::fs::remove_file(repo.join(p)).unwrap();
        } else {
            write(&repo, p, t);
        }
    }
    git(&repo, &["checkout", "-q", "-b", "topic"]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "topic"]);
    (d, repo)
}

fn run(root: &Path, base: &str, ci: bool) -> paddock_dev::check::RunResult {
    let o = RunOptions {
        only: Some(vec!["C198".into()]),
        config: paddock_dev::check::config::Config::bare("fixture"),
        root: root.to_path_buf(),
        scope: None,
        files: None,
        today: "2026-12-18".into(),
        base_ref: Some(base.into()),
        ci: Some(ci),
    };
    run_checks(&o, &registry()).unwrap()
}

fn files(r: &paddock_dev::check::RunResult) -> Vec<&str> {
    r.findings.iter().map(|f| f.file.as_str()).collect()
}

fn reversed() -> String {
    ACCEPTED.replace(
        "permanent exclusion plus (e).** paddock-dev is never reused",
        "exclusion until tree-keyed.** paddock-dev leaves the list",
    )
}

#[test]
fn the_template_is_green_with_no_change() {
    let (_d, repo) = tree(&[]);
    let r = run(&repo, "main", true);
    assert!(r.findings.is_empty(), "{:?}", files(&r));
}

#[test]
fn a_real_adr_whose_decision_is_edited_is_red_and_green_with_an_amendment() {
    assert!(
        REAL_TEXT.contains(REAL_D1),
        "the real ADR 0127 changed: pick another line of its Decision"
    );
    let edited = REAL_TEXT.replace(REAL_D1, "in chat): option B.** Fallback: C");
    let (_d, repo) = tree(&[(REAL, &edited)]);
    let r = run(&repo, "main", true);
    assert_eq!(files(&r), vec![REAL]);
    let f = &r.findings[0];
    assert!(f.unwaivable && f.base == Some(BaseFinding::Growth), "{f:?}");
    let (_d, repo) = tree(&[
        (REAL, &edited),
        ("docs/adr/amendments/0127-option-b-2026-12-18.md", "# Amendment to ADR 0127\n"),
    ]);
    let r = run(&repo, "main", true);
    assert!(r.findings.is_empty(), "{:?}", files(&r));
}

#[test]
fn the_0125_amendment_makes_the_0132_change_pass() {
    // The shape of branch docs/adr-foundation-2026-12-18: ADR 0132 is new, 0125 gets a pointer line under its Status, and the change
    // adds docs/adr/amendments/0125-...md. A further edit of 0125's Decision text is then recorded, so it passes too.
    let pointer = ACCEPTED.replace(
        "- Date:",
        "- Amendment 2026-12-18 (decision 736 (4), ADR 0132): D1 is superseded.\n- Date:",
    );
    let adr_0132 = "# 0132. Run once\n\n- Status: **Accepted** (user, 2026-12-18)\n\n## Decision\n\n1. Run once.\n";
    let amendment = (
        "docs/adr/amendments/0125-paddock-dev-leaves-never-cached-once-tree-keyed-2026-12-18.md",
        "# Amendment to ADR 0125\n",
    );
    let (_d, repo) = tree(&[(ADR_0125, &pointer), ("docs/adr/0132-run-once.md", adr_0132), amendment]);
    let r = run(&repo, "main", true);
    assert!(r.findings.is_empty(), "{:?}", files(&r));
    let edited = reversed().replace("- Date:", "- Amendment 2026-12-18: D1 is superseded.\n- Date:");
    let (_d, repo) = tree(&[(ADR_0125, &edited), ("docs/adr/0132-run-once.md", adr_0132), amendment]);
    let r = run(&repo, "main", true);
    assert!(r.findings.is_empty(), "{:?}", files(&r));
    let (_d, repo) = tree(&[(ADR_0125, &edited), ("docs/adr/0132-run-once.md", adr_0132)]);
    assert_eq!(
        files(&run(&repo, "main", true)),
        vec![ADR_0125],
        "without the amendment the same edit is red"
    );
}

#[test]
fn status_pointer_lines_enforcing_checks_new_and_proposed_adrs_and_the_index_pass() {
    let in_place = ACCEPTED.replace("permanently**.", "permanently**; amended 2026-12-18.").replace(
        "- Date:",
        "- Amendment 2026-12-18: see amendments.\n- Enforcing checks: built on main: C198.\n- Date:",
    );
    let proposed = ACCEPTED
        .replace("**Accepted**", "proposed")
        .replace("permanent exclusion", "anything");
    let (_d, repo) = tree(&[
        (ADR_0125, &in_place),
        (PROPOSED, &proposed),
        ("docs/adr/0129-new.md", ACCEPTED),
        ("docs/adr/README.md", "| # |\n| 0129 |\n"),
    ]);
    let r = run(&repo, "main", true);
    assert!(r.findings.is_empty(), "{:?}", files(&r));
}

#[test]
fn an_app_adr_is_judged_and_dynos_amendments_file_records_it() {
    let edited = DYNO_ADR.replace("Dyno decides X.", "Dyno decides Y.");
    let (_d, repo) = tree(&[(DYNO, &edited)]);
    assert_eq!(files(&run(&repo, "main", true)), vec![DYNO]);
    let (_d, repo) = tree(&[
        (DYNO, &edited),
        (DYNO_AMENDMENTS, "# Amendments to ADR 0027\n\n## 2026-12-18\n\nY now.\n"),
    ]);
    let r = run(&repo, "main", true);
    assert!(r.findings.is_empty(), "{:?}", files(&r));
}

#[test]
fn superseded_by_a_newer_adr_that_is_added_or_names_it_passes_otherwise_red() {
    let sup = |n: &str| reversed().replace("- Status: **Accepted**", &format!("- Status: Accepted, superseded by {n}"));
    let new = "# 0140\n\n- Status: Accepted; supersedes D1 of ADR 0125\n\n## Decision\n\nNew.\n";
    let (_d, repo) = tree(&[(ADR_0125, &sup("0140")), ("docs/adr/0140-new.md", new)]);
    assert!(run(&repo, "main", true).findings.is_empty());
    let (_d, repo) = tree(&[(ADR_0125, &sup("0141"))]);
    assert_eq!(files(&run(&repo, "main", true)), vec![ADR_0125], "missing");
    let (_d, repo) = tree(&[(ADR_0125, &sup("0127"))]);
    assert_eq!(
        files(&run(&repo, "main", true)),
        vec![ADR_0125],
        "0127 exists at the base and does not name 0125"
    );
}

#[test]
fn an_amendment_under_another_number_does_not_record_the_change() {
    let (_d, repo) = tree(&[
        (ADR_0125, &reversed()),
        ("docs/adr/amendments/0999-wrong-2026-12-18.md", "# Amendment\n"),
    ]);
    assert_eq!(files(&run(&repo, "main", true)), vec![ADR_0125]);
}

#[test]
fn an_accepted_adr_with_no_decision_section_cannot_be_seen_and_is_red() {
    let blind = "# 0130. B\n\n- Status: Accepted 2026-12-18\n\n## Context\n\nNo decision heading.\n";
    let (_d, repo) = tree(&[("docs/adr/0130-b.md", blind)]);
    assert_eq!(files(&run(&repo, "main", true)), vec!["docs/adr/0130-b.md"]);
}

#[test]
fn a_base_that_cannot_be_found_is_not_measured_and_the_precondition_is_not_met() {
    let (_d, repo) = tree(&[(ADR_0125, &reversed())]);
    for ci in [true, false] {
        let r = run(&repo, "no-such-branch", ci);
        assert!(
            r.findings
                .iter()
                .any(|f| f.severity == paddock_dev::check::finding::Severity::Error && f.unwaivable),
            "ci={ci}: never a pass: {:?}",
            r.findings.iter().map(|f| &f.message).collect::<Vec<_>>()
        );
    }
}
