//! One `./dev wait` at a time per worktree (build decision 260, ER-32), with the real binary: a second wait never ends the running one
//! and is never refused (user decision 738); for another target it waits for the lock within its own --max, for the same target it joins
//! and shares the result. A wait of another worktree joins only when it waits for the same event. A signal frees the lock.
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
    wait_as(repo, file, max, "")
}

/// The wait of the owner `owner` (what `PADDOCK_AGENT_ID` says; empty: the coordinator).
fn wait_as(repo: &Path, file: &Path, max: &str, owner: &str) -> TestCommand {
    let mut c = TestCommand::new(crate::dev_bin::PATH);
    c.args(["wait", "--file"])
        .arg(file)
        .args(["--line", "^go$", "--include-past", "--max", max, "--interval", "100ms"])
        .current_dir(repo)
        // The lock lives in the test's own repository, never the checkout's (ER-45).
        .env_remove("PADDOCK_WAIT_STATE")
        .env("PADDOCK_AGENT_ID", owner);
    c
}

/// Spawns `wait` and reads its first line (it has taken the lock and begun).
fn started(mut wait: TestCommand) -> (paddock_testkit::TestChild, std::io::BufReader<std::process::ChildStderr>) {
    let mut child = wait.stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
    let mut err = std::io::BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    err.read_line(&mut line).unwrap();
    assert!(line.contains("waiting for a line"), "the first one runs: {line}");
    (child, err)
}

#[test]
fn a_second_wait_for_another_target_waits_within_its_max_another_worktree_runs_and_a_signal_frees_the_lock() {
    let scratch = tempfile::tempdir().unwrap();
    let one = repo(scratch.path(), "one");
    let two = repo(scratch.path(), "two");
    let never = scratch.path().join("never.log");
    std::fs::write(&never, "").unwrap();
    // Another file that never gets the line: the second wait cannot end on it, so it can only give up at its own --max.
    let also_never = scratch.path().join("also-never.log");
    std::fs::write(&also_never, "").unwrap();
    let go = scratch.path().join("go.log");
    std::fs::write(&go, "go\n").unwrap();

    let (mut first, _err) = started(wait_as(&one, &never, "60s", "agent-a"));

    // Same worktree, another target, the same owner: it waits for the first one, naming it once, and gives up at its own --max.
    let waited = wait_as(&one, &also_never, "2s", "agent-a").output().unwrap();
    let text = String::from_utf8_lossy(&waited.stderr).to_string();
    assert!(!waited.status.success(), "{text}");
    assert_eq!(text.matches("::error::").count(), 1, "{text}");
    assert_eq!(text.matches("running wait to end first").count(), 1, "{text}");
    assert!(
        text.contains(&format!("pid {}", first.id())) && text.contains("gave up after 2s"),
        "{text}"
    );
    assert!(
        first.try_wait().unwrap().is_none(),
        "the running wait is never ended by another: {text}"
    );

    // The line is already there (go.log): a queued wait looks while it waits and ends with success at once, naming that it saw it
    // while queued; the running wait is not ended by it and keeps running (no sleep: the second wait's own exit is the signal).
    let seen = wait_as(&one, &go, "60s", "agent-a").output().unwrap();
    let seen_text = String::from_utf8_lossy(&seen.stderr).to_string();
    assert!(seen.status.success(), "{seen_text}");
    assert!(seen_text.contains("seen while queued"), "{seen_text}");
    assert!(first.try_wait().unwrap().is_none(), "the running wait goes on: {seen_text}");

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

/// User decision 738, with the real binary: a second wait for the same target, of any owner, joins the running one and ends with its
/// result; neither is ended by the other.
#[test]
fn a_second_wait_for_the_same_target_joins_the_running_one_and_both_end_with_its_result() {
    let scratch = tempfile::tempdir().unwrap();
    let one = repo(scratch.path(), "one");
    let late = scratch.path().join("late.log");
    std::fs::write(&late, "").unwrap();

    let (mut first, mut err) = started(wait_as(&one, &late, "60s", "agent-a"));
    let mut second = wait_as(&one, &late, "60s", "agent-b")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut second_err = std::io::BufReader::new(second.stderr.take().unwrap());
    let mut line = String::new();
    second_err.read_line(&mut line).unwrap();
    assert!(
        line.contains("joining this worktree's running wait") && line.contains(&format!("pid {}", first.id())),
        "{line}"
    );

    std::fs::write(&late, "go\n").unwrap();
    let status = first.wait().unwrap();
    let mut rest = String::new();
    std::io::Read::read_to_string(&mut err, &mut rest).unwrap();
    assert!(status.success(), "the running wait ends on its own event: {rest}");
    let joined = second.wait().unwrap();
    let mut text = String::new();
    std::io::Read::read_to_string(&mut second_err, &mut text).unwrap();
    assert!(joined.success(), "{text}");
    // The joined wait also reads the line itself while it queues (fix/wait-reads-from-start), so which of two correct endings it has
    // depends on who sees the line first (run 11339): the result of the running wait, or the line seen while queued. Both end done
    // on the line and say how; the unit tests in wait.rs pin each order without a race.
    let shared = format!("shared by the joined wait, pid {}", first.id());
    assert!(
        text.contains("line matched: go") && (text.contains(&shared) || text.contains("seen while queued")),
        "{text}"
    );
    assert!(!rest.contains("superseded") && !text.contains("superseded"), "{rest}{text}");
}

/// Roadmap 1877, with the real binary: two worktrees of one repository wait for the same event. The second one joins the first, and both end with
/// it. Before, the second was refused: a landing stopped because somebody watched its CI run.
#[test]
fn waits_of_two_worktrees_for_one_event_both_end_with_it() {
    let scratch = tempfile::tempdir().unwrap();
    let one = repo(scratch.path(), "one");
    let two = scratch.path().join("two");
    for args in [
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ][..],
        &["worktree", "add", "-q", "--detach", two.to_str().unwrap()],
    ] {
        let done = TestCommand::new("git").args(args).current_dir(&one).output().unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    }
    let late = scratch.path().join("late.log");
    std::fs::write(&late, "").unwrap();
    let (mut first, _err) = started(wait_for_line(&one, &late, "60s"));
    let mut second = wait_for_line(&two, &late, "60s")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut second_err = std::io::BufReader::new(second.stderr.take().unwrap());
    let mut line = String::new();
    second_err.read_line(&mut line).unwrap();
    assert!(
        line.contains(&format!("pid {} already waits for", first.id())) && line.contains("this wait joins it"),
        "{line}"
    );
    std::fs::write(&late, "go\n").unwrap();
    let mut rest = String::new();
    std::io::Read::read_to_string(&mut second_err, &mut rest).unwrap();
    assert!(second.wait().unwrap().success() && rest.contains("line matched: go"), "{rest}");
    assert!(first.wait().unwrap().success());
}
