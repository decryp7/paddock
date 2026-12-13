//! C23 and the two commands that share its parts: `commit-lint` (the commit message rules, [`commit_lint`]) and `sync` (the shared doc
//! blocks and the repository baseline, [`sync`]). The port of `conformance/test/c23-commit-lint.test.mjs`, `c23-blocks.test.mjs`,
//! `sync-guard.test.mjs` and `sync-blocks-only.test.mjs`: the rules on messages, the command lines, and C23's answers held to the
//! recorded JavaScript ones (`ported::hold_set`). Histories are made with fixed dates, so their shas (and the findings that name them)
//! are the same on every run.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::check::repo_root;
use crate::ported::{hold_set, live_tree_runs, tree_of};
use paddock_dev::check::commit_lint::{self, Env, Judging, RELAND_RULE_COMMIT};
use paddock_dev::check::config::Config;
use paddock_dev::check::sync::{self, blocks};
use paddock_dev::check::{RunOptions, registry, run_checks};
use serde_json::{Value, json};
use std::path::Path;

const LANDED: Judging = Judging {
    landed: true,
    reland: false,
};
const GUIDANCE: &str = "Shorten the subject to 100 characters or fewer; put the detail in the body. Nothing was committed; your staged files are unchanged. Do not amend an earlier commit.";

fn joined(p: &[String]) -> String {
    p.join("\n")
}

// --- the rules on one message ----------------------------------------------------------------------------------------------------

#[test]
fn lint_good_conventional_commits_scope_breaking_mark_and_merge_commits() {
    for m in [
        "feat: add x",
        "fix(core): y\n\nBody text.",
        "fix(spotter,debrief): both apps",
        "chore!: drop z",
        "Merge branch main",
        "docs: a [skip ci]",
    ] {
        assert_eq!(commit_lint::lint(m, Judging::NEW), Vec::<String>::new(), "{m}");
    }
}

#[test]
fn lint_good_gits_own_revert_and_reapply_subjects_pass_the_header_rule() {
    for m in [
        "Revert \"feat: add x\"",
        "Revert \"Revert \"fix: y\"\"\n\nThis reverts commit abc1234.",
        "Reapply \"feat: add x\"\n\nThis reverts commit 0123456789abcdef0123456789abcdef01234567.",
        "Reapply \"Revert \"fix: y\"\"\n\nThis reverts commit 0123456789abcdef0123456789abcdef01234567.",
    ] {
        assert_eq!(commit_lint::lint(m, Judging::NEW), Vec::<String>::new(), "{m}");
    }
}

#[test]
fn lint_a_reland_names_what_it_reverts_else_it_fails_with_the_fix() {
    let line = "This reverts commit 0123456789abcdef0123456789abcdef01234567.";
    for m in [
        format!("revert: reapply feat x\n\n{line}"),
        format!("Reapply \"feat: x\"\n\nwhy\n\n{line}\n"),
        "Reapply \"x\"\n\nThis reverts commit 0123456789abcdef0123456789abcdef01234567".to_string(),
    ] {
        assert_eq!(commit_lint::lint(&m, Judging::NEW), Vec::<String>::new(), "{m}");
    }
    for m in [
        "revert: reapply feat x",
        "Reapply \"feat: x\"",
        "revert: reapply x\n\nThis reverts commit abc123.",
    ] {
        assert!(joined(&commit_lint::lint(m, Judging::NEW)).contains("git revert <sha>"), "{m}");
    }
    // Landed history is judged only where the caller says the commit descends from the rule's commit.
    assert_eq!(commit_lint::lint("Reapply \"feat: x\"", LANDED), Vec::<String>::new());
    let judged = Judging {
        landed: true,
        reland: true,
    };
    assert!(joined(&commit_lint::lint("Reapply \"feat: x\"", judged)).contains("git revert <sha>"));
    assert!(
        joined(&commit_lint::lint("revert: reapply x\n\nThis reverts commit abc123.", judged)).contains("git revert <sha>"),
        "a 6-hex name is not one"
    );
    assert_eq!(
        commit_lint::lint("revert: reapply x\n\nThis reverts commit abc1234", judged),
        Vec::<String>::new(),
        "a 7-hex name is"
    );
    assert_eq!(
        commit_lint::lint("revert: drop the cache", Judging::NEW),
        Vec::<String>::new(),
        "a plain revert is not a re-land"
    );
}

#[test]
fn lint_bad_a_malformed_reapply_or_revert_still_fails_and_a_git_subject_cannot_carry_attribution() {
    for m in [
        "Reapply",
        "Reapplied \"feat: x\"",
        "reapply \"feat: x\"",
        "Reapply\"feat: x\"",
        "Revert",
    ] {
        let p = joined(&commit_lint::lint(m, Judging::NEW));
        assert!(p.contains("does not start with") || p.contains("empty"), "{m}: {p}");
    }
    assert!(joined(&commit_lint::lint("Reapply \"feat: x\"\n\nCo-Authored-By: A <a@b.c>", Judging::NEW)).contains("Co-Authored-By"));
}

#[test]
fn lint_bad_header_shape_long_header_missing_blank_line_and_empty() {
    assert!(commit_lint::lint("Added a thing", Judging::NEW)[0].contains("does not start with"));
    assert!(commit_lint::lint("fix(a,): x", Judging::NEW)[0].contains("does not start with"));
    assert!(commit_lint::lint("fix(a, b): x", Judging::NEW)[0].contains("does not start with"));
    assert!(commit_lint::lint(&format!("feat: {}", "x".repeat(100)), Judging::NEW)[0].contains("first line is"));
    assert!(commit_lint::lint("feat: ok\nbody", Judging::NEW)[0].contains("second line must be empty"));
    assert!(commit_lint::lint("", Judging::NEW)[0].contains("empty"));
}

#[test]
fn lint_bad_co_authored_by_and_ai_attribution_in_any_case_and_position() {
    for b in [
        "Co-Authored-By: Someone <a@b.c>",
        "co-authored-by: Claude <noreply@anthropic.com>",
        "Generated with Claude Code",
        "Generated by ChatGPT",
        "Claude-Session: https://claude.ai/code/session_01",
        "see https://claude.ai/code/session_01ABC",
        "\u{1F916} Generated with an AI tool",
    ] {
        let p = commit_lint::lint(&format!("fix: thing\n\n{b}\n"), Judging::NEW);
        assert!(p.iter().any(|x| x.contains("co-author or AI attribution")), "{b}: {p:?}");
    }
    assert!(
        !commit_lint::lint("Merge x\n\nCo-Authored-By: a <b@c>", Judging::NEW).is_empty(),
        "a merge commit carries none either"
    );
}

#[test]
fn lint_reads_case_as_javascript_does_only_ascii_letters_fold_and_line_starts_include_cr() {
    // JavaScript's non-`u` `/i` folds no other letter onto an ASCII one: a long s (U+017F) is not an s, a Kelvin sign not a k.
    assert!(
        commit_lint::lint("fix: x\n\nco-authored-by: a <b@c>", Judging::NEW)
            .iter()
            .any(|p| p.contains("Co-Authored-By"))
    );
    assert!(commit_lint::lint("fix: x\n\nClaude-\u{17F}ession: x", Judging::NEW).is_empty());
    // `^` of `/m` starts a line after a lone CR too.
    assert!(
        commit_lint::lint("fix: x\n\nsee\rCo-Authored-By: a <b@c>", Judging::NEW)
            .iter()
            .any(|p| p.contains("Co-Authored-By"))
    );
    // `\b` is ASCII: a non-ASCII letter is no word character, so "ai" after one is a word of its own (node answers the same), and
    // after an ASCII letter it is not.
    assert!(!commit_lint::lint("fix: x\n\ngenerated by the tool for \u{e9}ai", Judging::NEW).is_empty());
    assert!(commit_lint::lint("fix: x\n\ngenerated by the tool for xai", Judging::NEW).is_empty());
}

#[test]
fn lint_counts_the_subject_in_utf16_units_as_javascript_does() {
    // 95 ASCII characters and two emoji (2 units each) are 99 units: allowed; one more emoji is 101.
    let ok = format!("feat: {}{}", "x".repeat(89), "\u{1F600}\u{1F600}");
    assert!(
        commit_lint::lint(&ok, Judging::NEW).is_empty(),
        "{:?}",
        commit_lint::lint(&ok, Judging::NEW)
    );
    let long = format!("{ok}\u{1F600}");
    assert!(commit_lint::lint(&long, Judging::NEW)[0].contains("first line is 101 characters"));
}

#[test]
fn lint_does_not_flag_ordinary_words() {
    assert_eq!(
        commit_lint::lint(
            "fix: handle claude desktop config file\n\nThe AI summary pane no longer crashes.",
            Judging::NEW
        ),
        Vec::<String>::new()
    );
}

#[test]
fn a_too_long_subject_says_what_to_do_and_a_landed_one_is_told_to_be_reworded() {
    let problems = commit_lint::lint(&format!("feat: {}", "x".repeat(100)), Judging::NEW);
    assert!(problems.iter().any(|p| p.contains(GUIDANCE)), "{problems:?}");
    assert!(!commit_lint::lint("feat: short", Judging::NEW).iter().any(|p| p.contains("Shorten")));
    let landed = joined(&commit_lint::lint(&format!("feat: {}", "x".repeat(100)), LANDED));
    assert!(landed.contains("Reword the commit before it lands"));
    assert!(!landed.contains("Nothing was committed") && !landed.contains("staged files"));
    assert!(joined(&commit_lint::lint("Added a thing", Judging::NEW)).contains("Start the subject with \"<type>: \""));
    assert!(joined(&commit_lint::lint("Added a thing", LANDED)).contains("Reword the commit before it lands"));
}

#[test]
fn reland_rule_the_shared_case_table_of_this_line() {
    let cases: Value = serde_json::from_str(&std::fs::read_to_string(repo_root().join("conformance/reland-cases.json")).unwrap()).unwrap();
    let trailers = cases["trailers"].as_array().unwrap();
    assert!(trailers.len() > 5, "the table is not empty");
    for c in trailers {
        let want: Vec<String> = c["targets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t.as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            commit_lint::reverts_targets(c["message"].as_str().unwrap()),
            want,
            "{}",
            c["message"]
        );
    }
    // The subjects go through `reland_problem`: a re-land subject without a body line is a problem, any other subject none.
    let subjects = cases["subjects"].as_array().unwrap();
    assert!(subjects.iter().any(|c| c["reland"] == true) && subjects.iter().any(|c| c["reland"] == false));
    for c in subjects {
        let s = c["subject"].as_str().unwrap();
        assert_eq!(commit_lint::reland_problem(s).is_some(), c["reland"] == true, "{s}");
    }
}

// --- histories ---------------------------------------------------------------------------------------------------------------------

/// `git args` in `root` with a fixed identity and date, so a commit's sha is the same on every run.
fn git(root: &Path, args: &[&str]) -> String {
    let out = paddock_dev::git_env::git()
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.test",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
        .current_dir(root)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn add(root: &Path, message: &str, n: &str) {
    std::fs::write(root.join("a.txt"), n).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", message]);
}

/// A repository whose commits carry `messages`, oldest first.
fn repo(messages: &[&str]) -> tempfile::TempDir {
    let d = tree_of(&[("a.txt", "x")]);
    git(d.path(), &["init", "-q", "-b", "main"]);
    for (i, m) in messages.iter().enumerate() {
        add(d.path(), m, &i.to_string());
    }
    d
}

fn sha(root: &Path, rev: &str) -> String {
    git(root, &["rev-parse", rev])
}

fn lint_main(argv: &[&str], cwd: &Path, rule: &str, strict: bool) -> (i32, String) {
    let argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
    let env = Env {
        cwd,
        today: "2027-01-01",
        reland_rule: rule,
        strict_unmeasured: strict,
    };
    let mut err = Vec::new();
    let code = commit_lint::main(&argv, &env, &mut err);
    (code, String::from_utf8_lossy(&err).into_owned())
}

#[test]
fn commit_lint_file_and_usage_exit_codes() {
    let d = tree_of(&[("m.txt", "feat: ok\n"), ("bad.txt", "feat: ok\n\nCo-Authored-By: x <y@z>\n")]);
    let p = |f: &str| d.path().join(f).to_string_lossy().to_string();
    assert_eq!(lint_main(&["--file", &p("m.txt")], d.path(), RELAND_RULE_COMMIT, false).0, 0);
    let (code, out) = lint_main(&["--file", &p("bad.txt")], d.path(), RELAND_RULE_COMMIT, false);
    assert_eq!(code, 1);
    assert!(out.contains("co-author or AI attribution"), "{out}");
    assert_eq!(lint_main(&["--nope"], d.path(), RELAND_RULE_COMMIT, false).0, 2);
    assert_eq!(lint_main(&["--file", &p("missing.txt")], d.path(), RELAND_RULE_COMMIT, false).0, 2);
    assert_eq!(
        lint_main(&["--file", ""], d.path(), RELAND_RULE_COMMIT, false).0,
        2,
        "an empty path is a usage error"
    );
    assert_eq!(
        lint_main(&["--range", "-x"], d.path(), RELAND_RULE_COMMIT, false).0,
        2,
        "a dash that is not a count is no range"
    );
}

#[test]
fn commit_lint_subject_checks_a_subject_before_committing_through_the_conformance_command() {
    let run = |subject: &str| {
        let argv: Vec<String> = ["commit-lint", "--subject", subject].iter().map(|s| s.to_string()).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = paddock_dev::check::conformance::run(&argv, &mut out, &mut err, &|_| None);
        (code, String::from_utf8_lossy(&err).into_owned())
    };
    assert_eq!(run("feat: short").0, 0);
    let (code, out) = run(&format!("feat: {}", "x".repeat(100)));
    assert_eq!(code, 1);
    assert!(out.contains(GUIDANCE), "{out}");
    assert_eq!(run("Added a thing").0, 1);
    // A correct re-land subject passes; the missing body line is a note.
    let (code, out) = run("revert: reapply x");
    assert_eq!(code, 0);
    assert!(out.starts_with("note: ") && out.contains("This reverts commit <sha>"), "{out}");
    assert_eq!(run("Reapplied x").0, 1, "a malformed subject still fails (positive control)");
}

fn waiver_repo(waiver: Option<&dyn Fn(&str) -> String>) -> (tempfile::TempDir, String) {
    let d = repo(&["feat: one", "wip: not conventional", "fix: three"]);
    let s = sha(d.path(), "HEAD~1");
    if let Some(w) = waiver {
        std::fs::write(d.path().join("paddock.waivers.toml"), w(&s)).unwrap();
    }
    (d, s)
}

fn w(path: &str, expires: &str) -> String {
    format!("[[waiver]]\ncheck = \"C23\"\npath = \"{path}\"\nreason = \"unshared branch\"\nexpires = \"{expires}\"\n")
}

fn range(dir: &Path, r: &str) -> (i32, String) {
    lint_main(&["--range", r], dir, RELAND_RULE_COMMIT, false)
}

#[test]
fn commit_lint_range_an_unwaived_bad_commit_fails_a_waived_one_passes_and_is_printed() {
    let (none, _) = waiver_repo(None);
    assert_eq!(range(none.path(), "HEAD").0, 1);
    let (short, s) = waiver_repo(Some(&|s: &str| w(&format!("commit {}", &s[..10]), "2999-01-01")));
    let (code, out) = range(short.path(), "HEAD");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(&format!("waived: {} wip: not conventional (unshared branch)", &s[..10])),
        "{out}"
    );
    let (full, _) = waiver_repo(Some(&|s: &str| w(&format!("commit {s}"), "2999-01-01")));
    assert_eq!(range(full.path(), "HEAD").0, 0, "a full sha is accepted too");
    let (upper, _) = waiver_repo(Some(&|s: &str| w(&format!("commit {}", s.to_uppercase()), "2999-01-01")));
    assert_eq!(range(upper.path(), "HEAD").0, 0, "in any case");
    let (other, _) = waiver_repo(Some(&|_: &str| w("commit 0123456789", "2999-01-01")));
    assert_eq!(range(other.path(), "HEAD").0, 1, "a waiver for another commit waives nothing");
}

#[test]
fn commit_lint_range_an_expired_waiver_does_not_apply_and_an_unused_or_other_checks_one_does_not_fail() {
    let (expired, _) = waiver_repo(Some(&|s: &str| w(&format!("commit {}", &s[..10]), "2026-01-01")));
    let (code, out) = range(expired.path(), "HEAD");
    assert_eq!(code, 1);
    assert!(out.contains("expired"), "{out}");
    let (unused, _) = waiver_repo(Some(&|s: &str| w(&format!("commit {}", &s[..10]), "2999-01-01")));
    let (code, out) = range(unused.path(), "HEAD~1..HEAD");
    assert_eq!(code, 0, "the waived commit is outside the range");
    assert!(!out.contains("waives nothing") && !out.contains("W003"), "{out}");
    let (other, _) = waiver_repo(Some(&|s: &str| {
        w(&format!("commit {}", &s[..10]), "2999-01-01").replace("C23", "C15")
    }));
    assert_eq!(range(other.path(), "HEAD").0, 1, "waivers of other checks are ignored");
    for bad in ["commit *", "commit 5*", "commit abc", "commit 0123456789abcdef"] {
        let (d, _) = waiver_repo(Some(&|_: &str| w(bad, "2999-01-01")));
        let (code, out) = range(d.path(), "HEAD");
        assert_eq!(code, 1, "{bad}");
        assert!(out.contains("commit waiver"), "{bad}: {out}");
    }
}

#[test]
fn commit_lint_first_parent_also_lints_the_merge_commit_itself() {
    let d = repo(&["feat: one"]);
    let base = sha(d.path(), "HEAD");
    git(d.path(), &["checkout", "-q", "-b", "f"]);
    git(d.path(), &["commit", "-q", "--allow-empty", "-m", "wip: branch work"]);
    git(d.path(), &["checkout", "-q", "main"]);
    git(
        d.path(),
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "Merge f\n\nClaude-Session: https://claude.ai/code/session_x",
            "f",
        ],
    );
    let (code, out) = lint_main(
        &["--first-parent", "--range", &format!("{base}..HEAD")],
        d.path(),
        RELAND_RULE_COMMIT,
        false,
    );
    assert_eq!(code, 1);
    assert!(out.contains("Claude-Session"), "{out}");
    assert!(!out.contains("wip: branch work"), "{out}");
    assert_eq!(
        range(d.path(), &format!("{base}..HEAD")).0,
        1,
        "without the flag the wip commit fails"
    );
}

#[test]
fn commit_lint_range_tells_an_existing_commit_to_be_reworded() {
    let d = repo(&["feat: ok", &format!("feat: {}", "y".repeat(100))]);
    let (code, out) = range(d.path(), "HEAD~1..HEAD");
    assert_eq!(code, 1);
    assert!(
        out.contains("Reword the commit before it lands") && !out.contains("Nothing was committed"),
        "{out}"
    );
}

/// A history with re-lands before and after the commit that introduces the rule.
fn reland_history() -> (tempfile::TempDir, String) {
    let d = repo(&["feat: one", "revert: reapply old one", "feat: the rule lands"]);
    let rule = sha(d.path(), "HEAD");
    add(d.path(), "revert(ci): reapply new one", "a");
    add(
        d.path(),
        "Reapply \"feat: fine\"\n\nThis reverts commit 0123456789abcdef0123456789abcdef01234567.",
        "b",
    );
    (d, rule)
}

#[test]
fn commit_lint_range_judges_a_reland_that_descends_from_the_rule_commit_and_only_that() {
    let (d, rule) = reland_history();
    let (code, out) = lint_main(&["--range", "HEAD~4..HEAD"], d.path(), &rule, false);
    assert_eq!(code, 1);
    assert_eq!(out.lines().filter(|l| l.contains("git revert <sha>")).count(), 1, "{out}");
    assert!(!out.contains("old one"), "{out}");
    let clean = repo(&["feat: one", "revert: reapply old one", "feat: the rule lands"]);
    let clean_rule = sha(clean.path(), "HEAD");
    assert_eq!(lint_main(&["--range", "HEAD~2..HEAD"], clean.path(), &clean_rule, false).0, 0);
    // The rule's commit missing from the clone is "not measured", said aloud; in CI it fails.
    let lost_rule = "1".repeat(40);
    let (code, out) = lint_main(&["--range", "HEAD~4..HEAD"], d.path(), &lost_rule, false);
    assert_eq!(code, 0);
    assert!(out.contains("not measured"), "{out}");
    let (code, out) = lint_main(&["--range", "HEAD~4..HEAD"], d.path(), &lost_rule, true);
    assert_eq!(code, 1, "in CI it fails");
    assert!(out.contains("not measured") && out.contains("fetch-depth: 0"), "{out}");
}

// --- C23 over a history, held to the JavaScript answers ----------------------------------------------------------------------------

fn opts(js: Value) -> (Value, Vec<(&'static str, Value)>) {
    let mut rust = Vec::new();
    for (k, v) in js.as_object().unwrap() {
        let key: &'static str = match k.as_str() {
            "relandRule" => "relandRule",
            "strictUnmeasured" => "strictUnmeasured",
            "paddock" => "paddock",
            other => panic!("unknown option {other}"),
        };
        rust.push((key, v.clone()));
    }
    (js, rust)
}

fn hold(case: &str, root: &Path, js: Value) {
    let (js, rust) = opts(js);
    hold_set(case, "C23", root, &js, &rust, None);
}

#[test]
fn c23_a_clean_history_and_a_bad_one() {
    hold("c23-clean", repo(&["feat: one", "fix: two"]).path(), json!({}));
    hold(
        "c23-bad",
        repo(&["feat: one", "fix: two\n\nCo-Authored-By: A <a@example.test>", "did stuff"]).path(),
        json!({}),
    );
}

#[test]
fn c23_relands_judged_after_the_rule_not_measured_without_it() {
    hold(
        "c23-git-subjects",
        repo(&[
            "feat: one",
            "Revert \"feat: one\"",
            "Reapply \"feat: one\"\n\nThis reverts commit 0123456789abcdef0123456789abcdef01234567.",
        ])
        .path(),
        json!({}),
    );
    let lost = "1".repeat(40);
    let r = repo(&["feat: one", "Reapply \"feat: one\"", "revert: reapply feat: one"]);
    hold(
        "c23-reland-unmeasured",
        r.path(),
        json!({ "relandRule": lost, "strictUnmeasured": false }),
    );
    hold(
        "c23-reland-unmeasured-ci",
        r.path(),
        json!({ "relandRule": lost, "strictUnmeasured": true }),
    );
    let old = repo(&[
        "feat: one",
        "feat: the rule lands",
        "Reapply \"feat: one\"",
        "revert: reapply feat: one",
    ]);
    let rule = sha(old.path(), "HEAD~2");
    hold("c23-reland-judged", old.path(), json!({ "relandRule": rule }));
    hold(
        "c23-malformed-reapply",
        repo(&["feat: one", "Reapplied \"feat: one\""]).path(),
        json!({}),
    );
}

#[test]
fn c23_warns_instead_of_passing_silently_when_there_is_no_history() {
    hold("c23-no-history", tree_of(&[("a.txt", "x")]).path(), json!({}));
}

#[test]
fn c23_honours_commit_waivers_exactly_and_a_glob_waives_nothing() {
    let (d, _) = waiver_repo(Some(&|s: &str| w(&format!("commit {}", &s[..10]), "2999-01-01")));
    hold("c23-waived", d.path(), json!({}));
    let (full, _) = waiver_repo(Some(&|s: &str| w(&format!("commit {}", s.to_uppercase()), "2999-01-01")));
    hold("c23-waived-full-upper", full.path(), json!({}));
    let (star, _) = waiver_repo(Some(&|s: &str| w(&format!("commit {}*", &s[..5]), "2999-01-01")));
    hold("c23-waiver-glob", star.path(), json!({}));
}

#[test]
fn c23_reads_the_range_from_commit_range() {
    let d = repo(&["did stuff", "feat: one"]);
    std::fs::write(d.path().join("paddock.conformance.json"), "{\"commitRange\": \"-1\"}").unwrap();
    hold("c23-commit-range", d.path(), json!({}));
}

// --- the shared doc blocks ---------------------------------------------------------------------------------------------------------

/// The app of the runs `hold_set` makes: the blocks' placeholders are filled with it.
fn demo_config() -> Config {
    Config::bare("fixture")
}

/// AGENTS.md and the other doc files with every default block in place, plus a section of the app's own.
fn block_files() -> Vec<(String, String)> {
    let reg = blocks::load(&repo_root()).unwrap();
    let config = demo_config();
    reg.default_targets
        .iter()
        .map(|(file, names)| {
            let mut text = if file == "AGENTS.md" {
                "# fixture rules\n\nOwn intro.\n\n## Own section\n\nKept.\n".to_string()
            } else {
                String::new()
            };
            for n in names {
                let b = reg.blocks.iter().find(|b| &b.name == n).unwrap();
                text = blocks::inspect(&text, b, &config).1;
            }
            (file.clone(), text)
        })
        .collect()
}

fn tree(files: &[(String, String)]) -> tempfile::TempDir {
    let refs: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    tree_of(&refs)
}

fn hold_blocks(case: &str, files: &[(String, String)]) {
    let d = tree(files);
    hold(case, d.path(), json!({ "paddock": repo_root().display().to_string() }));
}

fn set(files: &mut Vec<(String, String)>, path: &str, text: &str) {
    files.retain(|(p, _)| p != path);
    files.push((path.into(), text.into()));
}

#[test]
fn c23_blocks_good_every_default_block_in_place_app_sections_untouched() {
    hold_blocks("c23-blocks-good", &block_files());
}

#[test]
fn c23_blocks_bad_missing_unmarked_hand_edited_outdated_and_broken() {
    let mut f = block_files();
    let agents = f.iter().find(|(p, _)| p == "AGENTS.md").unwrap().1.clone();
    let agents = agents
        .replace("<!-- paddock:block style rev=", "<!-- stripped style rev=")
        .replace("<!-- /paddock:block style -->", "")
        .replace("## Working practices", "## Working practices\n\nHand-added line.")
        .replace("<!-- /paddock:block where-logic-lives -->", "");
    let agents = regex::Regex::new("design-principles rev=[0-9a-f]{8}")
        .unwrap()
        .replace(&agents, "design-principles rev=00000000")
        .to_string();
    set(&mut f, "AGENTS.md", &agents);
    f.retain(|(p, _)| p != "docs/releasing.md");
    hold_blocks("c23-blocks-bad", &f);
}

#[test]
fn c23_blocks_optional_files_may_be_absent_agents_md_may_not() {
    let mut f = block_files();
    f.retain(|(p, _)| p != "docs/releasing.md" && p != "docs/suite-lessons.md");
    hold_blocks("c23-blocks-optional", &f);
    hold_blocks("c23-blocks-no-agents", &[("README.md".into(), "x".into())]);
}

#[test]
fn c23_blocks_doc_blocks_narrows_the_targets() {
    let mut f = block_files();
    set(
        &mut f,
        "paddock.conformance.json",
        "{\"docBlocks\": {\"AGENTS.md\": [\"design-principles\"]}}",
    );
    hold_blocks("c23-blocks-narrowed", &f);
}

#[test]
fn c23_blocks_an_unknown_block_name_makes_the_check_broken_not_clean() {
    let mut f = block_files();
    set(&mut f, "paddock.conformance.json", "{\"docBlocks\": {\"AGENTS.md\": [\"nope\"]}}");
    let d = tree(&f);
    let mut o: RunOptions = crate::ported::options("C23", d.path(), "fixture");
    o.config = o.config.with("paddock", json!(repo_root().display().to_string()));
    let r = run_checks(&o, &registry()).unwrap();
    let broken: Vec<_> = r.findings.iter().filter(|x| x.unwaivable).collect();
    assert_eq!(broken.len(), 1, "{:?}", r.findings);
    assert!(broken[0].message.contains("unknown block \"nope\""), "{}", broken[0].message);
}

#[test]
fn c23_blocks_are_quiet_without_a_paddock_checkout() {
    hold("c23-blocks-no-paddock", tree(&block_files()).path(), json!({}));
}

#[test]
fn the_family_rules_are_no_block() {
    let reg = blocks::load(&repo_root()).unwrap();
    assert!(!reg.blocks.iter().any(|b| b.name == "rules"), "no rules block");
    assert!(
        !reg.default_targets.iter().any(|(_, n)| n.iter().any(|x| x == "rules")),
        "no target syncs it"
    );
}

#[test]
fn inspect_sections_end_at_the_next_heading_fences_are_respected_blocks_do_not_swallow_each_other() {
    let reg = blocks::load(&repo_root()).unwrap();
    let style = reg.blocks.iter().find(|b| b.name == "style").unwrap();
    let text = "# T\n\n## Style\n\nold\n\n```sh\n# comment in a fence\n```\n\nmore old\n\n## Next\n\nkeep\n";
    let (state, desired) = blocks::inspect(text, style, &demo_config());
    assert_eq!(state, blocks::State::Unmarked);
    assert!(desired.contains("## Next\n\nkeep"));
    assert!(!desired.contains("more old"));
    assert_eq!(blocks::find_section(text, "## Style"), Some((2, 12)));
    assert_eq!(blocks::find_section(text, "## Absent"), None);
    assert_eq!(blocks::inspect(&desired, style, &demo_config()).0, blocks::State::Ok);
    assert_eq!(blocks::find_block("no markers", "style"), None);
    assert_ne!(blocks::rev_of("a"), blocks::rev_of("b"));
    // The oracle: the first 8 hex digits of `printf a | shasum -a 256`.
    assert_eq!(blocks::rev_of("a"), "ca978112");
}

#[test]
fn first_launch_fills_the_app_name_and_a_whole_file_block_goes_above_a_hand_written_file() {
    let reg = blocks::load(&repo_root()).unwrap();
    let fl = reg.blocks.iter().find(|b| b.name == "first-launch").unwrap();
    let pitwall = Config::bare("pitwall").with("appName", json!("Pitwall"));
    assert!(blocks::inspect("", fl, &pitwall).1.contains("Pitwall is not code-signed yet"));
    let sl = reg.blocks.iter().find(|b| b.name == "suite-lessons").unwrap();
    let (state, desired) = blocks::inspect("# Old hand-written lessons\n", sl, &Config::bare("x"));
    assert_eq!(state, blocks::State::Unmarked);
    assert!(desired.ends_with("Old hand-written lessons\n"));
    assert_eq!(blocks::inspect("", sl, &Config::bare("x")).0, blocks::State::Missing);
}

#[test]
fn the_app_name_defaults_to_the_id_with_a_capital_and_normalise_compares_line_ends_and_trailing_blanks() {
    assert_eq!(sync::app_name_of(&Config::bare("pitwall")), "Pitwall");
    assert_eq!(sync::fill("{{AppName}} {{app}} {{x}}", &Config::bare("dyno")), "Dyno dyno {{x}}");
    assert_eq!(sync::normalise("a \t\r\nb\rc\n\n\n"), "a\nb\nc\n");
}

// --- sync ----------------------------------------------------------------------------------------------------------------------------

fn sync_run(args: &[&str]) -> (i32, String, String) {
    let argv: Vec<String> = std::iter::once("sync").chain(args.iter().copied()).map(str::to_string).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = paddock_dev::check::conformance::run(&argv, &mut out, &mut err, &|_| None);
    (
        code,
        String::from_utf8_lossy(&out).into_owned(),
        String::from_utf8_lossy(&err).into_owned(),
    )
}

fn snapshot(root: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push((
                    p.strip_prefix(root).unwrap().to_string_lossy().to_string(),
                    std::fs::read_to_string(&p).unwrap(),
                ));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn sync_write_refuses_a_monorepo_root_and_writes_nothing() {
    let d = tree_of(&[("apps/.keep", ""), (".gitea/.keep", ""), ("tools/paddock-dev/.keep", "")]);
    let root = d.path().to_string_lossy().to_string();
    let before = snapshot(d.path());
    let (code, _, err) = sync_run(&["--app", "paddock", "--root", &root, "--paddock", &root, "--write"]);
    assert_eq!(code, 2);
    assert!(err.contains("would overwrite the monorepo's own root files"), "{err}");
    assert_eq!(snapshot(d.path()), before, "nothing was written");
    // A folder that is not a monorepo root is not refused by the guard.
    let plain = tree_of(&[("x.txt", "")]);
    let p = plain.path().to_string_lossy().to_string();
    let (_, _, err) = sync_run(&["--app", "x", "--root", &p, "--paddock", &p]);
    assert!(!err.contains("would overwrite"), "{err}");
}

#[test]
fn sync_needs_an_app_or_a_root_and_a_paddock_checkout() {
    let (code, _, err) = sync_run(&["--paddock", "/nonexistent"]);
    assert_eq!(code, 2);
    assert!(err.contains("sync needs --app <name>"), "{err}");
    let d = tree_of(&[("x.txt", "")]);
    let p = d.path().to_string_lossy().to_string();
    let (code, _, err) = sync_run(&["--app", "x", "--root", &p, "--paddock", &p]);
    assert_eq!(code, 2);
    assert!(err.contains("no Paddock checkout with templates/repo"), "{err}");
}

#[test]
fn sync_write_in_a_monorepo_app_folder_rewrites_only_the_outdated_block() {
    let mono = tree_of(&[(".gitea/.keep", ""), ("tools/paddock-dev/.keep", "")]);
    let root = mono.path().join("apps/demo");
    let mut files = block_files();
    let agents = files.iter().find(|(p, _)| p == "AGENTS.md").unwrap().1.clone();
    let agents = regex::Regex::new("design-principles rev=[0-9a-f]{8}")
        .unwrap()
        .replace(&agents, "design-principles rev=00000000")
        .to_string();
    set(&mut files, "AGENTS.md", &agents);
    set(&mut files, "cliff.toml", "# the app keeps its own cliff.toml\n");
    set(&mut files, "Cargo.toml", "[workspace]\nmembers = []\n");
    for (p, t) in &files {
        std::fs::create_dir_all(root.join(p).parent().unwrap()).unwrap();
        std::fs::write(root.join(p), t).unwrap();
    }
    assert!(sync::in_monorepo_app(&root));
    let before = snapshot(&root);
    let r = root.to_string_lossy().to_string();
    let paddock = repo_root().to_string_lossy().to_string();
    let (code, out, err) = sync_run(&["--app", "fixture", "--root", &r, "--paddock", &paddock, "--write"]);
    assert_eq!(code, 0, "{out}{err}");
    let after = snapshot(&root);
    let names = |s: &[(String, String)]| s.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>();
    assert_eq!(names(&after), names(&before), "no file was created");
    let changed: Vec<&str> = after.iter().filter(|x| !before.contains(x)).map(|(p, _)| p.as_str()).collect();
    assert_eq!(changed, ["AGENTS.md"]);
    let text = &after.iter().find(|(p, _)| p == "AGENTS.md").unwrap().1;
    assert!(text.contains("design-principles rev=") && !text.contains("design-principles rev=00000000"));
}

#[test]
fn sync_blocks_only_skips_the_baseline_and_an_unmarked_whole_file_block_keeps_the_apps_text() {
    let d = tree_of(&[("x.txt", "")]);
    assert!(!sync::in_monorepo_app(d.path()));
    let mut files = block_files();
    set(&mut files, "cliff.toml", "own\n");
    set(
        &mut files,
        "docs/suite-lessons.md",
        "# Lessons shared across the suite\n\n- An app lesson that must survive.\n",
    );
    for (p, t) in &files {
        std::fs::create_dir_all(d.path().join(p).parent().unwrap()).unwrap();
        std::fs::write(d.path().join(p), t).unwrap();
    }
    let r = d.path().to_string_lossy().to_string();
    let paddock = repo_root().to_string_lossy().to_string();
    let (code, out, err) = sync_run(&["--app", "fixture", "--root", &r, "--paddock", &paddock, "--write", "--blocks-only"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(std::fs::read_to_string(d.path().join("cliff.toml")).unwrap(), "own\n");
    let text = std::fs::read_to_string(d.path().join("docs/suite-lessons.md")).unwrap();
    assert!(
        regex::Regex::new(r"\A<!-- paddock:block suite-lessons rev=[0-9a-f]{8} -->")
            .unwrap()
            .is_match(&text),
        "{text}"
    );
    assert!(text.ends_with("- An app lesson that must survive.\n"), "{text}");
}

#[test]
fn sync_write_adopts_an_app_unmarked_sections_get_markers_own_sections_stay() {
    let d = tree_of(&[
        (
            "AGENTS.md",
            "# Demo\n\n## Design principles\n\nold words\n\n## Own section\n\nmine\n\n## Style\n\nold style\n",
        ),
        ("docs/suite-lessons.md", "# old\n"),
    ]);
    let r = d.path().to_string_lossy().to_string();
    let paddock = repo_root().to_string_lossy().to_string();
    let argv = [
        "--app",
        "demo",
        "--root",
        r.as_str(),
        "--paddock",
        paddock.as_str(),
        "--blocks-only",
    ];
    let (code, out, _) = sync_run(&argv);
    assert_eq!(code, 1, "differences without --write: {out}");
    assert!(out.contains("differs  AGENTS.md: block design-principles is unmarked"), "{out}");
    let mut write = argv.to_vec();
    write.push("--write");
    assert_eq!(sync_run(&write).0, 0);
    let text = std::fs::read_to_string(d.path().join("AGENTS.md")).unwrap();
    assert!(text.contains("## Own section\n\nmine"));
    assert!(!text.contains("old words"));
    assert!(text.contains("<!-- paddock:block design-principles rev="));
    let (code, out, _) = sync_run(&argv);
    assert_eq!(code, 0, "in sync now: {out}");
    assert!(out.contains("in sync with Paddock"));
}

#[test]
fn sync_outside_the_monorepo_shows_the_baseline_files_too() {
    let d = tree(&block_files());
    let r = d.path().to_string_lossy().to_string();
    let paddock = repo_root().to_string_lossy().to_string();
    let (code, out, err) = sync_run(&["--app", "fixture", "--root", &r, "--paddock", &paddock]);
    assert_eq!(code, 1, "{out}{err}");
    let manifest = sync::baseline::load_manifest(&repo_root()).unwrap();
    assert!(!manifest.is_empty());
    for e in &manifest {
        let path = sync::baseline::target_path(&e.path, &Config::bare("fixture"));
        assert!(out.contains(&format!("differs  {path}: the file is missing")), "{path}: {out}");
    }
}

#[test]
fn sync_baseline_modes_exact_sections_and_extends() {
    use sync::baseline::{Entry, Mode, inspect_file};
    let c = Config::bare("demo");
    let exact = Entry {
        path: "a".into(),
        mode: Mode::Exact,
        text: "x {{app}}\n".into(),
    };
    assert_eq!(inspect_file(&exact, Some("x demo  \r\n"), &c).unwrap().state, "ok");
    assert_eq!(inspect_file(&exact, Some("y\n"), &c).unwrap().state, "differs");
    assert_eq!(inspect_file(&exact, None, &c).unwrap().state, "missing");
    let sections = Entry {
        path: "Cargo.toml".into(),
        mode: Mode::Sections(vec!["profile.release".into()]),
        text: "[profile.release]\nlto = true\n".into(),
    };
    let own = "[workspace]\nmembers = []\n\n[profile.release]\nlto = false\n";
    let r = inspect_file(&sections, Some(own), &c).unwrap();
    assert_eq!(
        (r.state, r.detail.as_str()),
        ("differs", "table(s) [profile.release] differ from the template")
    );
    assert_eq!(r.desired, "[workspace]\nmembers = []\n\n[profile.release]\nlto = true\n");
    assert_eq!(inspect_file(&sections, Some(&r.desired), &c).unwrap().state, "ok");
    let ext = Entry {
        path: "renovate.json".into(),
        mode: Mode::Extends,
        text: "{\"extends\": [\"local>x/y\"]}\n".into(),
    };
    let r = inspect_file(&ext, Some("{\"a\": 1, \"extends\": [\"z\"]}"), &c).unwrap();
    assert_eq!(r.state, "differs");
    assert_eq!(
        r.desired,
        "{\n  \"a\": 1,\n  \"extends\": [\n    \"local>x/y\",\n    \"z\"\n  ]\n}\n"
    );
    assert_eq!(r.detail, "\"extends\" lacks local>x/y");
    assert_eq!(inspect_file(&ext, Some(&r.desired), &c).unwrap().state, "ok");
    assert!(
        inspect_file(&ext, Some("not json"), &c)
            .unwrap()
            .detail
            .starts_with("it is not valid JSON")
    );
}

// --- the live tree ------------------------------------------------------------------------------------------------------------------

#[test]
fn c23_live_tree_runs() {
    live_tree_runs("C23", "", "paddock");
}
