//! `dev ci build-jobs` and its shell twin `conformance/ci/build-jobs.sh` set no job, thread or worker number (user decisions 605 to 607,
//! 612, 613, 652): whatever the environment says (a runner class, a split, the caller's own `CARGO_BUILD_JOBS`), nothing is appended
//! to `$GITHUB_ENV`, nothing goes to standard output, and one line on standard error says what the host looked like. Both run on the
//! same inputs, as the runner runs the script (`bash -e -o pipefail`; the shell side is Unix only, the Rust command runs everywhere).
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(unix)]
use paddock_testkit::TestCommand;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    paddock_env::winpath::real(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

#[derive(Debug)]
struct Seen {
    code: i32,
    env_file: String,
    stdout: String,
    stderr: String,
}

/// What breaks the rule: anything written for a later step, or no line saying why.
fn broken(r: &Seen) -> Option<String> {
    if r.code != 0 {
        return Some(format!("exit {}", r.code));
    }
    if !r.env_file.is_empty() {
        return Some(format!("wrote to GITHUB_ENV: {}", r.env_file));
    }
    if !r.stdout.is_empty() {
        return Some(format!("printed assignments: {}", r.stdout));
    }
    if r.stderr.lines().count() != 1 || !r.stderr.contains("No job, thread or worker number is set") {
        return Some(format!("not one explaining line: {}", r.stderr));
    }
    None
}

fn base_env(dir: &Path, vars: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = vec![
        ("PATH".into(), std::env::var("PATH").unwrap_or_default()),
        ("HOME".into(), dir.display().to_string()),
        ("GITHUB_ENV".into(), dir.join("github-env").display().to_string()),
    ];
    env.extend(vars.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    env
}

fn seen(dir: &Path, out: std::process::Output) -> Seen {
    Seen {
        code: out.status.code().unwrap_or(-1),
        env_file: std::fs::read_to_string(dir.join("github-env")).unwrap_or_default(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

#[cfg(unix)]
#[allow(clippy::disallowed_methods)]
fn shell(dir: &Path, split: Option<&str>, vars: &[(&str, &str)]) -> Seen {
    let mut cmd = TestCommand::new("bash");
    cmd.args(["-e", "-o", "pipefail"])
        .arg(repo().join("conformance/ci/build-jobs.sh"))
        .args(split);
    seen(dir, cmd.envs(base_env(dir, vars)).output().unwrap())
}

#[allow(clippy::disallowed_methods)]
fn rust(dir: &Path, split: Option<&str>, vars: &[(&str, &str)]) -> Seen {
    let mut cmd = crate::dev_bin::command();
    cmd.args(["ci", "build-jobs"]).args(split).current_dir(repo());
    seen(dir, cmd.envs(base_env(dir, vars)).output().unwrap())
}

/// The inputs the old arithmetic read: every class, a split, the runner's numbers and the caller's own variable.
const CASES: &[(&str, &[(&str, &str)])] = &[
    ("1", &[("RUNNER_OS", "Linux")]),
    ("1", &[("RUNNER_OS", "macOS")]),
    ("1", &[("RUNNER_OS", "Windows")]),
    ("2", &[("RUNNER_OS", "Linux"), ("CARGO_BUILD_JOBS", "3")]),
    (
        "1",
        &[
            ("PADDOCK_CI_BUILD_JOBS", "9"),
            ("PADDOCK_CI_TEST_THREADS", "9"),
            ("PADDOCK_CI_TEST_WORKERS", "9"),
        ],
    ),
];

#[test]
fn no_job_thread_or_worker_number_is_set_in_any_environment() {
    for (split, vars) in CASES {
        #[cfg(unix)]
        let runs = [("shell", shell as fn(&Path, Option<&str>, &[(&str, &str)]) -> Seen), ("rust", rust)];
        #[cfg(not(unix))]
        let runs = [("rust", rust as fn(&Path, Option<&str>, &[(&str, &str)]) -> Seen)];
        for (name, run) in runs {
            let dir = tempfile::tempdir().unwrap();
            let r = run(dir.path(), Some(split), vars);
            assert_eq!(broken(&r), None, "{name}, split {split}, vars {vars:?}: {r:?}");
        }
    }
}

/// Control: the rule's check sees each way of breaking it, so a green run above means something.
#[test]
fn the_check_sees_a_variable_written_for_a_later_step() {
    let ok = Seen {
        code: 0,
        env_file: String::new(),
        stdout: String::new(),
        stderr: "build-jobs: host at the start of the job: x. No job, thread or worker number is set: y\n".into(),
    };
    assert_eq!(broken(&ok), None);
    for (what, r) in [
        (
            "env file",
            Seen {
                env_file: "CARGO_BUILD_JOBS=4\n".into(),
                ..ok_copy(&ok)
            },
        ),
        (
            "stdout",
            Seen {
                stdout: "NEXTEST_TEST_THREADS=4\n".into(),
                ..ok_copy(&ok)
            },
        ),
        (
            "no line",
            Seen {
                stderr: String::new(),
                ..ok_copy(&ok)
            },
        ),
        ("exit", Seen { code: 1, ..ok_copy(&ok) }),
    ] {
        assert!(broken(&r).is_some(), "{what}");
    }
}

fn ok_copy(r: &Seen) -> Seen {
    Seen {
        code: r.code,
        env_file: r.env_file.clone(),
        stdout: r.stdout.clone(),
        stderr: r.stderr.clone(),
    }
}
