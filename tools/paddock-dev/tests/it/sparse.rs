//! A sparse checkout is named by one `::error::` line in `dev gates check` and `dev plan` (local runs), never an ENOENT or a plan
//! made from a tree with folders missing. The check itself is `conformance/src/util/full-checkout.mjs`, copied into the fixture.
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![cfg(unix)]
// windows-twin: none: owed; the test came Unix-only with the worktree gates profile (73fad2308) and has no Windows run yet
use std::path::Path;
use std::process::Command;

// Starts git by program name in a throw-away fixture, never a process by pid (C53).
#[allow(clippy::disallowed_methods)]
fn git(dir: &Path, args: &[&str]) {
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

/// A repository with the real check script, a `ui` folder and a `crates` folder; sparse on `crates` and the script's folders.
fn sparse_fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for f in ["full-checkout.mjs", "is-main.mjs"] {
        let to = root.join("conformance/src/util").join(f);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(repo.join("conformance/src/util").join(f), to).unwrap();
    }
    for d in ["crates", "ui"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
        std::fs::write(root.join(d).join("f.txt"), "x").unwrap();
    }
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "init"]);
    git(root, &["sparse-checkout", "set", "--cone", "crates", "conformance"]);
    dir
}

// Starts the tool under test by its cargo-built path (a throw-away fixture), never a process by pid (C53).
#[allow(clippy::disallowed_methods)]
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
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("::error::conformance/ is not in this checkout") && err.lines().filter(|l| !l.trim().is_empty()).count() == 1,
        "{err}"
    );
}

// ---- Ported checks in a sparse checkout (the recurring class: a check judging files the checkout profile leaves out). ----

use paddock_dev::check::{RunOptions, registry, run_checks};

fn check_options(root: &Path, only: &str) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::bare("paddock"),
        scope: None,
        only: Some(vec![only.into()]),
        files: None,
        today: "2026-12-12".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
    }
}

/// A repository whose commit has every file of `files`; with `sparse` the folders of `left_out` are then removed from the disk the way a
/// sparse checkout does (`core.sparseCheckout`), without it they are just deleted.
fn commit_then_remove(files: &[(&str, &str)], left_out: &[&str], sparse: bool) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for (rel, text) in files {
        let to = d.path().join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    git(d.path(), &["init", "-q", "-b", "main"]);
    git(d.path(), &["add", "."]);
    git(d.path(), &["commit", "-q", "-m", "all"]);
    if sparse {
        git(d.path(), &["config", "core.sparseCheckout", "true"]);
    }
    for f in left_out {
        let p = d.path().join(f);
        if p.is_dir() {
            std::fs::remove_dir_all(p).unwrap()
        } else {
            std::fs::remove_file(p).unwrap()
        }
    }
    d
}

/// The one `not measured: ... not checked out` error each check meets when a path it looks up is in the commit and not on the disk.
fn not_checked_out(check: &str, files: &[(&str, &str)], left_out: &[&str]) -> (bool, bool) {
    let measure = |sparse: bool| {
        let d = commit_then_remove(files, left_out, sparse);
        let r = run_checks(&check_options(d.path(), check), &registry()).unwrap();
        r.findings
            .iter()
            .any(|f| f.message.contains("is in this commit but not checked out here"))
    };
    (measure(true), measure(false))
}

#[test]
fn a_check_that_looks_up_a_path_a_sparse_checkout_left_out_is_not_measured_in_every_ported_check_that_does() {
    // (check, tracked files, the paths the sparse checkout leaves out)
    type Case<'a> = (&'a str, Vec<(&'a str, &'a str)>, Vec<&'a str>);
    let cases: [Case; 3] = [
        // C104 looks up a link target outside the docs.
        (
            "C104",
            vec![("docs/rules.md", "[far](../apps/a/doc.md)\n"), ("apps/a/doc.md", "x")],
            vec!["apps"],
        ),
        // C145 reads the lessons file the run's listing lacks.
        (
            "C145",
            vec![("docs/lessons.md", "# Paddock lessons\n\n## One\n- a\n"), ("README.md", "x")],
            vec!["docs"],
        ),
        // C31 looks up the rules file.
        ("C31", vec![("docs/rules.md", "1. **A.** x\n"), ("README.md", "x")], vec!["docs"]),
    ];
    for (check, files, left_out) in &cases {
        let (sparse, full) = not_checked_out(check, files, left_out);
        assert!(
            sparse,
            "{check}: a sparse checkout that leaves {left_out:?} out must make the run not measured (not checked out)"
        );
        assert!(
            !full,
            "{check}: in a full checkout a deleted path is deleted, not 'not checked out'"
        );
    }
}
