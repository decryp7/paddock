//! `dev ci build-env` as a real process: what it appends to `$GITHUB_ENV` and prints for a real SHA, a short one, a SHA that is none and no
//! SHA at all, as the literals below. The date is the day the test runs (the tool reads the clock), so it is matched by shape.
//!
//! A sha that is not a sha makes the tool fall back to `git rev-parse HEAD` in the folder it runs in. In the checkout that read is
//! another process the test does not control, so those cases run in a folder that is no git repository (git ceiling set), where it
//! answers `unknown` whatever the load (ER-12, ER-28).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_testkit::TestCommand;
use std::path::Path;

fn run(program: &mut TestCommand, sha: Option<&str>, env_file: &Path, cwd: &Path) -> (i32, String, String, String) {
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
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_sha_is_cut_to_twelve_lower_case_digits_and_anything_else_is_unknown_outside_a_repository() {
    let dir = tempfile::tempdir().unwrap();
    let no_repo = dir.path().join("no-repo");
    std::fs::create_dir(&no_repo).unwrap();
    // The commit the line must hold, by the GITHUB_SHA the job has.
    for (n, (sha, commit)) in [
        (Some("ABCDEF0123456789abcdef0123456789abcdef01"), "abcdef012345"),
        (Some("abcdef0"), "abcdef0"),
        (Some("not a sha"), "unknown"),
        (None, "unknown"),
    ]
    .into_iter()
    .enumerate()
    {
        let env_file = dir.path().join(format!("rust{n}"));
        std::fs::write(&env_file, "A=1\n").unwrap();
        let (code, written, printed, said) = run(crate::dev_bin::command().args(["ci", "build-env"]), sha, &env_file, &no_repo);
        assert_eq!(code, 0, "GITHUB_SHA={sha:?}");
        let line = |text: &str| {
            let date = regex::Regex::new(r"PADDOCK_BUILD_DATE=\d{4}-\d\d-\d\d").unwrap();
            date.replace(text, "PADDOCK_BUILD_DATE=DATE").into_owned()
        };
        let want = format!("PADDOCK_BUILD_COMMIT={commit}\nPADDOCK_BUILD_DATE=DATE\n");
        assert_eq!(
            line(&written),
            format!("A=1\n{want}"),
            "GITHUB_SHA={sha:?}: the file is appended to, never rewritten"
        );
        assert_eq!(line(&printed), want, "GITHUB_SHA={sha:?}: the same two lines on standard output");
        // The page shows "unknown"; why it does stands in the log.
        let why = said.contains("the commit is not known") && said.contains("not a git repository");
        assert_eq!(why, commit == "unknown", "GITHUB_SHA={sha:?}: {said}");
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

/// A git that answers after 6 s: slower than the 5 s the script and the tool once allowed, far below a hang. The tool must wait for it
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
    let a = dir.path().join("rust");
    std::fs::write(&a, "").unwrap();
    let rust = run(
        crate::dev_bin::command().args(["ci", "build-env"]).path_first(&bin),
        None,
        &a,
        dir.path(),
    );
    assert!(rust.1.contains(&format!("PADDOCK_BUILD_COMMIT={}\n", &SHA[..12])), "{}", rust.1);
}
