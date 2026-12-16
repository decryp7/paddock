//! `./dev` stops at its start, with one line naming the cause, when the worktree root exists and cannot be read (user decision 421).
//! The unit tests of `root_access` judge the verdict; this one runs the built binary, so it fails when the call in `cli.rs` is removed
//! (ER-33). The root is a temporary folder named through `PADDOCK_WORKTREE_ROOT`, never a machine path (ER-62).
// windows-twin: none: it makes a folder unreadable with mode 000; the pure verdict is unit-tested on every OS (root_access.rs)
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![cfg(unix)]

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;

/// A worktree root that exists and cannot be read, or `None` for a process that ignores file modes (root).
fn unreadable_root(parent: &std::path::Path) -> Option<std::path::PathBuf> {
    let root = parent.join("wt");
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read_dir(&root).is_ok() {
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        return None;
    }
    Some(root)
}

/// The PreToolUse guard answers with its own JSON and exit 0 whatever the disk says (review br-ports-review-2026-12-16, P1 1): Claude
/// Code treats any other exit code as a non-blocking hook error and runs the tool call, so a start check that stopped the hook with
/// exit 6 would let the very calls it guards through. The original member ran the check only after the early returns of `run`; the
/// split's dispatcher must keep the hook (and the other commands with their own output contract) out of it.
#[test]
fn the_guard_hook_still_denies_with_exit_0_on_an_unreadable_worktree_root() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(root) = unreadable_root(tmp.path()) else { return };
    let mut child = crate::dev_bin::command()
        .args(["hook", "pre-tool-use"])
        .env("PADDOCK_WORKTREE_ROOT", &root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A call the guard denies on any machine: a forced push (rule: never force-push).
    let call = r#"{"session_id":"s","cwd":"/","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"git push --force origin main"}}"#;
    child.stdin.take().unwrap().write_all(call.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "the hook exits 0 always: {text}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("\"permissionDecision\""),
        "the hook prints its deny decision on standard output: {text}"
    );
    assert!(!text.contains("cannot be read"), "the start check did not run for the hook: {text}");
}

#[test]
fn the_binary_stops_at_start_on_an_unreadable_worktree_root_with_one_line() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("wt");
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read_dir(&root).is_ok() {
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        return; // a process that ignores file modes (root) cannot make the root unreadable
    }
    let out = crate::dev_bin::command()
        .args(["worktree", "list"])
        .env("PADDOCK_WORKTREE_ROOT", &root)
        .output()
        .unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_ne!(out.status.code(), Some(0), "{text}");
    let lines: Vec<&str> = text.lines().filter(|l| l.contains("cannot be read")).collect();
    assert_eq!(lines.len(), 1, "one line names the cause: {text}");
    assert!(
        lines[0].contains(&root.display().to_string()) && lines[0].contains("Privacy & Security"),
        "{text}"
    );
}
