//! A sparse checkout is named by one `::error::` line in `dev gates check` and `dev plan` (local runs), never an ENOENT or a plan
//! made from a tree with folders missing.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![cfg(unix)]
// windows-twin: none: owed; the test came Unix-only with the worktree gates profile (73fad2308) and has no Windows run yet
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) {
    #[expect(clippy::disallowed_methods, reason = "git on a repository of the test; the test waits for it")]
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// A repository with the folders `conformance`, `ui` and `crates`; sparse on `crates` and `conformance`.
fn sparse_fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for d in ["conformance", "crates", "ui"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
        std::fs::write(root.join(d).join("f.txt"), "x").unwrap();
    }
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "init"]);
    git(root, &["sparse-checkout", "set", "--cone", "crates", "conformance"]);
    dir
}

fn dev(dir: &Path, args: &[&str]) -> std::process::Output {
    crate::dev_bin::command()
        .args(args)
        .current_dir(dir)
        .env_remove("GITHUB_ACTIONS")
        .env_remove("PADDOCK_ALLOW_SPARSE")
        .output()
        .unwrap()
}

fn assert_one_line(out: &std::process::Output) {
    let err = String::from_utf8_lossy(&out.stderr);
    let lines: Vec<&str> = err.lines().filter(|l| !l.trim().is_empty()).collect();
    assert!(!out.status.success(), "{err}");
    assert_eq!(lines.len(), 1, "just the ::error:: line: {err}");
    assert!(
        lines[0].contains("::error::") && lines[0].contains("ui") && lines[0].contains("git sparse-checkout disable"),
        "{err}"
    );
    assert!(!err.contains("node must be on PATH") && !err.contains("ENOENT"), "{err}");
}

#[test]
fn gates_check_in_a_sparse_checkout_prints_only_the_error_line() {
    let fx = sparse_fixture();
    assert_one_line(&dev(fx.path(), &["gates", "check"]));
}

#[test]
fn plan_in_a_sparse_checkout_prints_only_the_error_line() {
    let fx = sparse_fixture();
    assert_one_line(&dev(fx.path(), &["plan", "--all"]));
}

#[test]
fn a_sparse_checkout_without_conformance_says_so_in_one_line_too() {
    let fx = sparse_fixture();
    git(fx.path(), &["sparse-checkout", "set", "--cone", "crates"]);
    let out = dev(fx.path(), &["gates", "check"]);
    assert_one_line(&out);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("lacks conformance, ui"), "{err}");
}
