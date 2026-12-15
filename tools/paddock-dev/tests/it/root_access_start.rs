//! `./dev` stops at its start, with one line naming the cause, when the worktree root exists and cannot be read (user decision 421).
//! The unit tests of `root_access` judge the verdict; this one runs the built binary, so it fails when the call in `cli.rs` is removed
//! (ER-33). The root is a temporary folder named through `PADDOCK_WORKTREE_ROOT`, never a machine path (ER-62).
// windows-twin: none: it makes a folder unreadable with mode 000; the pure verdict is unit-tested on every OS (root_access.rs)
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;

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
