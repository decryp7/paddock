//! C57 (no tracked file is a symlink), ported from the JavaScript host (decision 371): the Rust check against the JavaScript check's
//! answers, on fixture repositories and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{git, hold, live_tree_sound, tree_of};
use std::path::Path;

/// Adds a symlink entry (mode 120000) pointing at `target` to the index of the repository at `root`, at `path`: what `git add` of a
/// symlink records, on every OS (a Windows checkout may have no symlinks on disk; the check reads only the index).
fn add_link(root: &Path, path: &str, target: &str) {
    let blob = root.join(".link-target");
    std::fs::write(&blob, target).unwrap();
    let out = paddock_dev::git_env::git()
        .args(["hash-object", "-w", ".link-target"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(out.status.success(), "git hash-object: {}", String::from_utf8_lossy(&out.stderr));
    std::fs::remove_file(&blob).unwrap();
    let sha = String::from_utf8(out.stdout).unwrap();
    git(
        root,
        &["update-index", "--add", "--cacheinfo", &format!("120000,{},{path}", sha.trim())],
    );
}

/// A repository with a tracked symlink, a plain file and untracked files.
fn with_link() -> tempfile::TempDir {
    let d = tree_of(&[("a.txt", "x\n")]);
    git(d.path(), &["init", "-q"]);
    std::fs::write(d.path().join("untracked-link"), "/elsewhere").unwrap();
    std::fs::write(d.path().join("b.txt"), "y\n").unwrap();
    git(d.path(), &["add", "a.txt"]);
    add_link(d.path(), "node_modules", "/elsewhere");
    d
}

/// A repository with links in two app folders (the run is over one of them).
fn two_apps() -> tempfile::TempDir {
    let d = tree_of(&[("apps/a/x.txt", "x\n"), ("apps/b/y.txt", "y\n")]);
    git(d.path(), &["init", "-q"]);
    git(d.path(), &["add", "."]);
    add_link(d.path(), "apps/a/app/node_modules", "/elsewhere");
    add_link(d.path(), "apps/b/link", "/elsewhere");
    d
}

#[test]
fn c57_a_committed_symlink_is_an_error_and_plain_files_and_untracked_links_are_not() {
    hold("c57-committed-link", "C57", with_link().path());
}

#[test]
fn c57_a_clean_repository_has_no_finding() {
    let clean = tree_of(&[("a.txt", "x\n")]);
    git(clean.path(), &["init", "-q"]);
    git(clean.path(), &["add", "a.txt"]);
    hold("c57-clean", "C57", clean.path());
}

/// ER-33: a folder git cannot read. The JavaScript check answered "not applicable (an export)"; the port is "not measured" with the cause.
#[test]
fn c57_a_folder_git_cannot_read_is_not_measured_where_the_javascript_said_not_applicable() {
    crate::ported::unmeasured(
        "c57-not-git",
        "C57",
        tree_of(&[("a.txt", "x\n")]).path(),
        "git rev-parse --show-toplevel",
    );
}

#[test]
fn c57_a_folder_inside_a_repository_reports_only_its_own_links() {
    let d = two_apps();
    hold("c57-app-folder", "C57", &d.path().join("apps/a"));
}

#[test]
fn live_c57_tree_run_is_sound() {
    live_tree_sound("C57");
}
