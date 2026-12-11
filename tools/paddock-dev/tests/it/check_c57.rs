//! C57 (no tracked file is a symlink), ported from the JavaScript host (decision 371): the Rust check against the JavaScript check's
//! answers, on fixture repositories and on this working tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{git, hold, live_tree_sound, tree_of};

/// A repository with a committed symlink, a plain file and an untracked link.
fn with_link() -> tempfile::TempDir {
    let d = tree_of(&[("a.txt", "x\n")]);
    git(d.path(), &["init", "-q"]);
    std::os::unix::fs::symlink("/elsewhere", d.path().join("node_modules")).unwrap();
    std::os::unix::fs::symlink("/elsewhere", d.path().join("untracked-link")).unwrap();
    std::fs::write(d.path().join("b.txt"), "y\n").unwrap();
    git(d.path(), &["add", "a.txt", "node_modules"]);
    d
}

/// A repository with links in two app folders (the run is over one of them).
fn two_apps() -> tempfile::TempDir {
    let d = tree_of(&[("apps/a/x.txt", "x\n"), ("apps/b/y.txt", "y\n")]);
    git(d.path(), &["init", "-q"]);
    std::fs::create_dir_all(d.path().join("apps/a/app")).unwrap();
    std::os::unix::fs::symlink("/elsewhere", d.path().join("apps/a/app/node_modules")).unwrap();
    std::os::unix::fs::symlink("/elsewhere", d.path().join("apps/b/link")).unwrap();
    git(d.path(), &["add", "."]);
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
