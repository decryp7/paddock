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
fn c57_a_clean_repository_and_a_folder_outside_git_have_no_finding() {
    let clean = tree_of(&[("a.txt", "x\n")]);
    git(clean.path(), &["init", "-q"]);
    git(clean.path(), &["add", "a.txt"]);
    hold("c57-clean", "C57", clean.path());
    hold("c57-not-git", "C57", tree_of(&[("a.txt", "x\n")]).path());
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

/// The run record's status of `id` on `root` (`clean`, `findings`, `not measured`, ...).
pub(crate) fn status_of(id: &str, root: &Path) -> String {
    let v = paddock_dev::check::run_checks(&crate::ported::options(id, root, "paddock"), &paddock_dev::check::registry())
        .unwrap()
        .json();
    let runs = v["runs"].as_array().cloned().unwrap_or_default();
    let run = runs.iter().find(|r| r["check"] == id).expect("a run record for the check");
    run["status"].as_str().unwrap_or_default().to_string()
}

/// ER-33 (coordinator, after batch 1): a git that fails inside a checkout is a check that could not look, never "nothing to check".
/// Before this, any git failure answered `not applicable` and the run read as clean.
#[test]
fn c57_a_git_failure_inside_a_checkout_is_not_measured_and_a_folder_outside_git_is_not_applicable() {
    // A repository whose index is unreadable: `rev-parse` works, `ls-files` fails.
    let broken_index = tree_of(&[("a.txt", "x\n")]);
    git(broken_index.path(), &["init", "-q"]);
    git(broken_index.path(), &["add", "a.txt"]);
    std::fs::write(broken_index.path().join(".git/index"), b"not an index").unwrap();
    assert_eq!(status_of("C57", broken_index.path()), "not measured", "an unreadable index");
    // A `.git` that git cannot use: the checkout is there, git cannot read it.
    let broken_repo = tree_of(&[("a.txt", "x\n"), (".git/HEAD", "garbage\n")]);
    assert_eq!(status_of("C57", broken_repo.path()), "not measured", "a .git git refuses");
    // Positive controls: a clean repository is measured clean, and a folder with no `.git` above it (an export) has nothing to check.
    let clean = tree_of(&[("a.txt", "x\n")]);
    git(clean.path(), &["init", "-q"]);
    git(clean.path(), &["add", "a.txt"]);
    assert_eq!(status_of("C57", clean.path()), "clean");
    assert_ne!(
        status_of("C57", tree_of(&[("a.txt", "x\n")]).path()),
        "not measured",
        "an export is not a failure"
    );
}
