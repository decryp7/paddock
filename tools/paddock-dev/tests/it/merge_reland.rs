//! `./dev merge reland <branch>` brings back a branch the train pulled (user decision 407; the charts-attempt-records case of train bl).
//!
//! The train merged `chore/charts-attempt-records`, then took it out again with a hand-made `revert: pull <branch> from <train>`. Merging
//! the target into the branch after that carries the revert in: the branch loses its own work (the control). `merge reland` finds the
//! live revert the way `merge sync-member` does (`merge_check::reverted_base`), reverts it onto the target and merges the branch's old tip,
//! so the result holds the target, the work and the branch's old tip, and a push of the branch is a fast-forward. The scratch repository
//! is a copy of a template built once per machine (rule 102); the real binary runs in it.
// windows-twin: none: the fixture is a Unix scratch repository (as lessons_merge.rs)
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_testkit::TestCommand;
use paddock_testkit::git_fixture::{copy_tree, lf_only, template};
use std::path::{Path, PathBuf};
use std::process::Output;

fn git(cwd: &Path, args: &[&str]) -> Output {
    TestCommand::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap()
}

fn ok(cwd: &Path, args: &[&str]) -> String {
    let out = git(cwd, args);
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// `main` with a file; branch `feat/x` with one commit adding `x.txt`; train `train/t` that merged it (with the tool's trailer) and then
/// pulled it with a hand-made revert that names no commit; HEAD on `feat/x`, as the author's worktree is.
fn template_repo() -> PathBuf {
    template("merge-reland-pulled-member", include_str!("merge_reland.rs"), |build, _ready| {
        ok(build, &["init", "-q", "-b", "main"]);
        lf_only(build);
        std::fs::write(build.join("a.txt"), "base\n").unwrap();
        ok(build, &["add", "-A"]);
        ok(build, &["commit", "-q", "-m", "base"]);
        ok(build, &["checkout", "-q", "-b", "feat/x"]);
        std::fs::write(build.join("x.txt"), "the work\n").unwrap();
        ok(build, &["add", "-A"]);
        ok(build, &["commit", "-q", "-m", "feat: the work"]);
        ok(build, &["checkout", "-q", "-b", "train/t", "main"]);
        ok(
            build,
            &[
                "merge",
                "--no-ff",
                "-q",
                "-m",
                "Merge feat/x into train/t",
                "-m",
                "Paddock-Member: feat/x",
                "feat/x",
            ],
        );
        ok(build, &["revert", "--no-edit", "-m", "1", "HEAD"]);
        ok(
            build,
            &[
                "commit",
                "-q",
                "--amend",
                "-m",
                "revert: pull feat/x from train t",
                "-m",
                "Red gate, pulled.",
            ],
        );
        ok(build, &["checkout", "-q", "feat/x"]);
    })
}

fn reland(root: &Path, extra: &[&str]) -> Output {
    TestCommand::new(crate::dev_bin::PATH)
        .args(["merge", "reland", "feat/x", "--base", "train/t", "--root"])
        .arg(root)
        .args(extra)
        .output()
        .unwrap()
}

fn copy() -> (tempfile::TempDir, PathBuf) {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("repo");
    copy_tree(&template_repo(), &root);
    (scratch, root)
}

#[test]
fn control_merging_the_train_into_the_pulled_branch_takes_its_work_out() {
    let (_s, root) = copy();
    ok(&root, &["merge", "-q", "--no-edit", "train/t"]);
    assert!(
        !root.join("x.txt").exists(),
        "the pull-out revert must reach the branch, or the fixture shows nothing (ER-33)"
    );
}

#[test]
fn reland_gives_the_branch_the_train_and_its_work_and_keeps_its_old_tip() {
    let (_s, root) = copy();
    let old_tip = ok(&root, &["rev-parse", "HEAD"]);
    let train = ok(&root, &["rev-parse", "train/t"]);
    let out = reland(&root, &[]);
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        ok(&root, &["symbolic-ref", "--short", "HEAD"]),
        "feat/x",
        "the branch stays checked out"
    );
    assert_eq!(std::fs::read_to_string(root.join("x.txt")).unwrap(), "the work\n");
    assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "base\n");
    for ancestor in [&train, &old_tip] {
        assert!(
            git(&root, &["merge-base", "--is-ancestor", ancestor, "HEAD"]).status.success(),
            "{ancestor} is part of the result"
        );
    }
    assert_eq!(ok(&root, &["status", "--porcelain", "--untracked-files=no"]), "");
}

#[test]
fn a_second_run_finds_nothing_to_reland() {
    let (_s, root) = copy();
    assert!(reland(&root, &[]).status.success());
    let head = ok(&root, &["rev-parse", "HEAD"]);
    let again = reland(&root, &[]);
    assert!(again.status.success(), "{}", String::from_utf8_lossy(&again.stderr));
    assert!(String::from_utf8_lossy(&again.stdout).contains("nothing to re-land"));
    assert_eq!(ok(&root, &["rev-parse", "HEAD"]), head, "no second commit");
}

#[test]
fn a_branch_the_train_never_pulled_is_left_alone() {
    let (_s, root) = copy();
    ok(&root, &["checkout", "-q", "-b", "feat/other", "main"]);
    let head = ok(&root, &["rev-parse", "HEAD"]);
    let out = TestCommand::new(crate::dev_bin::PATH)
        .args(["merge", "reland", "feat/other", "--base", "train/t", "--root"])
        .arg(&root)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("nothing to re-land"));
    assert_eq!(ok(&root, &["rev-parse", "HEAD"]), head);
}

/// The e2e-prod-build-all case of train bp: the train's revert is the one `git revert -m 1` writes (`Revert "Merge ... into ..."`, with the
/// `This reverts commit` line), so the reader finds it by that line and not by a pull subject. The member has two commits.
fn template_default_revert() -> PathBuf {
    template("merge-reland-default-revert", include_str!("merge_reland.rs"), |build, _ready| {
        ok(build, &["init", "-q", "-b", "main"]);
        lf_only(build);
        std::fs::write(build.join("a.txt"), "base\n").unwrap();
        ok(build, &["add", "-A"]);
        ok(build, &["commit", "-q", "-m", "base"]);
        ok(build, &["checkout", "-q", "-b", "feat/x"]);
        for (f, c) in [("x.txt", "the work\n"), ("y.txt", "more work\n")] {
            std::fs::write(build.join(f), c).unwrap();
            ok(build, &["add", "-A"]);
            ok(build, &["commit", "-q", "-m", "feat: work"]);
        }
        ok(build, &["checkout", "-q", "-b", "train/t", "main"]);
        ok(
            build,
            &[
                "merge",
                "--no-ff",
                "-q",
                "-m",
                "Merge feat/x into train/t",
                "-m",
                "Paddock-Member: feat/x",
                "feat/x",
            ],
        );
        ok(build, &["revert", "--no-edit", "-m", "1", "HEAD"]);
        ok(build, &["checkout", "-q", "feat/x"]);
    })
}

#[test]
fn a_default_git_revert_of_the_train_merge_is_found_and_reland_restores_every_commit() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("repo");
    copy_tree(&template_default_revert(), &root);
    let old_tip = ok(&root, &["rev-parse", "HEAD"]);
    ok(&root, &["merge", "-q", "--no-edit", "train/t"]);
    assert!(!root.join("y.txt").exists(), "the control: the revert reaches the branch (ER-33)");
    ok(&root, &["reset", "-q", "--hard", &old_tip]);
    let out = reland(&root, &[]);
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::fs::read_to_string(root.join("x.txt")).unwrap(), "the work\n");
    assert_eq!(std::fs::read_to_string(root.join("y.txt")).unwrap(), "more work\n");
    assert!(git(&root, &["merge-base", "--is-ancestor", &old_tip, "HEAD"]).status.success());
}

#[test]
fn a_dirty_tree_is_refused_with_one_error_line_and_nothing_changes() {
    let (_s, root) = copy();
    std::fs::write(root.join("a.txt"), "edited\n").unwrap();
    let head = ok(&root, &["rev-parse", "HEAD"]);
    let out = reland(&root, &[]);
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(err.lines().filter(|l| l.contains("::error::")).count(), 1, "{err}");
    assert!(err.contains("uncommitted changes") && err.contains("Next step"), "{err}");
    assert_eq!(ok(&root, &["rev-parse", "HEAD"]), head);
}
