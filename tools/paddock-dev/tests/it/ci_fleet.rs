//! `dev ci fleet` and `dev ci build-jobs` in a checkout that holds no `docs/` (the host runners' bootstrap checkout, where the
//! build-jobs step runs before the kept clone exists: CI runs 9530 to 9533, the layout "not held", every core used).
//! A folder with `.git` and the file reads; without the file the command says which folder and path it tried, and on a CI runner
//! (`GITHUB_ACTIONS=true`) `build-jobs` fails instead of leaving the job on every core (ER-33, ER-48).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::dev_bin::command;
use std::path::Path;

fn checkout(with_fleet: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".git")).unwrap();
    if with_fleet {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/ci-fleet.toml");
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::copy(src, dir.path().join("docs/ci-fleet.toml")).unwrap();
    }
    dir
}

fn run(dir: &Path, args: &[&str], ci: bool) -> (i32, String) {
    let mut cmd = command();
    cmd.current_dir(dir).args(args).env("RUNNER_OS", "Windows").env_remove("GITHUB_ENV");
    for k in ["PADDOCK_CI_JOBS_PER_HOST", "PADDOCK_CI_BUILD_JOBS", "PADDOCK_CI_TEST_THREADS"] {
        cmd.env_remove(k);
    }
    if ci {
        cmd.env("GITHUB_ACTIONS", "true");
    } else {
        cmd.env_remove("GITHUB_ACTIONS");
    }
    let out = cmd.output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap(), text)
}

#[test]
fn a_checkout_with_the_file_gives_the_windows_layout() {
    let dir = checkout(true);
    let (code, out) = run(dir.path(), &["ci", "fleet", "Windows"], true);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("jobs_per_host=3"), "{out}");
}

#[test]
fn a_checkout_without_the_file_names_the_folder_and_path_it_tried() {
    let dir = checkout(false);
    let (code, out) = run(dir.path(), &["ci", "fleet", "Windows"], true);
    assert_eq!(code, 1, "{out}");
    assert!(out.starts_with("::error::"), "{out}");
    let tried = dir.path().join("docs").join("ci-fleet.toml");
    let name = tried.file_name().unwrap().to_string_lossy().to_string();
    assert!(
        out.contains(&name) && out.contains(&*dir.path().file_name().unwrap().to_string_lossy()),
        "{out}"
    );
}

#[test]
fn build_jobs_on_a_ci_runner_fails_when_the_layout_cannot_be_read() {
    let dir = checkout(false);
    let (code, out) = run(dir.path(), &["ci", "build-jobs"], true);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("::error::build-jobs: the fleet layout is not held"), "{out}");
    assert!(!out.contains("CARGO_BUILD_JOBS="), "{out}");
}

#[test]
fn build_jobs_off_ci_only_warns_when_the_layout_cannot_be_read() {
    let dir = checkout(false);
    let (code, out) = run(dir.path(), &["ci", "build-jobs"], false);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("::warning::build-jobs: the fleet layout is not held"), "{out}");
}

#[test]
fn build_jobs_with_the_file_sets_the_jobs_and_test_threads() {
    let dir = checkout(true);
    let (code, out) = run(dir.path(), &["ci", "build-jobs"], true);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("CARGO_BUILD_JOBS=") && out.contains("NEXTEST_TEST_THREADS="), "{out}");
    assert!(!out.contains("::warning::build-jobs: the fleet layout"), "{out}");
}

/// `conformance/ci/build-jobs.sh` is the shell's reader of the same file (build-jobs.sh runs it where the tool is not built, and asking
/// `./dev ci fleet` there built the tool in the step: run 10233, +60 s Mac, +160 s Windows). It prints the very lines `dev ci fleet`
/// prints, for every class the real file declares, an undeclared one and the empty one, so the two readers cannot drift (ER-22, ER-42).
#[test]
fn the_shell_reader_gives_the_lines_dev_ci_fleet_gives_for_every_class() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let script = repo.join("conformance/ci/build-jobs.sh");
    let file = repo.join("docs/ci-fleet.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let fleet = paddock_dev::ci_fleet::Fleet::parse(&text).unwrap();
    let mut classes: Vec<String> = fleet.classes().map(|(name, _)| name.to_string()).collect();
    assert!(classes.len() >= 3, "the real file declares its classes: {classes:?}");
    classes.push("NoSuchClass".to_string());
    classes.push(String::new());
    for class in classes {
        let mut sh = paddock_testkit::TestCommand::new("bash");
        let shell = sh.arg(&script).arg("--fleet").arg(&class).arg(&file).output().unwrap();
        assert!(shell.status.success(), "{class:?}: {}", String::from_utf8_lossy(&shell.stderr));
        let dir = checkout(true);
        let (code, tool) = run(dir.path(), &["ci", "fleet", &class], true);
        assert_eq!(code, 0, "{tool}");
        assert_eq!(
            String::from_utf8_lossy(&shell.stdout).trim_end(),
            tool.trim_end(),
            "class {class:?}: the shell reader and `dev ci fleet` differ"
        );
    }
}

/// What the Rust reader refuses, the shell reader refuses too, with the line and a next step on stderr (never a guessed number, ER-33).
#[test]
fn the_shell_reader_refuses_what_the_rust_reader_refuses() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let script = repo.join("conformance/ci/build-jobs.sh");
    let dir = tempfile::tempdir().unwrap();
    for (what, text) in [
        (
            "an unknown key",
            "[default]\njobs_per_host = 1\nreserved_cores = 0\nreserved_ram_mb = 1\nrustc_mb = 1\nbogus = 3\n",
        ),
        ("a missing default key", "[default]\njobs_per_host = 1\n"),
        (
            "a value below its minimum",
            "[default]\njobs_per_host = 0\nreserved_cores = 0\nreserved_ram_mb = 1\nrustc_mb = 1\n",
        ),
        (
            "a key twice",
            "[default]\njobs_per_host = 1\njobs_per_host = 2\nreserved_cores = 0\nreserved_ram_mb = 1\nrustc_mb = 1\n",
        ),
        (
            "cores in [default]",
            "[default]\njobs_per_host = 1\nreserved_cores = 0\nreserved_ram_mb = 1\nrustc_mb = 1\ncores = 4\n",
        ),
        ("not a number", "[default]\njobs_per_host = many\n"),
    ] {
        assert!(
            paddock_dev::ci_fleet::Fleet::parse(text).is_err(),
            "{what}: the Rust reader accepts it"
        );
        let f = dir.path().join("f.toml");
        std::fs::write(&f, text).unwrap();
        let mut sh = paddock_testkit::TestCommand::new("bash");
        let out = sh.arg(&script).arg("--fleet").arg("Linux").arg(&f).output().unwrap();
        assert!(!out.status.success(), "{what}: the shell reader accepts it");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("fleet-read:") && err.contains("Next step"), "{what}: {err}");
    }
}
