//! `dev ci build-env` against `conformance/ci/build-env.mjs`, the script it replaces (docs/plans/ci-in-rust.md, WP-3): both run on
//! the same inputs and must append the same lines to `$GITHUB_ENV` and print the same. The date is the day the test runs (both read
//! the clock), so the comparison runs twice around a midnight at worst. The probe sees a difference: the commit lower-casing and the
//! `unknown` case are compared too.
//!
//! A sha that is not a sha makes both fall back to `git rev-parse HEAD` in the folder they run in. In the checkout that read is
//! another process the test does not control: the script gives git 5 s and answers `unknown` when it runs out, the tool waits for it,
//! so on a loaded Windows runner (run 10212, the test took 9 s) the two printed different commits. Those cases therefore run in a
//! folder that is no git repository (git ceiling set), where both answer `unknown` whatever the load (ER-12, ER-28).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_testkit::TestCommand;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    paddock_env::winpath::real(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn run(program: &mut TestCommand, sha: Option<&str>, env_file: &Path, cwd: &Path) -> (i32, String, String) {
    program.env("GITHUB_ENV", env_file).current_dir(cwd);
    if let Some(parent) = cwd.parent() {
        program.env("GIT_CEILING_DIRECTORIES", parent);
    }
    // The child inherits the caller's environment (ER-47); a CI runner sets GITHUB_SHA, so "unset" is removed for this child only.
    match sha {
        Some(s) => program.env("GITHUB_SHA", s),
        None => program.env_remove("GITHUB_SHA"),
    };
    let out = program
        .output()
        .expect("node and the built tool must be runnable (ER-33: a probe that cannot run is a failure)");
    (
        out.status.code().unwrap_or(-1),
        std::fs::read_to_string(env_file).unwrap_or_default(),
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
    )
}

#[test]
fn the_rust_command_and_the_script_append_and_print_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let no_repo = dir.path().join("no-repo");
    std::fs::create_dir(&no_repo).unwrap();
    let script = repo().join("conformance/ci/build-env.mjs");
    for (n, sha) in [
        Some("ABCDEF0123456789abcdef0123456789abcdef01"),
        Some("abcdef0"),
        Some("not a sha"),
        None,
    ]
    .into_iter()
    .enumerate()
    {
        let (a, b) = (dir.path().join(format!("rust{n}")), dir.path().join(format!("node{n}")));
        std::fs::write(&a, "A=1\n").unwrap();
        std::fs::write(&b, "A=1\n").unwrap();
        // A real sha never reads git; any other input falls back to git, which must find nothing (see the module comment).
        let cwd = if sha.is_some_and(|s| s.len() >= 7 && s.chars().all(|c| c.is_ascii_hexdigit())) {
            repo()
        } else {
            no_repo.clone()
        };
        let rust = run(crate::dev_bin::command().args(["ci", "build-env"]), sha, &a, &cwd);
        let node = run(paddock_testkit::TestCommand::new("node").arg(&script), sha, &b, &cwd);
        assert_eq!(rust, node, "GITHUB_SHA={sha:?}");
        if cwd == no_repo {
            assert!(rust.1.contains("PADDOCK_BUILD_COMMIT=unknown\n"), "GITHUB_SHA={sha:?}: {}", rust.1);
        }
        assert!(rust.1.starts_with("A=1\nPADDOCK_BUILD_COMMIT="), "{}", rust.1);
    }
}

#[test]
fn without_a_github_env_file_it_only_prints() {
    let out = crate::dev_bin::command()
        .args(["ci", "build-env"])
        .env_remove("GITHUB_ENV")
        .env("GITHUB_SHA", "0123456789abcdef")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    assert!(text.starts_with("PADDOCK_BUILD_COMMIT=0123456789ab\nPADDOCK_BUILD_DATE="), "{text}");
}

/// A git that answers after 6 s: slower than the 5 s the script and the tool once allowed, far below a hang. Both must wait for it
/// and print its commit; under a loaded Windows runner (run 10212, the test took 9 s; run 10373) a limit of 5 s made one side print
/// `unknown` and a real build could stamp `unknown` as its commit (ER-12: a time limit is a hang detector, not a speed limit).
#[test]
fn a_git_slower_than_five_seconds_but_not_hung_still_gives_the_commit() {
    use paddock_testkit::{Actions, StandIn};
    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    StandIn::new(&bin, "git")
        .answers(Actions::new().sleeps(std::time::Duration::from_secs(6)).stdout(SHA).exit(0))
        .install()
        .unwrap();
    let path =
        std::env::join_paths(std::iter::once(bin.clone()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())))
            .unwrap();
    let script = repo().join("conformance/ci/build-env.mjs");
    let (a, b) = (dir.path().join("rust"), dir.path().join("node"));
    std::fs::write(&a, "").unwrap();
    std::fs::write(&b, "").unwrap();
    let rust = run(
        crate::dev_bin::command().args(["ci", "build-env"]).env("PATH", &path),
        None,
        &a,
        dir.path(),
    );
    let node = run(
        paddock_testkit::TestCommand::new("node").arg(&script).env("PATH", &path),
        None,
        &b,
        dir.path(),
    );
    for (who, out) in [("tool", rust), ("script", node)] {
        assert!(
            out.1.contains(&format!("PADDOCK_BUILD_COMMIT={}\n", &SHA[..12])),
            "{who}: {}",
            out.1
        );
    }
}

/// One declared limit, two implementations: the script's constant, read by node itself, equals the tool's (ER-42).
#[test]
fn the_script_and_the_tool_give_git_the_same_hang_limit() {
    let script = repo().join("conformance/ci/build-env.mjs");
    let url = format!("file://{}", script.display().to_string().replace('\\', "/"));
    let out = paddock_testkit::TestCommand::new("node")
        .args([
            "--input-type=module",
            "-e",
            &format!("import('{url}').then((m) => console.log(m.GIT_HANG_LIMIT_MS))"),
        ])
        .output()
        .expect("node must run");
    let ms: u128 = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .expect("the script exports GIT_HANG_LIMIT_MS");
    assert_eq!(ms, paddock_dev::ci_build_env::GIT_HANG_LIMIT.as_millis());
}
