//! docs/benchmarks.md keeps both sides when two branches each append a results section (user decision 232, 2026-12-03).
//!
//! The file is append-only results that conflicted on most trains. Git's built-in `merge=union` keeps both sides but, measured here by
//! the control, glues the second heading to the first section's last line (the blank line both sides added is one shared line: the same
//! drop that the lessons log lost four times, docs/lessons.md 2026-11-21). So the file takes the repository's strict append driver
//! (`merge=append`, `./dev merge append-driver`), which keeps two appended sections and the blank line between them, and leaves any other overlap a conflict. The attribute is read
//! from the real `.gitattributes` through git itself (ER-42); the scratch repository is a copy of a template built once per machine
//! (rule 102).
// windows-twin: none: git runs the driver through `sh` with a Unix path of the binary (as lessons_merge.rs)
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_testkit::TestCommand;
use paddock_testkit::git_fixture::{copy_tree, lf_only, template_with};
use std::path::{Path, PathBuf};
use std::process::Output;

const FILE: &str = "docs/benchmarks.md";
const BASE: &str = "# Benchmarks\n\nIntro.\n\n## Old\n| case | ms |\n|---|---|\n| a | 1 |\n";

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

/// The merge driver name the real repository's `.gitattributes` gives docs/benchmarks.md (`unspecified` when it has none).
fn real_driver() -> String {
    let root = crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let out = git(&root, &["check-attr", "merge", "--", FILE]);
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    text.rsplit(": ").next().unwrap().to_string()
}

/// Two branches `a` and `b` that each append a results section, from `main`, one commit each: built once per machine for an attribute
/// value (the recipe is this file's text, the name carries the attribute).
fn template_for(attribute: &str) -> PathBuf {
    let name = format!("benchmarks-merge-{attribute}");
    template_with(&name, include_str!("benchmarks_merge.rs"), &[attribute], |build, _ready, inputs| {
        let [attribute] = inputs else { unreachable!() };
        git(build, &["init", "-q", "-b", "main"]);
        lf_only(build);
        std::fs::create_dir_all(build.join("docs")).unwrap();
        std::fs::write(build.join(FILE), BASE).unwrap();
        std::fs::write(build.join(".gitattributes"), format!("/{FILE} merge={attribute}\n")).unwrap();
        ok(build, &["add", "-A"]);
        ok(build, &["commit", "-q", "-m", "base"]);
        for (branch, tag) in [("a", "A"), ("b", "B")] {
            ok(build, &["checkout", "-q", "-b", branch, "main"]);
            let text = format!("{BASE}\n## New {tag}\n| case | ms |\n|---|---|\n| {} | 2 |\n", tag.to_lowercase());
            std::fs::write(build.join(FILE), text).unwrap();
            ok(build, &["commit", "-q", "-am", branch]);
        }
        ok(build, &["checkout", "-q", "main"]);
    })
}

/// Merges `a` then `b` into main in a private copy; the second merge's status and the file.
fn merged(attribute: &str, driver: bool) -> (bool, String) {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("repo");
    copy_tree(&template_for(attribute), &root);
    if driver {
        // The driver is per clone configuration (`./dev hooks install` sets it); the binary is the one under test.
        let command = format!("{} merge append-driver %O %A %B %P", crate::dev_bin::PATH);
        ok(&root, &["config", "merge.append.driver", &command]);
    }
    ok(&root, &["merge", "-q", "--no-edit", "a"]);
    let second = git(&root, &["merge", "-q", "--no-edit", "b"]);
    (second.status.success(), std::fs::read_to_string(root.join(FILE)).unwrap())
}

fn glued(text: &str) -> bool {
    let lines: Vec<&str> = text.lines().collect();
    lines
        .iter()
        .enumerate()
        .any(|(i, l)| l.starts_with("## ") && i > 0 && !lines[i - 1].is_empty())
}

#[test]
fn the_real_gitattributes_gives_benchmarks_the_append_driver() {
    assert_eq!(real_driver(), "append", "{FILE} must be listed in .gitattributes with merge=append");
}

#[test]
fn control_gits_built_in_union_keeps_both_sections_but_glues_the_second_heading() {
    let (clean, text) = merged("union", false);
    assert!(clean);
    assert!(
        text.contains("## New A") && text.contains("## New B"),
        "both sections are kept:\n{text}"
    );
    assert!(
        glued(&text),
        "the union dropped the blank line (the control reproduces it):\n{text}"
    );
}

#[test]
fn the_repositorys_driver_keeps_both_sections_and_the_blank_line_before_each_heading() {
    let (clean, text) = merged(&real_driver(), true);
    assert!(clean, "the merge conflicted:\n{text}");
    assert!(!glued(&text), "a heading is glued:\n{text}");
    let want = format!("{BASE}\n## New A\n| case | ms |\n|---|---|\n| a | 2 |\n\n## New B\n| case | ms |\n|---|---|\n| b | 2 |\n");
    assert_eq!(text, want);
}

#[test]
fn a_clone_without_the_driver_conflicts_loudly_never_drops_a_side() {
    let (clean, text) = merged(&real_driver(), false);
    assert!(!clean, "a missing driver must not merge silently:\n{text}");
    assert!(text.contains("<<<<<<<"), "{text}");
}

/// The trial's merge (`ci dispatch --trial`) runs in the tool's own clone, which has no checkout and no configuration: git reads no
/// `.gitattributes` there unless told where (`--attr-source`) and knows no driver unless told (`-c merge.append.driver`). The control
/// is the same `merge-tree` with no arguments of the tool's: it conflicts, so the fixture shows what the arguments change.
fn trial_merge(with_tool_arguments: bool) -> (bool, String) {
    let scratch = tempfile::tempdir().unwrap();
    let work = scratch.path().join("work");
    copy_tree(&template_for(&real_driver()), &work);
    let bare = scratch.path().join("bare.git");
    ok(
        scratch.path(),
        &["clone", "-q", "--bare", work.to_str().unwrap(), bare.to_str().unwrap()],
    );
    let target = String::from_utf8(git(&bare, &["rev-parse", "a"]).stdout)
        .unwrap()
        .trim()
        .to_string();
    let branch = String::from_utf8(git(&bare, &["rev-parse", "b"]).stdout)
        .unwrap()
        .trim()
        .to_string();
    let mut args: Vec<String> = Vec::new();
    if with_tool_arguments {
        args.extend(paddock_dev::ci_runs::trial::merge_tree_args(
            Some(crate::dev_bin::PATH),
            &target,
            &branch,
        ));
    } else {
        args.extend(["merge-tree", "--write-tree", &target, &branch].map(String::from));
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = git(&bare, &refs);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let tree = text.lines().next().unwrap_or("").to_string();
    let file = if out.status.success() {
        String::from_utf8(git(&bare, &["cat-file", "-p", &format!("{tree}:{FILE}")]).stdout).unwrap()
    } else {
        text
    };
    (out.status.success(), file)
}

#[test]
fn control_the_trials_clone_ignores_the_attribute_and_conflicts_without_the_tools_arguments() {
    let (clean, text) = trial_merge(false);
    assert!(!clean, "the plain merge-tree of a bare clone reads no attribute:\n{text}");
}

#[test]
fn the_trials_merge_keeps_both_sections_with_the_blank_line() {
    let (clean, text) = trial_merge(true);
    assert!(clean, "the trial merge conflicted:\n{text}");
    assert!(!glued(&text), "a heading is glued:\n{text}");
    assert!(text.contains("## New A") && text.contains("## New B"), "{text}");
}
