//! `./dev wait` refuses a second concurrent wait from one worktree (build decision 260, ER-32), with the real binary: the refusal,
//! another worktree unaffected, and the lock freed by a signal.
// windows-twin: none: the lock and the refusal are unit-tested on every OS in src/wait_lock.rs and src/wait.rs; only the kill -TERM of a real process is Unix-only
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_testkit::TestCommand;
use std::io::BufRead;
use std::path::Path;
use std::process::Stdio;

fn repo(parent: &Path, name: &str) -> std::path::PathBuf {
    let r = parent.join(name);
    std::fs::create_dir_all(&r).unwrap();
    let init = TestCommand::new("git").args(["init", "-q"]).current_dir(&r).output().unwrap();
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    r
}

fn wait_for_line(repo: &Path, file: &Path, max: &str) -> TestCommand {
    let mut c = TestCommand::new(crate::dev_bin::PATH);
    c.args(["wait", "--file"])
        .arg(file)
        .args(["--line", "^go$", "--include-past", "--max", max, "--interval", "100ms"])
        .current_dir(repo)
        // The lock lives in the test's own repository, never the checkout's (ER-45).
        .env_remove("PADDOCK_WAIT_STATE");
    c
}

#[test]
fn a_second_wait_in_one_worktree_is_refused_another_worktree_runs_and_a_signal_frees_the_lock() {
    let scratch = tempfile::tempdir().unwrap();
    let one = repo(scratch.path(), "one");
    let two = repo(scratch.path(), "two");
    let never = scratch.path().join("never.log");
    std::fs::write(&never, "").unwrap();
    let go = scratch.path().join("go.log");
    std::fs::write(&go, "go\n").unwrap();

    let mut first = wait_for_line(&one, &never, "60s")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut err = std::io::BufReader::new(first.stderr.take().unwrap());
    let mut line = String::new();
    err.read_line(&mut line).unwrap();
    assert!(line.contains("waiting for a line"), "the first one runs: {line}");

    // Same worktree, even for another target: refused at once, one error line naming the first.
    let refused = wait_for_line(&one, &go, "60s").output().unwrap();
    let text = String::from_utf8_lossy(&refused.stderr).to_string();
    assert!(!refused.status.success(), "{text}");
    assert_eq!(text.matches("::error::").count(), 1, "{text}");
    assert!(text.contains(&format!("pid {}", first.id())) && text.contains("--max 1m"), "{text}");

    // Another worktree is unaffected.
    let other = wait_for_line(&two, &go, "60s").output().unwrap();
    assert!(other.status.success(), "{}", String::from_utf8_lossy(&other.stderr));

    // A signal ends the first one; the kernel frees the lock, so the next wait in the worktree runs.
    let sent = TestCommand::new("kill").args(["-TERM", &first.id().to_string()]).output().unwrap();
    assert!(sent.status.success());
    first.wait().unwrap();
    let after = wait_for_line(&one, &go, "60s").output().unwrap();
    assert!(after.status.success(), "{}", String::from_utf8_lossy(&after.stderr));
}
