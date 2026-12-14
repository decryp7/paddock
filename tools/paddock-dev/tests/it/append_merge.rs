//! CHANGELOG.md takes the strict append driver (`merge=append`, `./dev merge append-driver`; user decision 258, 2026-12-04).
//!
//! Two branches that each add an entry at the same place conflict under git's plain merge (both inserted at one point). The driver runs
//! `git merge-file` and resolves only a conflict hunk whose base side is empty (both sides only added), keeping ours then theirs. Any
//! other overlap (the same entry edited, a heading changed, an entry deleted beside an append) stays a real conflict. The controls run
//! the same merges without the driver and show the conflict, so each fixture is known to reproduce it (ER-33). The attribute is read
//! from the real `.gitattributes` through git itself (ER-42); the scratch repositories are copies of templates built once per machine
//! (rule 102).
// windows-twin: none: git runs the driver through `sh` with a Unix path of the binary (as lessons_merge.rs)
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_testkit::TestCommand;
use paddock_testkit::git_fixture::{copy_tree, lf_only, template};
use std::path::{Path, PathBuf};
use std::process::Output;

const FILE: &str = "CHANGELOG.md";

/// The repository's CHANGELOG shape: entries are `### ` blocks under `## Unreleased`, newest first.
const BASE: &str = "# Changelog\n\nIntro.\n\n## Unreleased\n\n### Old\n- x\n\n### Older\n- y\n";
/// The Keep a Changelog shape: bullets under `### Added` and `### Fixed`.
const KEEP: &str = "# Changelog\n\n## [Unreleased]\n\n### Added\n- x\n\n### Fixed\n- f\n\n## [1.0.0]\n\n### Added\n- first\n";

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

fn ok(cwd: &Path, args: &[&str]) {
    let out = git(cwd, args);
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// The merge driver name the real repository's `.gitattributes` gives CHANGELOG.md (`unspecified` when it has none).
fn real_driver() -> String {
    let root = crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let out = git(&root, &["check-attr", "merge", "--", FILE]);
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    text.rsplit(": ").next().unwrap().to_string()
}

/// A repository with `main` at `base` and branches `a` and `b`, one commit each from `main`, built once per machine for a case.
fn template_for(case: &str, base: &str, a: &str, b: &str) -> PathBuf {
    template(&format!("append-merge-{case}"), include_str!("append_merge.rs"), |build, _ready| {
        git(build, &["init", "-q", "-b", "main"]);
        lf_only(build);
        std::fs::write(build.join(FILE), base).unwrap();
        std::fs::write(build.join(".gitattributes"), format!("/{FILE} merge=append\n")).unwrap();
        ok(build, &["add", "-A"]);
        ok(build, &["commit", "-q", "-m", "base"]);
        for (branch, text) in [("a", a), ("b", b)] {
            ok(build, &["checkout", "-q", "-b", branch, "main"]);
            std::fs::write(build.join(FILE), text).unwrap();
            ok(build, &["commit", "-q", "-am", branch]);
        }
        ok(build, &["checkout", "-q", "main"]);
    })
}

/// Merges `a` then `b` into main in a private copy; the second merge's status and the file.
fn merged(case: &str, base: &str, a: &str, b: &str, driver: bool) -> (bool, String) {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("repo");
    copy_tree(&template_for(case, base, a, b), &root);
    if driver {
        // The driver is per clone configuration (`./dev hooks install` sets it); the binary is the one under test.
        let command = format!("{} merge append-driver %O %A %B %P", crate::dev_bin::PATH);
        ok(&root, &["config", "merge.append.driver", &command]);
    }
    ok(&root, &["merge", "-q", "--no-edit", "a"]);
    let second = git(&root, &["merge", "-q", "--no-edit", "b"]);
    (second.status.success(), std::fs::read_to_string(root.join(FILE)).unwrap())
}

fn top(base: &str, entry: &str) -> String {
    base.replace("## Unreleased\n\n", &format!("## Unreleased\n\n{entry}"))
}

#[test]
fn the_real_gitattributes_gives_the_changelog_the_append_driver() {
    assert_eq!(real_driver(), "append", "{FILE} must be listed in .gitattributes with merge=append");
}

#[test]
fn control_without_the_driver_two_entries_at_the_same_place_conflict() {
    let (a, b) = (top(BASE, "### New A\n- a\n\n"), top(BASE, "### New B\n- b\n\n"));
    let (clean, text) = merged("top-control", BASE, &a, &b, false);
    assert!(!clean, "a missing driver must not merge silently:\n{text}");
    assert!(text.contains("<<<<<<<"), "{text}");
}

#[test]
fn two_entries_added_at_the_top_keep_both_ours_first() {
    let (a, b) = (top(BASE, "### New A\n- a\n\n"), top(BASE, "### New B\n- b\n\n"));
    let (clean, text) = merged("top", BASE, &a, &b, true);
    assert!(clean, "the merge conflicted:\n{text}");
    assert_eq!(text, top(BASE, "### New A\n- a\n\n### New B\n- b\n\n"));
}

#[test]
fn two_entries_added_at_the_end_keep_both_with_a_blank_line_between() {
    let (a, b) = (format!("{BASE}\n### New A\n- a\n"), format!("{BASE}\n### New B\n- b\n"));
    let (clean, text) = merged("end", BASE, &a, &b, true);
    assert!(clean, "the merge conflicted:\n{text}");
    assert_eq!(text, format!("{BASE}\n### New A\n- a\n\n### New B\n- b\n"));
}

#[test]
fn two_bullets_under_the_same_keep_a_changelog_section_keep_both_ours_first() {
    let (a, b) = (KEEP.replacen("- x\n", "- x\n- a\n", 1), KEEP.replacen("- x\n", "- x\n- b\n", 1));
    let (clean, text) = merged("keep-same", KEEP, &a, &b, true);
    assert!(clean, "the merge conflicted:\n{text}");
    assert_eq!(text, KEEP.replacen("- x\n", "- x\n- a\n- b\n", 1));
}

#[test]
fn control_without_the_driver_two_bullets_under_one_section_conflict() {
    let (a, b) = (KEEP.replacen("- x\n", "- x\n- a\n", 1), KEEP.replacen("- x\n", "- x\n- b\n", 1));
    let (clean, text) = merged("keep-same-control", KEEP, &a, &b, false);
    assert!(!clean && text.contains("<<<<<<<"), "{text}");
}

#[test]
fn bullets_in_different_keep_a_changelog_sections_merge_clean() {
    let (a, b) = (KEEP.replacen("- x\n", "- x\n- a\n", 1), KEEP.replacen("- f\n", "- f\n- b\n", 1));
    let (clean, text) = merged("keep-different", KEEP, &a, &b, true);
    assert!(clean, "the merge conflicted:\n{text}");
    assert_eq!(text, KEEP.replacen("- x\n", "- x\n- a\n", 1).replacen("- f\n", "- f\n- b\n", 1));
}

#[test]
fn both_sides_editing_one_entry_conflict() {
    let (a, b) = (
        BASE.replace("- x\n", "- x changed by a\n"),
        BASE.replace("- x\n", "- x changed by b\n"),
    );
    let (clean, text) = merged("edit", BASE, &a, &b, true);
    assert!(!clean, "an edit of one entry on both sides must conflict:\n{text}");
    assert!(
        text.contains("<<<<<<<") && text.contains("changed by a") && text.contains("changed by b"),
        "{text}"
    );
}

#[test]
fn a_heading_changed_on_both_sides_conflicts() {
    let (a, b) = (BASE.replace("### Old\n", "### Old A\n"), BASE.replace("### Old\n", "### Old B\n"));
    let (clean, text) = merged("heading", BASE, &a, &b, true);
    assert!(!clean, "a heading changed on both sides must conflict:\n{text}");
    assert!(text.contains("<<<<<<<"), "{text}");
}

#[test]
fn a_delete_beside_an_append_conflicts_and_drops_nothing() {
    let a = BASE.replace("\n### Older\n- y\n", "");
    let b = format!("{BASE}\n### New B\n- b\n");
    let (clean, text) = merged("delete", BASE, &a, &b, true);
    assert!(!clean, "a delete beside an append must conflict:\n{text}");
    assert!(text.contains("<<<<<<<") && text.contains("- y") && text.contains("New B"), "{text}");
}

#[test]
fn the_driver_fails_loudly_for_a_path_without_a_rule() {
    let d = tempfile::tempdir().unwrap();
    for f in ["base", "ours", "theirs"] {
        std::fs::write(d.path().join(f), "x\n").unwrap();
    }
    let out = crate::dev_bin::command()
        .args(["merge", "append-driver"])
        .args(["base", "ours", "theirs"].map(|f| d.path().join(f)))
        .arg("docs/other.md")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("::error::append-driver") && err.contains("docs/other.md"), "{err}");
}

/// The trial's `git merge-tree` clone has no configuration: the tool names its driver for the one attribute value, as for `lessons`.
#[test]
fn the_trials_merge_names_the_append_driver_too() {
    let args = paddock_dev::ci_runs::trial::merge_tree_args(Some("/x/dev"), "t", "b");
    assert!(
        args.iter()
            .any(|a| a.starts_with("merge.append.driver='/x/dev' merge append-driver %O %A %B %P")),
        "{args:?}"
    );
}

/// A worktree shares the clone's configuration (git-config: `--local` is the common config file), so the driver `./dev hooks install`
/// sets in the clone is the one a train worktree made by `git worktree add` (what `./dev worktree add` runs) merges with.
#[test]
fn a_linked_worktree_sees_the_clones_driver_setting() {
    let scratch = tempfile::tempdir().unwrap();
    let main = scratch.path().join("main");
    std::fs::create_dir_all(&main).unwrap();
    ok(&main, &["init", "-q", "-b", "main"]);
    std::fs::write(main.join("f"), "x\n").unwrap();
    ok(&main, &["add", "-A"]);
    ok(&main, &["commit", "-q", "-m", "base"]);
    ok(
        &main,
        &["config", "--local", "merge.append.driver", "./dev merge append-driver %O %A %B %P"],
    );
    let wt = scratch.path().join("wt");
    ok(&main, &["worktree", "add", "-q", "-b", "train", wt.to_str().unwrap()]);
    let out = git(&wt, &["config", "--get", "merge.append.driver"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "./dev merge append-driver %O %A %B %P");
}
