//! `./dev merge intake-reverts` and its push-gate row (user decision 224, 2026-12-02): a merge in the pushed range that brings in the
//! revert of a merge its own branch held. A fixture repository (`paddock_testkit::git_fixture`, rule 102) holds the incident's
//! history in five branches that share one `main`: the branch merges `fix/x`, main reverts that merge, the branch merges main (the
//! positive control), and the cases that must stay quiet (a revert of work the branch never merged; a re-land by `git revert` of the
//! revert; a re-merge of the branch).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_testkit::TestCommand;
use paddock_testkit::git_fixture::{copy_tree, template};
use std::path::Path;

const WARNING: &str = "::error::merged-revert-intake";

#[allow(clippy::disallowed_methods)]
fn git(dir: &Path, args: &[&str]) -> String {
    let empty = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let out = TestCommand::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", empty)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .arg("-c")
        .arg("commit.gpgsign=false")
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(d: &Path, file: &str, subject: &str) {
    std::fs::write(d.join(file), format!("{file}\n")).unwrap();
    git(d, &["add", "--all"]);
    git(d, &["commit", "-q", "-m", subject]);
}

/// main: base, the merge `M` of `fix/x`, its revert `R`. Branches: `pre` (base + merge of fix/x), `lost` (pre + merge of main: the
/// incident), `never` (merged nothing of fix/x, then main), `reland` (lost + `git revert R`), `remerge` (lost + a new fix/x commit
/// merged again). Tags: `base`, `m`, `r`.
fn repo() -> tempfile::TempDir {
    let t = template("merged-intake", include_str!("merged_intake.rs"), |b, _| {
        git(b, &["init", "-q", "-b", "main"]);
        paddock_testkit::git_fixture::lf_only(b);
        commit(b, "base.txt", "base");
        git(b, &["tag", "base"]);
        git(b, &["checkout", "-q", "-b", "fix/x"]);
        commit(b, "x.txt", "feat: x");
        git(b, &["checkout", "-q", "main"]);
        git(b, &["merge", "-q", "--no-ff", "-m", "Merge branch 'fix/x'", "fix/x"]);
        git(b, &["tag", "m"]);
        git(b, &["revert", "-m", "1", "--no-edit", "m"]);
        git(b, &["tag", "r"]);
        commit(b, "other.txt", "feat: other");
        git(b, &["checkout", "-q", "-b", "pre", "base"]);
        commit(b, "topic.txt", "feat: topic");
        git(b, &["merge", "-q", "--no-ff", "-m", "Merge branch 'fix/x'", "fix/x"]);
        git(b, &["checkout", "-q", "-b", "lost", "pre"]);
        git(b, &["merge", "-q", "--no-ff", "-m", "Merge main into lost", "main"]);
        git(b, &["checkout", "-q", "-b", "never", "base"]);
        commit(b, "topic.txt", "feat: topic");
        git(b, &["merge", "-q", "--no-ff", "-m", "Merge main into never", "main"]);
        git(b, &["checkout", "-q", "-b", "reland", "lost"]);
        git(b, &["revert", "--no-edit", "r"]);
        git(b, &["checkout", "-q", "fix/x"]);
        commit(b, "x2.txt", "feat: x again");
        git(b, &["checkout", "-q", "-b", "remerge", "lost"]);
        git(b, &["merge", "-q", "--no-ff", "-m", "Merge branch 'fix/x'", "fix/x"]);
        git(b, &["checkout", "-q", "main"]);
    });
    let d = tempfile::tempdir().unwrap();
    copy_tree(&t, d.path());
    d
}

/// The output of `merge intake-reverts --range base..<tip>` in the fixture, with its exit code.
fn run(d: &Path, tip: &str) -> (i32, String) {
    let out = crate::dev_bin::command()
        .args(["merge", "intake-reverts", "--root"])
        .arg(d)
        .args(["--range", &format!("base..{tip}")])
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap(), text)
}

/// The positive control (ER-33): the branch merges fix/x, main reverts that merge, the branch merges main. One error line that names the
/// intake merge, the revert and the merge it undid, with the next step; the exit is 5 (decision 932 of 2026-12-23).
#[test]
fn a_merge_that_brings_in_the_revert_of_work_the_branch_merged_is_refused() {
    let d = repo();
    let (code, text) = run(d.path(), "lost");
    assert_eq!(code, 5, "a lost merge is a finding: {text}");
    let lines: Vec<&str> = text.lines().filter(|l| l.contains(WARNING)).collect();
    assert_eq!(lines.len(), 1, "{text}");
    let short = |rev: &str| git(d.path(), &["rev-parse", "--short=9", rev]);
    for (what, sha) in [
        ("intake merge", short("lost")),
        ("revert", short("r")),
        ("undone merge", short("m")),
    ] {
        assert!(lines[0].contains(&sha), "names the {what} {sha}: {text}");
    }
    assert!(
        lines[0].contains("fix/x") && lines[0].contains("re-merge fix/x or reland it"),
        "{text}"
    );
}

/// A revert of a merge the branch never held takes nothing from it.
#[test]
fn a_revert_of_work_the_branch_never_merged_is_quiet() {
    let d = repo();
    let (code, text) = run(d.path(), "never");
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("::error::"), "{text}");
}

/// A branch that relands the work after the revert (`git revert <revert>`) lost nothing.
#[test]
fn a_branch_that_relands_the_work_after_the_revert_is_quiet() {
    let d = repo();
    let (code, text) = run(d.path(), "reland");
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("::error::"), "{text}");
}

/// A branch that merges the reverted branch again after the intake merge has the work back.
#[test]
fn a_branch_that_merges_the_reverted_branch_again_is_quiet() {
    let d = repo();
    let (code, text) = run(d.path(), "remerge");
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("::error::"), "{text}");
}

/// A range with no merge (the branch before it merged main) says so out loud: nothing to read is not a warning.
#[test]
fn a_range_without_the_intake_merge_is_quiet() {
    let d = repo();
    let (code, text) = run(d.path(), "pre");
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("::error::"), "{text}");
    assert!(text.contains("no merge in base..pre brings in a revert"), "{text}");
}

/// A shallow or unreadable history is NOT MEASURED, never a pass (ER-33).
#[test]
fn a_range_that_is_not_a_range_is_not_measured() {
    let d = repo();
    let out = crate::dev_bin::command()
        .args(["merge", "intake-reverts", "--root"])
        .arg(d.path())
        .args(["--range", "lost"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("::error::merged-revert-intake NOT MEASURED"), "{text}");
    assert_eq!(out.status.code(), Some(6), "not measured is never a pass: {text}");
}
