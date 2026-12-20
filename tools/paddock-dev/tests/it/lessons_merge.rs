//! The merge driver of docs/lessons.md (`merge=append`, `./dev merge append-driver`): real three-way merges. Two branches that each append
//! a section keep both, with the blank line before each heading (git's union glued the second heading on: 9ec43be3c, b9bf5fc4b, 75ce0d2c8,
//! 5c241d93f). The shape of merge cc0675f344: main corrects a line and a branch adds an entry beside it; union kept the old line next to
//! the corrected one with no conflict, and with fix/debrief-unit-waits it reached main. The append driver leaves that a conflict. The
//! controls run the same merges with the union attribute and show both faults, so each fixture is known to reproduce them (ER-33).
// windows-twin: none: the driver is run by git through `sh`, with a Unix path of the binary; the pure part is unit-tested on every OS (append_driver.rs)
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::process::Output;

#[allow(clippy::disallowed_methods, reason = "a test runs git in a throw-away repository")]
fn git(cwd: &Path, args: &[&str]) -> Output {
    std::process::Command::new("git")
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

const BASE: &str = "# Lessons\n\nIntro.\n\n## Old\n- wrong claim\n- keep\n";
const FILE: &str = "docs/lessons.md";

/// Branches `a` and `b` off main, each with its edit applied to the file, merged one after the other into main; returns the second
/// merge's status and the file. `attribute` is the `merge=` value, `driver` whether the clone has `merge.append.driver` set.
fn merged(attribute: &str, driver: bool, edits: [&dyn Fn(&str) -> String; 2]) -> (bool, String) {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    std::fs::create_dir_all(root.join("docs")).unwrap();
    std::fs::write(root.join(FILE), BASE).unwrap();
    std::fs::write(root.join(".gitattributes"), format!("/{FILE} merge={attribute}\n")).unwrap();
    ok(root, &["init", "-q", "-b", "main"]);
    ok(root, &["add", "-A"]);
    ok(root, &["commit", "-q", "-m", "base"]);
    if driver {
        let command = format!("{} merge append-driver %O %A %B %P", crate::dev_bin::PATH);
        ok(root, &["config", "merge.append.driver", &command]);
    }
    for (name, edit) in ["a", "b"].into_iter().zip(edits) {
        ok(root, &["checkout", "-q", "-b", name, "main"]);
        std::fs::write(root.join(FILE), edit(BASE)).unwrap();
        ok(root, &["commit", "-q", "-am", name]);
    }
    ok(root, &["checkout", "-q", "main"]);
    ok(root, &["merge", "-q", "--no-edit", "a"]);
    let second = git(root, &["merge", "-q", "--no-edit", "b"]);
    (second.status.success(), std::fs::read_to_string(root.join(FILE)).unwrap())
}

fn add_a(t: &str) -> String {
    format!("{t}\n## New A\n- a\n")
}
fn add_b(t: &str) -> String {
    format!("{t}\n## New B\n- b\n")
}
/// Main corrects a line.
fn correct(t: &str) -> String {
    t.replace("- wrong claim\n", "- right claim\n")
}
/// The branch adds an entry right beside it.
fn add_beside(t: &str) -> String {
    t.replace("- wrong claim\n", "- wrong claim\n- new entry\n")
}

fn glued(text: &str) -> bool {
    let lines: Vec<&str> = text.lines().collect();
    lines
        .iter()
        .enumerate()
        .any(|(i, l)| l.starts_with("## ") && i > 0 && !lines[i - 1].is_empty())
}

#[test]
fn control_gits_plain_union_merge_glues_the_second_heading() {
    let (clean, text) = merged("union", false, [&add_a, &add_b]);
    assert!(clean);
    assert!(text.contains("## New A") && text.contains("## New B"), "both sections are kept");
    assert!(glued(&text), "the union dropped the blank line:\n{text}");
}

#[test]
fn control_union_brings_back_a_line_main_corrected_with_no_conflict() {
    let (clean, text) = merged("union", false, [&correct, &add_beside]);
    assert!(clean, "union calls it clean:\n{text}");
    assert!(
        text.contains("- right claim") && text.contains("- wrong claim"),
        "the old line is back:\n{text}"
    );
}

#[test]
fn the_append_driver_keeps_both_sections_and_the_blank_line_before_each_heading() {
    let (clean, text) = merged("append", true, [&add_a, &add_b]);
    assert!(clean, "the merge conflicted:\n{text}");
    assert!(!glued(&text), "a heading is glued:\n{text}");
    assert_eq!(text, format!("{BASE}\n## New A\n- a\n\n## New B\n- b\n"));
}

#[test]
fn a_section_that_starts_with_a_plain_line_stays_apart_from_the_next_one() {
    let a = |t: &str| format!("{t}\nMeasuring (2026-11-24)\n- m\n");
    let (clean, text) = merged("append", true, [&a, &add_b]);
    assert!(clean, "{text}");
    assert_eq!(text, format!("{BASE}\nMeasuring (2026-11-24)\n- m\n\n## New B\n- b\n"));
}

#[test]
fn the_append_driver_does_not_bring_back_a_line_main_corrected() {
    let (clean, text) = merged("append", true, [&correct, &add_beside]);
    assert!(!clean, "a changed line beside an append is a conflict:\n{text}");
    assert!(text.contains("<<<<<<<"), "{text}");
}

#[test]
fn a_clone_without_the_driver_gets_a_conflict_not_a_silent_drop() {
    let (clean, text) = merged("append", false, [&add_a, &add_b]);
    assert!(!clean, "a missing driver must not merge silently:\n{text}");
    assert!(text.contains("<<<<<<<"), "{text}");
}
