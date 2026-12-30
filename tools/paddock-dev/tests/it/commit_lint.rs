//! The commit message rules and their command, `./dev conformance commit-lint` ([`commit_lint`]): the rules on one message, held to the
//! JavaScript program as long as that exists, the command line, and what a waiver, a cut history and a clone without the rule's commit do.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::check::{has_node, node, repo_root};
use paddock_dev::check::commit_lint::{self, Env, Judging, RELAND_RULE_COMMIT};
use paddock_env::{There, there};
use paddock_testkit::TestCommand;
use paddock_testkit::git_fixture::{copy_tree, lf_only, template_with};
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
fn a_re_land_subject_of_the_shared_table_needs_its_line_and_no_other_does() {
    let cases: Value = serde_json::from_str(include_str!("../../../../conformance/reland-cases.json")).unwrap();
    let subjects = cases["subjects"].as_array().unwrap();
    assert!(subjects.iter().any(|c| c["reland"] == true) && subjects.iter().any(|c| c["reland"] == false));
    for c in subjects {
        let s = c["subject"].as_str().unwrap();
        assert_eq!(commit_lint::reland_problem(s).is_some(), c["reland"] == true, "{s}");
    }
}

/// While the JavaScript program is there, both give the same words for the same message.
#[test]
fn both_programs_say_the_same_of_every_kind_of_message() {
    let program = repo_root().join("conformance/src/commit-lint.mjs");
    if matches!(there(program.metadata()), There::No) || !has_node() {
        paddock_testkit::not_measured!("the JavaScript program or node is not here");
    }
    let long = format!("feat: {}", "x".repeat(100));
    let emoji = format!("feat: {}\u{1F600}\u{1F600}\u{1F600}", "x".repeat(89));
    let messages = [
        "feat: a",
        "fix(a,b/c.d)!: a\r\n\r\nbody\r\n",
        "",
        "# only a comment\n",
        "# a comment\nfix: after it\n",
        " fix: a blank first",
        "Fix: a",
        "fix:a",
        "fix(A): a",
        "fix(a, b): x",
        "fix: a\nbody",
        "fix: a\n \nbody",
        "fixup! anything",
        "Merge x\n\nCo-Authored-By: a <b@c>",
        "fix: a\n\n \tCLAUDE-SESSION : x",
        "fix: a\n\ngenerated by the \u{e9}ai",
        "fix: a\n\nassisted by an AI\n\u{1F916}",
        "fix: a\n\nClaude-\u{17F}ession: x",
        "revert: reapply x",
        "revert: reapply x\n\nThis reverts commit abc1234",
        "Reapply \"x\"\r\n\r\nThis reverts commit abc123.\r\n",
        "Revert \"x\"",
        &long,
        &emoji,
    ];
    let hows = [(false, false), (false, true), (true, false), (true, true)];
    let ours: Vec<Vec<Vec<String>>> = messages
        .iter()
        .map(|m| {
            hows.iter()
                .map(|&(landed, reland)| commit_lint::lint(m, Judging { landed, reland }))
                .collect()
        })
        .collect();
    assert!(
        ours.iter().flatten().any(|p| p.len() > 1) && ours.iter().flatten().any(Vec::is_empty),
        "both outcomes"
    );
    let driver = r#"
import { pathToFileURL } from 'node:url';
import { join } from 'node:path';
const { lint } = await import(pathToFileURL(join(process.cwd(), 'conformance/src/commit-lint.mjs')).href);
const { messages, hows } = JSON.parse(process.env.CASES);
process.stdout.write(JSON.stringify(messages.map((m) => hows.map(([landed, reland]) => lint(m, { landed, reland })))));
"#;
    let answer = node(driver, &[("CASES", json!({"messages": messages, "hows": hows}).to_string())]);
    let theirs: Vec<Vec<Vec<String>>> = serde_json::from_str(&answer).unwrap();
    for ((m, ours), theirs) in messages.iter().zip(&ours).zip(&theirs) {
        assert_eq!(ours, theirs, "{m:?}");
    }
    assert_eq!(ours.len(), theirs.len());
}

// --- histories ---------------------------------------------------------------------------------------------------------------------

fn git(root: &Path, args: &[&str]) -> String {
    let out = TestCommand::new("git")
        .current_dir(root)
        .envs([("GIT_AUTHOR_NAME", "t"), ("GIT_AUTHOR_EMAIL", "t@example.invalid")])
        .envs([("GIT_COMMITTER_NAME", "t"), ("GIT_COMMITTER_EMAIL", "t@example.invalid")])
        .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A repository whose commits carry `messages`, oldest first: built once for each `name`, copied for the test. Another list needs another
/// name: a template that is built removes those of its own name with other contents, also while another test copies one.
fn repo(name: &str, messages: &[&str]) -> tempfile::TempDir {
    let made = template_with(
        &format!("commit-lint-{name}"),
        include_str!("commit_lint.rs"),
        messages,
        |b, _, messages| {
            git(b, &["init", "-q", "-b", "main"]);
            lf_only(b);
            for m in messages {
                git(b, &["commit", "-q", "--allow-empty", "-m", m]);
            }
        },
    );
    let d = tempfile::tempdir().unwrap();
    copy_tree(&made, d.path());
    d
}

fn sha(root: &Path, rev: &str) -> String {
    git(root, &["rev-parse", rev])
}

fn lint_main(argv: &[&str], cwd: &Path, rule: &str, strict: bool) -> (i32, String) {
    let argv: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
    let env = Env {
        cwd,
        reland_rule: rule,
        strict_unmeasured: strict,
    };
    let mut err = Vec::new();
    let code = commit_lint::main(&argv, &env, &mut err);
    (code, String::from_utf8_lossy(&err).into_owned())
}

#[test]
fn commit_lint_file_and_usage_exit_codes() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("m.txt"), "feat: ok\n").unwrap();
    std::fs::write(d.path().join("bad.txt"), "feat: ok\n\nCo-Authored-By: x <y@z>\n").unwrap();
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
        let code = paddock_dev::check::conformance::run(&argv, &mut out, &mut err, &|_| None, false);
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
    let d = repo("waiver", &["feat: one", "wip: not conventional", "fix: three"]);
    let s = sha(d.path(), "HEAD~1");
    if let Some(w) = waiver {
        std::fs::write(d.path().join("paddock.waivers.toml"), w(&s)).unwrap();
    }
    (d, s)
}

fn w(path: &str) -> String {
    format!("[[waiver]]\ncheck = \"C23\"\npath = \"{path}\"\nreason = \"unshared branch\"\n")
}

fn range(dir: &Path, r: &str) -> (i32, String) {
    lint_main(&["--range", r], dir, RELAND_RULE_COMMIT, false)
}

#[test]
fn commit_lint_range_an_unwaived_bad_commit_fails_a_waived_one_passes_and_is_printed() {
    let (none, _) = waiver_repo(None);
    assert_eq!(range(none.path(), "HEAD").0, 1);
    let (short, s) = waiver_repo(Some(&|s: &str| w(&format!("commit {}", &s[..10]))));
    let (code, out) = range(short.path(), "HEAD");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(&format!("waived: {} wip: not conventional (unshared branch)", &s[..10])),
        "{out}"
    );
    let (full, _) = waiver_repo(Some(&|s: &str| w(&format!("commit {s}"))));
    assert_eq!(range(full.path(), "HEAD").0, 0, "a full sha is accepted too");
    let (upper, _) = waiver_repo(Some(&|s: &str| w(&format!("commit {}", s.to_uppercase()))));
    assert_eq!(range(upper.path(), "HEAD").0, 0, "in any case");
    let (other, _) = waiver_repo(Some(&|_: &str| w("commit 0123456789")));
    assert_eq!(range(other.path(), "HEAD").0, 1, "a waiver for another commit waives nothing");
}

#[test]
fn commit_lint_range_a_waiver_with_a_date_does_not_apply_and_an_unused_or_other_checks_one_does_not_fail() {
    let (dated, _) = waiver_repo(Some(&|s: &str| w(&format!("commit {}", &s[..10])) + "expires = \"2999-01-01\"\n"));
    let (code, out) = range(dated.path(), "HEAD");
    assert_eq!(code, 1);
    assert!(out.contains("a waiver has no date"), "{out}");
    let (unused, _) = waiver_repo(Some(&|s: &str| w(&format!("commit {}", &s[..10]))));
    let (code, out) = range(unused.path(), "HEAD~1..HEAD");
    assert_eq!(code, 0, "the waived commit is outside the range");
    assert!(!out.contains("waives nothing") && !out.contains("W003"), "{out}");
    let (other, _) = waiver_repo(Some(&|s: &str| w(&format!("commit {}", &s[..10])).replace("C23", "C15")));
    assert_eq!(range(other.path(), "HEAD").0, 1, "waivers of other checks are ignored");
    for bad in ["commit *", "commit 5*", "commit abc", "commit 0123456789abcdef"] {
        let (d, _) = waiver_repo(Some(&|_: &str| w(bad)));
        let (code, out) = range(d.path(), "HEAD");
        assert_eq!(code, 1, "{bad}");
        assert!(out.contains("commit waiver"), "{bad}: {out}");
    }
}

#[test]
fn commit_lint_first_parent_also_lints_the_merge_commit_itself() {
    let d = repo("one", &["feat: one"]);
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
    let d = repo("too-long", &["feat: ok", &format!("feat: {}", "y".repeat(100))]);
    let (code, out) = range(d.path(), "HEAD~1..HEAD");
    assert_eq!(code, 1);
    assert!(
        out.contains("Reword the commit before it lands") && !out.contains("Nothing was committed"),
        "{out}"
    );
}

/// A history with re-lands before and after the commit that introduces the rule.
fn reland_history() -> (tempfile::TempDir, String) {
    let d = repo(
        "reland",
        &[
            "feat: one",
            "revert: reapply old one",
            "feat: the rule lands",
            "revert(ci): reapply new one",
            "Reapply \"feat: fine\"\n\nThis reverts commit 0123456789abcdef0123456789abcdef01234567.",
        ],
    );
    let rule = sha(d.path(), "HEAD~2");
    (d, rule)
}

#[test]
fn commit_lint_range_judges_a_reland_that_descends_from_the_rule_commit_and_only_that() {
    let (d, rule) = reland_history();
    let (code, out) = lint_main(&["--range", "HEAD~4..HEAD"], d.path(), &rule, false);
    assert_eq!(code, 1);
    assert_eq!(out.lines().filter(|l| l.contains("git revert <sha>")).count(), 1, "{out}");
    assert!(!out.contains("old one"), "{out}");
    let clean = repo("reland-clean", &["feat: one", "revert: reapply old one", "feat: the rule lands"]);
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

/// The program itself, in a repository that lacks the rule's commit: whether the rule holds for this commit is not known. In CI that is
/// a failure, on a person's machine a warning.
#[test]
fn a_clone_without_the_rules_commit_fails_in_ci_and_warns_elsewhere() {
    let d = repo("no-rule-commit", &["feat: first", "revert: reapply x"]);
    for (ci, code, word) in [("true", 1, "re-land"), ("", 0, "warning:")] {
        let out = crate::dev_bin::command()
            .args(["conformance", "commit-lint", "--range", "HEAD~1..HEAD"])
            .current_dir(d.path())
            .env("CI", ci)
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert_eq!(out.status.code(), Some(code), "CI={ci}: {said}");
        assert!(said.contains(word) && said.contains(&RELAND_RULE_COMMIT[..10]), "CI={ci}: {said}");
    }
}

/// In a cut clone git answers "no" to "does it descend from the rule's commit?" although the way may lie behind the cut.
#[test]
fn a_history_that_git_cannot_answer_for_is_not_known_and_never_no() {
    let (d, _) = reland_history();
    let old = sha(d.path(), "HEAD~4");
    let side = git(d.path(), &["commit-tree", "HEAD^{tree}", "-m", "feat: beside it"]);
    std::fs::write(d.path().join(".git/shallow"), format!("{}\n", sha(d.path(), "HEAD~2"))).unwrap();
    for rule in [&side, &old] {
        let (code, out) = lint_main(&["--range", "HEAD~2..HEAD"], d.path(), rule, false);
        assert_eq!(code, 2, "{out}");
        assert!(out.contains("not known") && out.contains("git fetch --unshallow"), "{out}");
    }
}

#[test]
fn a_range_that_git_cannot_read_is_said_with_gits_words() {
    let d = repo("one", &["feat: one"]);
    let (code, out) = range(d.path(), "nowhere..HEAD");
    assert_eq!(code, 2);
    assert!(out.starts_with("commit-lint: ") && out.contains("nowhere..HEAD"), "{out}");
    assert_eq!(range(tempfile::tempdir().unwrap().path(), "HEAD").0, 2, "no repository");
}

#[test]
fn a_message_that_is_not_utf_8_is_still_judged() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("m");
    std::fs::write(&file, b"fix: caf\xe9\n\nCo-Authored-By: x <y@z>\n").unwrap();
    let (code, out) = lint_main(&["--file", &file.to_string_lossy()], d.path(), RELAND_RULE_COMMIT, false);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Co-Authored-By"), "{out}");
}
