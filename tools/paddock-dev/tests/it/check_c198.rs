//! C198 (an accepted ADR's decision changes only by an amendment or a superseding ADR; ER-6, user decisions 761 and 762) on fixture
//! repositories whose merge base is `main`. The positive control on real inputs: the first commit of branch
//! `docs/adr-foundation-2026-12-18` edited no accepted decision, its amendment commit recorded ADR 0132's change of ADR 0125's D1; here an
//! edit of an accepted decision with no amendment is red, and the same edit with the amendment added (as 0125's was) is green.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::check::finding::BaseFinding;
use paddock_dev::check::{RunOptions, registry, run_checks};
use std::path::Path;
use std::process::Command;

const ADR_0125: &str = "docs/adr/0125-tests-always-run.md";
const ACCEPTED: &str = "# 0125. Tests always run\n\n- Status: **Accepted** 2026-11-27 by the user: **D1 = stays excluded permanently**.\n- Date: 2026-11-27\n\n## Decision\n\n- **D1 = permanent exclusion plus (e).** paddock-dev is never reused by the test cache.\n\n## Work packages\n\nWP-1.\n";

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

/// A repository whose `main` holds `base` and whose `topic` commit holds `now` (path, text; an empty text deletes the file).
fn tree(base: &[(&str, &str)], now: &[(&str, &str)]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for (p, t) in base {
        write(d.path(), p, t);
    }
    git(d.path(), &["init", "-q", "-b", "main"]);
    git(d.path(), &["add", "-A"]);
    git(d.path(), &["commit", "-q", "-m", "base"]);
    for (p, t) in now {
        if t.is_empty() {
            std::fs::remove_file(d.path().join(p)).unwrap();
        } else {
            write(d.path(), p, t);
        }
    }
    git(d.path(), &["checkout", "-q", "-b", "topic"]);
    git(d.path(), &["add", "-A"]);
    git(d.path(), &["commit", "-q", "--allow-empty", "-m", "topic"]);
    d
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

fn messages(r: &paddock_dev::check::RunResult) -> Vec<&String> {
    r.findings.iter().map(|f| &f.message).collect()
}

fn reversed() -> String {
    ACCEPTED.replace(
        "permanent exclusion plus (e).** paddock-dev is never reused",
        "exclusion until tree-keyed.** paddock-dev leaves the list",
    )
}

#[test]
fn an_edit_of_an_accepted_decision_with_no_amendment_is_red() {
    let now = reversed();
    let d = tree(&[(ADR_0125, ACCEPTED)], &[(ADR_0125, &now)]);
    let r = run(d.path(), "main", true);
    assert_eq!(r.findings.len(), 1, "{:?}", messages(&r));
    let f = &r.findings[0];
    assert!(f.unwaivable && f.file == ADR_0125 && f.base == Some(BaseFinding::Growth), "{f:?}");
    assert!(f.message.contains("ADR 0125 was accepted"), "{}", f.message);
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
    let d = tree(
        &[(ADR_0125, ACCEPTED)],
        &[(ADR_0125, &pointer), ("docs/adr/0132-run-once.md", adr_0132), amendment],
    );
    assert!(
        run(d.path(), "main", true).findings.is_empty(),
        "{:?}",
        messages(&run(d.path(), "main", true))
    );
    let edited = reversed().replace("- Date:", "- Amendment 2026-12-18: D1 is superseded.\n- Date:");
    let d = tree(
        &[(ADR_0125, ACCEPTED)],
        &[(ADR_0125, &edited), ("docs/adr/0132-run-once.md", adr_0132), amendment],
    );
    assert!(
        run(d.path(), "main", true).findings.is_empty(),
        "{:?}",
        messages(&run(d.path(), "main", true))
    );
}

#[test]
fn the_pointer_line_alone_new_and_proposed_adrs_and_the_index_pass() {
    let pointer = ACCEPTED.replace("- Date:", "- Amendment 2026-12-18: see amendments.\n- Date:");
    let proposed = ACCEPTED.replace("**Accepted**", "proposed");
    let d = tree(
        &[
            (ADR_0125, ACCEPTED),
            ("docs/adr/0126-p.md", &proposed),
            ("docs/adr/README.md", "| # |\n"),
        ],
        &[
            (ADR_0125, &pointer),
            ("docs/adr/0126-p.md", &proposed.replace("permanent exclusion", "anything")),
            ("docs/adr/0127-new.md", ACCEPTED),
            ("docs/adr/README.md", "| # |\n| 0127 |\n"),
        ],
    );
    let r = run(d.path(), "main", true);
    assert!(r.findings.is_empty(), "{:?}", messages(&r));
}

#[test]
fn superseded_by_an_adr_that_exists_passes_and_one_that_does_not_is_red() {
    let sup = |n: &str| reversed().replace("- Status: **Accepted**", &format!("- Status: Accepted, superseded by {n}"));
    let d = tree(
        &[(ADR_0125, ACCEPTED)],
        &[
            (ADR_0125, &sup("0140")),
            ("docs/adr/0140-new.md", "# 0140\n\n- Status: Accepted\n\n## Decision\n\nNew.\n"),
        ],
    );
    assert!(run(d.path(), "main", true).findings.is_empty());
    let d = tree(&[(ADR_0125, ACCEPTED)], &[(ADR_0125, &sup("0141"))]);
    assert_eq!(run(d.path(), "main", true).findings.len(), 1);
}

#[test]
fn an_amendment_under_another_number_does_not_record_the_change() {
    let d = tree(
        &[(ADR_0125, ACCEPTED)],
        &[
            (ADR_0125, &reversed()),
            ("docs/adr/amendments/0999-wrong-2026-12-18.md", "# Amendment\n"),
        ],
    );
    let r = run(d.path(), "main", true);
    assert_eq!(r.findings.len(), 1, "{:?}", messages(&r));
    assert_eq!(r.findings[0].file, ADR_0125);
}

#[test]
fn a_base_that_cannot_be_found_is_not_measured_never_a_pass() {
    let d = tree(&[(ADR_0125, ACCEPTED)], &[(ADR_0125, &reversed())]);
    let r = run(d.path(), "no-such-branch", true);
    assert_eq!(r.findings.len(), 1, "{:?}", messages(&r));
    assert_eq!(r.findings[0].outcome.map(|o| o.name()), Some("not-measured"));
    let outside_ci = run(d.path(), "no-such-branch", false);
    assert!(
        outside_ci
            .findings
            .iter()
            .all(|f| f.severity != paddock_dev::check::finding::Severity::Error)
    );
}

#[test]
fn an_accepted_adr_with_no_decision_section_cannot_be_seen_and_is_red() {
    let blind = "# 0130. B\n\n- Status: Accepted 2026-12-18\n\n## Context\n\nNo decision heading.\n";
    let d = tree(&[(ADR_0125, ACCEPTED)], &[("docs/adr/0130-b.md", blind)]);
    let r = run(d.path(), "main", true);
    assert_eq!(r.findings.len(), 1, "{:?}", messages(&r));
    assert_eq!(r.findings[0].file, "docs/adr/0130-b.md");
}
