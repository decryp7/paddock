//! `dev ci slot` end to end with the real binary: acquire, status, release, a race of many processes, a killed holder and an
//! owner folder that disappears.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_slots::{FsLocks, SlotId, SlotLocks};
use paddock_testkit::TestCommand;
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

const POLL: &str = "20";

fn dev(args: &[&str]) -> (i32, Value, String) {
    dev_with(args, &[])
}

fn dev_with(args: &[&str], env: &[(&str, &str)]) -> (i32, Value, String) {
    let out = crate::dev_bin::command()
        .args(["--json"])
        .args(args)
        .envs(env.iter().copied())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    (
        out.status.code().unwrap(),
        serde_json::from_str(text.trim()).unwrap_or(Value::Null),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn acquire(root: &Path, owner: &Path, max: &str) -> (i32, Value, String) {
    // A full house is refused after 50 ms, not the production 5 s.
    acquire_waiting(root, owner, max, "50")
}

/// [`acquire`] that keeps trying while every slot looks busy for `grace_ms` milliseconds.
fn acquire_waiting(root: &Path, owner: &Path, max: &str, grace_ms: &str) -> (i32, Value, String) {
    dev(&[
        "ci",
        "slot",
        "acquire",
        "--max",
        max,
        "--owner",
        owner.to_str().unwrap(),
        "--root",
        root.to_str().unwrap(),
        "--poll-ms",
        POLL,
        // Whatever a failing test leaves behind ends by itself (tests leave no process on the machine).
        "--max-hold-secs",
        "120",
        "--acquire-grace-ms",
        grace_ms,
    ])
}

fn status(root: &Path) -> Value {
    dev(&["ci", "slot", "status", "--max", "1", "--root", root.to_str().unwrap()]).1
}

/// `acquire` for a kind of job (`--key`): the kind's last slot is tried first.
fn acquire_key(root: &Path, owner: &Path, max: &str, key: &str) -> (i32, Value, String) {
    dev(&[
        "ci",
        "slot",
        "acquire",
        "--max",
        max,
        "--owner",
        owner.to_str().unwrap(),
        "--root",
        root.to_str().unwrap(),
        "--poll-ms",
        POLL,
        "--max-hold-secs",
        "120",
        "--acquire-grace-ms",
        "50",
        "--key",
        key,
    ])
}

/// Takes a slot with the real binary and returns (slot, token).
fn take(root: &Path, owner: &Path, max: &str) -> (String, String) {
    let (code, v, err) = acquire(root, owner, max);
    assert_eq!(code, 0, "{v} {err}");
    (v["slot"].as_str().unwrap().to_string(), v["token"].as_str().unwrap().to_string())
}

fn release(root: &Path, slot: &str, token: &str) -> (i32, Value, String) {
    dev(&[
        "ci",
        "slot",
        "release",
        "--slot",
        slot,
        "--token",
        token,
        "--root",
        root.to_str().unwrap(),
    ])
}

fn is_free(root: &Path, n: u32) -> bool {
    FsLocks::new(root).try_lock(SlotId::new(n).unwrap()).unwrap().is_some()
}

fn wait_until_free(root: &Path, n: u32) {
    let locks = FsLocks::new(root);
    let id = SlotId::new(n).unwrap();
    assert!(
        paddock_slots::wait_free(&locks, id, paddock_testkit::HANG_GUARD, Duration::from_millis(20)).unwrap(),
        "slot s{n} never became free"
    );
}

#[test]
fn acquire_status_and_release() {
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    let (code, v, _) = acquire(&root, &job, "2");
    assert_eq!((code, v["slot"].as_str()), (0, Some("s1")), "{v}");
    assert!(v["holder_pid"].as_u64().is_some());
    let token = v["token"].as_str().unwrap().to_string();
    assert!(!token.is_empty());
    let (_, v, _) = dev(&["ci", "slot", "status", "--max", "2", "--root", root.to_str().unwrap()]);
    assert_eq!(v["slots"][0]["busy"], true);
    assert_eq!(v["slots"][1]["busy"], false);
    assert_eq!(v["slots"][0]["owner"].as_str().map(|o| o.ends_with("job")), Some(true));
    let (code, v, _) = release(&root, "s1", &token);
    assert_eq!((code, v["released"].clone()), (0, true.into()));
    paddock_testkit::lock::await_free("the slot is free", || !is_free(&root, 1));
    assert!(job.try_exists().unwrap(), "release does not touch the job folder");
    let (code, v, _) = release(&root, "bogus", "t");
    assert_eq!((code, v["kind"].clone()), (2, "usage".into()));
}

#[test]
fn a_full_house_is_refused_and_bad_arguments_are_usage() {
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    let (_, token) = take(&root, &job, "1");
    let (code, v, err) = acquire(&root, &job, "1");
    assert_eq!((code, v["kind"].clone()), (4, "refused".into()));
    assert!(err.contains("busy"));
    assert_eq!(acquire(&root, &job, "0").0, 2);
    assert_eq!(acquire(&root, &d.path().join("missing"), "1").0, 2);
    assert_eq!(dev(&["ci", "slot", "status", "--max", "0", "--root", root.to_str().unwrap()]).0, 2);
    release(&root, "s1", &token);
}

#[test]
fn the_slot_frees_when_the_job_folder_is_removed() {
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    assert_eq!(acquire(&root, &job, "1").0, 0);
    paddock_testkit::lock::await_held("the slot is held", || !is_free(&root, 1));
    std::fs::remove_dir(&job).unwrap();
    wait_until_free(&root, 1);
}

#[test]
fn a_killed_holder_frees_its_slot_at_once() {
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    let spawned = paddock_testkit_start::Stamp::now();
    let (_, v, _) = acquire(&root, &job, "1");
    let pid = u32::try_from(v["holder_pid"].as_u64().unwrap()).unwrap();
    // The holder's identity, taken from the printed pid: started after the stamp, so a pid handed on is never killed (rule 53).
    let holder = paddock_testkit_start::recorded::printed(pid, spawned).expect_running("the slot holder");
    paddock_testkit::lock::await_held("the slot is held", || !is_free(&root, 1));
    assert_eq!(paddock_proc::end(holder), paddock_proc::Ending::Ended);
    wait_until_free(&root, 1);
    assert!(job.try_exists().unwrap());
}

/// ER-51: a holder started under a test (`PADDOCK_LIFELINE_PID`, which every TestCommand sets to the test process) lets go when that
/// process ends, so a test that nextest ended before its `release` (its job folder, a temporary folder, is then never removed) leaves no
/// holder behind. Before this the holder lived on for its whole `--max-hold-secs` (3.5 h by default): orphaned `ci slot hold --max 3`
/// processes (ppid 1) were found four times after timed-out runs (rule 89). The lifeline here is a stand-in process the test ends.
#[test]
fn a_holder_lets_go_when_its_lifeline_process_ends() {
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    let mut life = TestCommand::new("sleep").arg("60").spawn().unwrap();
    let pid = life.id().to_string();
    let out = crate::dev_bin::command()
        .args([
            "--json",
            "ci",
            "slot",
            "acquire",
            "--max",
            "1",
            "--owner",
            job.to_str().unwrap(),
            "--root",
            root.to_str().unwrap(),
        ])
        .args(["--poll-ms", POLL, "--max-hold-secs", "120", "--acquire-grace-ms", "50"])
        .env(paddock_env::lifeline::VAR, &pid)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    paddock_testkit::lock::await_held("the holder holds the slot while its lifeline runs", || !is_free(&root, 1));
    life.kill().unwrap();
    let _ = life.wait();
    wait_until_free(&root, 1);
    assert!(
        job.try_exists().unwrap(),
        "the job folder is still there: only the lifeline ended the hold"
    );
}

/// The names in the environment of `pid`, as the operating system shows them to any process of the same user. macOS shows them too, but not
/// for a program Apple ships (docs/lessons.md, ADR 0112); paddock-dev is none.
#[cfg(unix)]
fn shown_names(pid: u64) -> Vec<String> {
    let words: Vec<String> = if cfg!(target_os = "linux") {
        let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap();
        environ
            .split(|b| *b == 0)
            .map(|v| String::from_utf8_lossy(v).into_owned())
            .collect()
    } else {
        let out = TestCommand::new("/bin/ps")
            .args(["eww", "-o", "command=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).split_whitespace().map(String::from).collect()
    };
    words.iter().filter_map(|w| w.split_once('=').map(|(k, _)| k.to_string())).collect()
}

/// The real holder, as the operating system shows it to any process of the same user: no credential of the step that started it, and the
/// runner's mark, by which the runner ends what a job left. On Windows the unit test of `acquire_with` covers it with a stand-in.
#[cfg(unix)]
#[test]
fn the_running_holder_shows_no_credential_in_its_environment() {
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    let out = crate::dev_bin::command()
        .args(["--json", "ci", "slot", "acquire", "--max", "1"])
        .args(["--owner", job.to_str().unwrap(), "--root", root.to_str().unwrap()])
        .args(["--poll-ms", POLL, "--max-hold-secs", "120", "--acquire-grace-ms", "50"])
        .env("PADDOCK_DEV_TOKEN", "planted-dummy")
        .env("ACTIONS_RUNTIME_TOKEN", "planted-dummy")
        .env("RUNNER_TRACKING_ID", "planted-mark")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let names = shown_names(v["holder_pid"].as_u64().unwrap());
    assert_eq!(release(&root, v["slot"].as_str().unwrap(), v["token"].as_str().unwrap()).0, 0);
    assert!(
        names.iter().any(|n| n == paddock_env::lifeline::VAR),
        "control: the environment was read: {names:?}"
    );
    assert!(names.iter().any(|n| n == "RUNNER_TRACKING_ID"), "{names:?}");
    assert!(!names.iter().any(|n| n.ends_with("_TOKEN")), "{names:?}");
}

#[test]
fn racing_acquirers_never_share_a_slot() {
    const SLOTS: usize = 3;
    const RACERS: usize = 8;
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("ci");
    let jobs: Vec<_> = (0..RACERS).map(|i| d.path().join(format!("job{i}"))).collect();
    jobs.iter().for_each(|j| std::fs::create_dir(j).unwrap());
    let start = std::sync::Barrier::new(RACERS);
    let results: Vec<(i32, Value, String)> = std::thread::scope(|s| {
        let handles: Vec<_> = jobs
            .iter()
            .map(|job| {
                let (root, start) = (&root, &start);
                s.spawn(move || {
                    start.wait();
                    acquire(root, job, &SLOTS.to_string())
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut got: Vec<String> = results
        .iter()
        .filter(|r| r.0 == 0)
        .map(|r| r.1["slot"].as_str().unwrap().to_string())
        .collect();
    got.sort();
    assert_eq!(got, ["s1", "s2", "s3"], "exactly the three slots, each once: {results:?}");
    assert!(
        results.iter().filter(|r| r.0 != 0).all(|r| r.0 == 4),
        "the others are refused, not failed"
    );
    for r in results.iter().filter(|r| r.0 == 0) {
        let (slot, token) = (r.1["slot"].as_str().unwrap(), r.1["token"].as_str().unwrap());
        assert_eq!(release(&root, slot, token).0, 0);
    }
}

/// The CI kit's acquire (`dev ci isolation acquire`) with as many jobs as slots, all at once: every job gets a slot of its own.
#[test]
fn eight_parallel_acquires_get_eight_distinct_slots() {
    const N: usize = 8;
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("ci");
    let jobs: Vec<_> = (0..N).map(|i| d.path().join(format!("job{i}"))).collect();
    jobs.iter().for_each(|j| std::fs::create_dir(j).unwrap());
    let start = std::sync::Barrier::new(N);
    let results: Vec<(i32, Value, String)> = std::thread::scope(|s| {
        let handles: Vec<_> = jobs
            .iter()
            .map(|job| {
                let (root, start) = (&root, &start);
                s.spawn(move || {
                    start.wait();
                    acquire(root, job, &N.to_string())
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(results.iter().all(|r| r.0 == 0), "every job gets a slot: {results:?}");
    let mut got: Vec<String> = results.iter().map(|r| r.1["slot"].as_str().unwrap().to_string()).collect();
    got.sort();
    got.dedup();
    assert_eq!(got.len(), N, "eight distinct slots: {results:?}");
    for n in 1..=N as u32 {
        paddock_testkit::lock::await_held(&format!("s{n} is held by its job's holder"), || !is_free(&root, n));
    }
    for r in &results {
        assert_eq!(release(&root, r.1["slot"].as_str().unwrap(), r.1["token"].as_str().unwrap()).0, 0);
    }
    for n in 1..=N as u32 {
        paddock_testkit::lock::await_free("the slot is free", || !is_free(&root, n));
    }
}

fn idle_run(root: &Path, slot: &str, command: &[&str]) -> std::process::Output {
    crate::dev_bin::command()
        .args(["ci", "slot", "idle-run", "--slot", slot, "--root", root.to_str().unwrap(), "--"])
        .args(command)
        .output()
        .unwrap()
}

/// The disk sweep's guarantee: the command runs only on an idle slot and the slot stays locked until it ends, so no job can
/// take the slot while its folders are deleted; a held slot is skipped and its folders are left alone.
#[test]
fn idle_run_runs_only_on_an_idle_slot_and_holds_it_until_the_command_ends() {
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    let bin = crate::dev_bin::PATH;
    let r = root.to_str().unwrap();
    // Free: the command runs, and while it runs the slot is busy (it looks at the slot itself).
    let out = idle_run(&root, "s1", &[bin, "ci", "slot", "status", "--max", "1", "--root", r]);
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}");
    assert!(
        said.contains("s1 busy\n") && said.contains("s1 idle: ran"),
        "the command saw its slot locked: {said}"
    );
    paddock_testkit::lock::await_free("the lock goes with the command", || !is_free(&root, 1));
    // Held by a job: skipped, the command never runs.
    let (slot, token) = take(&root, &job, "1");
    let out = idle_run(&root, "s1", &[bin, "ci", "slot", "status", "--max", "1", "--root", r]);
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!((out.status.code(), said.trim()), (Some(0), "s1 busy: skipped"));
    assert_eq!(release(&root, &slot, &token).0, 0);
    // A failing command is a failure; a bad slot, no command or a program that cannot start are reported.
    assert_eq!(
        idle_run(&root, "s1", &[bin, "ci", "slot", "status", "--max", "0", "--root", r])
            .status
            .code(),
        Some(1)
    );
    assert_eq!(idle_run(&root, "s0", &[bin]).status.code(), Some(2));
    assert_eq!(idle_run(&root, "s1", &[]).status.code(), Some(2));
    let missing = d.path().join("no-such-program");
    let out = idle_run(&root, "s1", &[missing.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("could not be started"));
}

/// A pipe the job's runner waits on must not be kept open by the holder (a descriptor above 2 inherited by `acquire`).
#[cfg(unix)]
#[test]
fn the_holder_does_not_keep_an_inherited_pipe_open() {
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    let script = r#"exec 7>&1 1>/dev/null; exec "$0" ci slot acquire --max 1 --owner "$1" --root "$2" --poll-ms 20 --max-hold-secs 120"#;
    let (tx, rx) = std::sync::mpsc::channel();
    let (bin, job_arg, root_arg) = (crate::dev_bin::PATH, job.display().to_string(), root.display().to_string());
    std::thread::spawn(move || {
        // `output()` returns only when every holder of the pipe's write end has closed it.
        let out = TestCommand::new("sh")
            .args(["-c", script, bin, &job_arg, &root_arg])
            .output()
            .unwrap();
        let _ = tx.send(out.status.code());
    });
    let code = rx
        .recv_timeout(paddock_testkit::HANG_GUARD)
        .expect("the pipe stayed open: the holder kept an inherited descriptor");
    assert_eq!(code, Some(0));
    paddock_testkit::lock::await_held("the holder is still running", || !is_free(&root, 1));
    // The step's output went to /dev/null, so the holder's own record gives the token to release with.
    let token = FsLocks::new(&root).read_owner(SlotId::new(1).unwrap()).unwrap().unwrap().token;
    assert_eq!(release(&root, "s1", &token).0, 0);
    paddock_testkit::lock::await_free("the slot is free", || !is_free(&root, 1));
}

/// Windows hands a child every inheritable handle of its parent, and Unix runs the same shape of check through the descriptor
/// test above: a step's output pipe must be closed when `acquire` ends, whatever the holder does.
#[test]
fn the_step_output_pipe_closes_when_acquire_ends_even_though_the_holder_lives_on() {
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let (bin, job_arg, root_arg) = (crate::dev_bin::PATH, job.display().to_string(), root.display().to_string());
    std::thread::spawn(move || {
        // `output()` returns only when every holder of the stdout and stderr pipes has closed it.
        let out = TestCommand::new(bin)
            .args([
                "ci",
                "slot",
                "acquire",
                "--max",
                "1",
                "--owner",
                &job_arg,
                "--root",
                &root_arg,
                "--poll-ms",
                POLL,
                "--max-hold-secs",
                "120",
            ])
            .output()
            .unwrap();
        let _ = tx.send((out.status.code(), String::from_utf8_lossy(&out.stdout).trim().to_string()));
    });
    let (code, said) = rx
        .recv_timeout(paddock_testkit::HANG_GUARD)
        .expect("the step's pipe stayed open: the holder inherited it");
    assert_eq!(code, Some(0));
    let token = said.split_whitespace().nth(1).unwrap().to_string();
    paddock_testkit::lock::await_held("the holder is still running", || !is_free(&root, 1));
    release(&root, "s1", &token);
}

/// The step's output pipe can reach `acquire` as an inherited handle that is not one of its standard handles: `./dev ci isolation
/// acquire` starts `ci slot acquire` with the default handle inheritance, so `acquire` inherits the step's pipe from it as a plain
/// handle. The Gitea runner waits 10 s for a step's pipe to close after the step ends, then ends every process of the step's job
/// object (gitea/runner internal/pkg/process/treekill.go), which killed a holder that had inherited it (run 8019, jobs 37039 and
/// 37040, where two jobs then shared slot s1). Here the test is `isolation acquire`: an inheritable pipe that `acquire` inherits as
/// a plain handle must be closed once `acquire` has ended, while its holder lives on.
#[cfg(windows)]
#[test]
#[allow(unsafe_code)] // one Win32 call that marks the test's own pipe handle inheritable
fn the_holder_does_not_keep_a_pipe_that_acquire_inherited_as_a_plain_handle() {
    use std::io::Read;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    let (mut reader, writer) = std::io::pipe().unwrap();
    // SAFETY: the handle is the test's own open pipe; only its inherit flag changes.
    assert_ne!(
        unsafe { SetHandleInformation(writer.as_raw_handle(), HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) },
        0
    );
    let (code, v, err) = acquire(&root, &job, "1");
    assert_eq!(code, 0, "{v} {err}");
    // `acquire` has ended; only the holder could still have the write end.
    drop(writer);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut rest = Vec::new();
        let _ = tx.send(reader.read_to_end(&mut rest).map(|_| ()));
    });
    // About 15 s, so the verdict and the release below run inside nextest's 60 s bound; acquire has already ended, so a closed pipe
    // shows at once.
    // conformance: expiry-under-test — the window is the runner's 10 s wait for a step's pipe (gitea/runner treekill.go), plus margin
    let closed = rx.recv_timeout(Duration::from_secs(15));
    paddock_testkit::lock::await_held("the holder is still running", || !is_free(&root, 1));
    // Release before the verdict, so a failure leaves no holder behind.
    let token = v["token"].as_str().unwrap().to_string();
    assert_eq!(release(&root, "s1", &token).0, 0);
    assert!(
        matches!(closed, Ok(Ok(()))),
        "the pipe stayed open after acquire ended: the holder inherited it ({closed:?})"
    );
}

#[test]
fn a_release_with_the_wrong_token_leaves_the_slot_with_its_holder() {
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    let (slot, token) = take(&root, &job, "1");
    let (code, _, _) = release(&root, &slot, "not-the-token");
    assert_eq!(
        code, 0,
        "a slot that is not yours is not yours to release, and that is not an error"
    );
    paddock_testkit::lock::await_held("the holder keeps it", || !is_free(&root, 1));
    assert_eq!(release(&root, &slot, &token).0, 0);
    paddock_testkit::lock::await_free("the slot is free", || !is_free(&root, 1));
}

#[test]
fn a_program_inside_the_job_folder_cannot_hold_a_slot() {
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir_all(job.join("bin")).unwrap();
    let copy = job.join("bin").join(if cfg!(windows) { "paddock-dev.exe" } else { "paddock-dev" });
    std::fs::copy(crate::dev_bin::PATH, &copy).unwrap();
    let out = TestCommand::new(&copy)
        .args([
            "--json",
            "ci",
            "slot",
            "acquire",
            "--max",
            "1",
            "--owner",
            job.to_str().unwrap(),
            "--root",
            root.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stdout).contains("inside the job folder"));
    paddock_testkit::lock::await_free("no holder was started", || !is_free(&root, 1));
}

/// Sets the flag when it goes out of scope, so a panic in the test body still stops the prober (a flag set only on the success path
/// left the prober, and with it the test run, waiting forever).
struct StopOnDrop<'a>(&'a std::sync::atomic::AtomicBool);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

#[test]
fn acquire_is_never_refused_because_a_status_probe_looked_at_the_slot() {
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            let locks = FsLocks::new(&root);
            // Its own deadline as well: the probe ends even if nothing ever sets the flag.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
            while !stop.load(std::sync::atomic::Ordering::Relaxed) && std::time::Instant::now() < deadline {
                let _ = paddock_slots::slot_states(&locks, 1);
            }
        });
        let _stop = StopOnDrop(&stop);
        // The slot is free all the time: a probe in flight only makes it "not ready" for an instant, so the acquirer keeps trying until
        // it takes it (the wait is the hang guard, no clock decides).
        let guard_ms = paddock_testkit::HANG_GUARD.as_millis().to_string();
        for _ in 0..8 {
            let (code, v, err) = acquire_waiting(&root, &job, "1", &guard_ms);
            assert_eq!(code, 0, "{v} {err}");
            let (slot, token) = (v["slot"].as_str().unwrap().to_string(), v["token"].as_str().unwrap().to_string());
            assert_eq!(release(&root, &slot, &token).0, 0);
        }
    });
}

/// The refusal says how long the holder kept trying (ER-27); a probe in flight is covered in paddock-slots (fs.rs).
#[test]
fn a_refusal_says_how_long_the_holder_kept_trying() {
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    let (_, token) = take(&root, &job, "1");
    let (code, v, err) = acquire(&root, &job, "1");
    assert_eq!((code, v["kind"].clone()), (4, "refused".into()));
    assert!(err.contains("kept trying for 0.1 s"), "{err}");
    assert_eq!(release(&root, "s1", &token).0, 0);
}

#[test]
fn failures_of_the_slot_files_are_reported_with_exit_1_by_every_command() {
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    let file_root = d.path().join("not-a-folder");
    std::fs::write(&file_root, "x").unwrap();
    let r = file_root.to_str().unwrap();
    assert_eq!(dev(&["ci", "slot", "status", "--max", "1", "--root", r]).0, 1);
    assert_eq!(release(&file_root, "s1", "t").0, 1);
    assert_eq!(
        dev(&["ci", "slot", "hold", "--max", "1", "--owner", job.to_str().unwrap(), "--root", r]).0,
        1
    );
    assert_eq!(
        dev(&["ci", "slot", "hold", "--max", "0", "--owner", job.to_str().unwrap(), "--root", r]).0,
        2
    );
    assert_eq!(acquire(&file_root, &job, "1").0, 1, "a CI home that is a file cannot be created");
    // The home exists but its slots folder is a file: the holder cannot take a slot and says nothing.
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("slots"), "x").unwrap();
    let (code, v, err) = acquire(&root, &job, "1");
    assert_eq!(code, 1, "{v}");
    assert!(err.contains("ended before it took a slot"), "{err}");
}

/// That the slot was held comes from `acquire` (exit 0 and the slot it names), never from a look at the lock afterwards: on a busy
/// machine the 1 s cap is over before this process looks (nightly 11064, job 79629: it waited 300 s for a hold that had ended).
#[test]
fn a_holder_lets_go_at_its_lifetime_cap_while_the_job_folder_still_exists() {
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    let args = |command| {
        let (job, root) = (job.to_str().unwrap().to_string(), root.to_str().unwrap().to_string());
        [
            "ci",
            "slot",
            command,
            "--max",
            "1",
            "--owner",
            &job,
            "--root",
            &root,
            "--poll-ms",
            POLL,
            "--max-hold-secs",
            "1",
        ]
        .map(String::from)
    };
    let acquire = args("acquire");
    let (code, v, err) = dev(&acquire.each_ref().map(String::as_str));
    assert_eq!((code, v["slot"].as_str()), (0, Some("s1")), "{v} {err}");
    wait_until_free(&root, 1);
    assert!(job.try_exists().unwrap(), "the job folder was never removed");
    // Why it let go: the detached holder's pipes are closed, so the same holder runs here in the foreground and names its reason.
    let out = crate::dev_bin::command().arg("--json").args(args("hold")).output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said} {}", String::from_utf8_lossy(&out.stderr));
    let (announced, report) = said
        .split_once('\n')
        .unwrap_or_else(|| panic!("an announcement and a report: {said:?}"));
    assert!(announced.contains("s1"), "it held the slot first: {said:?}");
    let report: Value = serde_json::from_str(report.trim()).unwrap_or_else(|e| panic!("{e}: {said:?}"));
    assert_eq!(
        report["ended"], "s1 Expired",
        "the cap ended the hold, not a release, the job folder or its lifeline"
    );
    assert!(job.try_exists().unwrap(), "the job folder was never removed");
}

/// `token` comes as setup-rust hands it to the job's later steps.
fn check(root: &Path, slot: &str, token: Option<&str>, lock: Option<&str>) -> (i32, Value, String) {
    let mut args = vec!["ci", "slot", "check", "--slot", slot, "--root", root.to_str().unwrap()];
    if let Some(l) = lock {
        args.extend(["--lock", l]);
    }
    dev_with(&args, &[("PADDOCK_CI_LANE_TOKEN", token.unwrap_or(""))])
}

/// The lock file is the same one for whoever holds the slot, and the note of the holder before goes: only the token tells.
#[test]
fn the_end_of_job_check_tells_another_jobs_hold_from_its_own() {
    let d = tempfile::tempdir().unwrap();
    let (root, first, second) = (d.path().join("ci"), d.path().join("first"), d.path().join("second"));
    std::fs::create_dir(&first).unwrap();
    std::fs::create_dir(&second).unwrap();
    let (code, a, err) = acquire(&root, &first, "1");
    assert_eq!(code, 0, "{a} {err}");
    // The first holder ends before its job does.
    std::fs::remove_dir(&first).unwrap();
    wait_until_free(&root, 1);
    let (code, b, err) = acquire(&root, &second, "1");
    assert_eq!(code, 0, "{b} {err}");
    let of = |v: &Value, field: &str| v[field].as_str().unwrap().to_string();
    let lock = of(&b, "lock");
    assert_eq!(of(&a, "lock"), lock);

    let (code, _, err) = check(&root, "s1", Some(&of(&a, "token")), Some(&lock));
    assert_ne!(code, 0);
    assert!(err.contains("Another job holds slot s1 now"), "{err}");
    // Nothing to compare: not known, with the lock file's identity too.
    for lock in [None, Some(lock.as_str())] {
        let (code, _, err) = check(&root, "s1", None, lock);
        assert_ne!(code, 0);
        assert!(err.contains("still holds slot s1 is not known"), "{err}");
    }
    let (code, v, err) = check(&root, "s1", Some(&of(&b, "token")), None);
    assert_eq!((code, &v["held"]), (0, &Value::Bool(true)), "{v} {err}");
    // Its record names nobody any more.
    std::fs::remove_file(root.join("slots/s1.owner")).unwrap();
    let (code, _, err) = check(&root, "s1", Some(&of(&b, "token")), None);
    assert_ne!(code, 0);
    assert!(err.contains("still holds slot s1 is not known"), "{err}");
}

#[cfg(unix)]
#[test]
fn the_end_of_job_check_reports_a_lane_whose_lock_file_was_deleted_mid_job() {
    // ADR 0111: an old job's sccache cleanup can delete a held lock file. The holder is detached with its pipes cleared, so only this
    // check (the sccache-stats step) can tell the job. Control: a held slot with its own lock file passes.
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    let (code, v, err) = acquire(&root, &job, "2");
    assert_eq!(code, 0, "{v} {err}");
    let lock = v["lock"].as_str().expect("acquire reports the lock file's identity").to_string();
    let token = v["token"].as_str().expect("acquire reports the holder's token").to_string();
    let (code, v, err) = check(&root, "s1", Some(&token), Some(&lock));
    assert_eq!(code, 0, "an intact lane passes: {v} {err}");
    let lock_file = root.join("slots/s1.lock");
    std::fs::remove_file(&lock_file).unwrap();
    // The holder notices at its next look and says why, in a file the check reads.
    let lost = root.join("slots/s1.lost");
    assert!(
        paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || lost.try_exists().unwrap()),
        "the holder never wrote its reason"
    );
    let (code, _, err) = check(&root, "s1", Some(&token), Some(&lock));
    assert_ne!(code, 0, "{err}");
    assert!(
        err.contains("Slot s1 was lost during this job") && err.contains("deleted or replaced"),
        "{err}"
    );
}

#[cfg(unix)]
#[test]
fn the_end_of_job_check_reports_a_replaced_lock_file_and_a_holder_that_is_gone() {
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    let (_, v, _) = acquire(&root, &job, "2");
    let lock = v["lock"].as_str().unwrap().to_string();
    // Not the file this job locked (the identity differs): said, with both identities.
    let (code, _, err) = check(&root, "s1", None, Some("1:1"));
    assert_ne!(code, 0);
    assert!(err.contains("is not the one this job locked") && err.contains(&lock), "{err}");
    // The job folder goes: the holder ends and the slot is free, so nobody holds it.
    std::fs::remove_dir(&job).unwrap();
    wait_until_free(&root, 1);
    let (code, _, err) = check(&root, "s1", None, None);
    assert_ne!(code, 0);
    assert!(err.contains("Nobody holds slot s1"), "{err}");
}

/// The holder's own output reaches nobody, so what it cannot find out stands beside its lock: through the real holder. A folder in the
/// place of the request can be read as a file by nobody, on no system.
#[test]
fn the_status_says_why_a_holder_that_cannot_look_keeps_its_slot() {
    let d = tempfile::tempdir().unwrap();
    let (root, job) = (d.path().join("ci"), d.path().join("job"));
    std::fs::create_dir(&job).unwrap();
    // What the holder before said is not about this one.
    std::fs::create_dir_all(root.join("slots")).unwrap();
    for old in ["s1.lost", "s1.unread"] {
        std::fs::write(root.join("slots").join(old), "an earlier job").unwrap();
    }
    let (code, v, err) = acquire(&root, &job, "1");
    assert_eq!(code, 0, "{v} {err}");
    let unread = || status(&root)["slots"][0]["unread"].clone();
    assert_eq!(unread(), Value::Null);
    let (code, _, err) = check(&root, "s1", v["token"].as_str(), None);
    assert_eq!(code, 0, "{err}");

    let request = root.join("slots/s1.release");
    std::fs::create_dir(&request).unwrap();
    let until = |what: &str, done: &dyn Fn(&Value) -> bool| {
        assert!(
            paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || done(&unread())),
            "{what}: {}",
            unread()
        );
    };
    until("the holder says what it cannot read", &|v| {
        v.as_str().is_some_and(|why| why.contains("whether a release was asked for"))
    });
    std::fs::remove_dir(&request).unwrap();
    until("the note goes when it can look again", &Value::is_null);
}

/// What cannot be read is not known: neither "gone" nor passed over.
#[test]
fn the_end_of_job_check_does_not_guess_about_a_file_it_cannot_read() {
    let d = tempfile::tempdir().unwrap();
    let slots = d.path().join("slots");
    let refused = || {
        let (code, _, err) = check(d.path(), "s1", Some("a token"), None);
        assert_ne!(code, 0);
        assert!(err.contains("still holds slot s1 is not known"), "{err}");
    };
    std::fs::create_dir_all(slots.join("s1.lost")).unwrap();
    refused();
    std::fs::remove_dir(slots.join("s1.lost")).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(slots.join("s1.lock"), slots.join("s1.lock")).unwrap();
        refused();
    }
}

/// Slot affinity: `crate` and `paddock-dev` start together and race for s1 and s2; a job that lands on another slot than last time
/// starts with a cold compile cache. A kind of job (the key) gets the slot it held last, whatever the order it comes in.
#[test]
fn a_kind_of_job_gets_the_slot_it_held_last_whatever_the_order() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("ci");
    let job = |n: &str| {
        let p = d.path().join(n);
        std::fs::create_dir(&p).unwrap();
        p
    };
    // Round 1: A then B take s1 and s2, then both finish.
    let (a1, b1) = (job("a1"), job("b1"));
    let (_, va, _) = acquire_key(&root, &a1, "2", "CI/crate/macOS");
    let (_, vb, _) = acquire_key(&root, &b1, "2", "CI/paddock-dev/macOS");
    assert_eq!((va["slot"].as_str(), vb["slot"].as_str()), (Some("s1"), Some("s2")), "{va} {vb}");
    for v in [&va, &vb] {
        assert_eq!(release(&root, v["slot"].as_str().unwrap(), v["token"].as_str().unwrap()).0, 0);
    }
    // Round 2: B comes first and gets s2 (its own), then A gets s1 (its own).
    let (a2, b2) = (job("a2"), job("b2"));
    let (code, vb, err) = acquire_key(&root, &b2, "2", "CI/paddock-dev/macOS");
    assert_eq!((code, vb["slot"].as_str()), (0, Some("s2")), "B gets its previous slot: {vb} {err}");
    assert!(!err.contains("::notice::"), "a warm slot says nothing: {err}");
    let (code, va, _) = acquire_key(&root, &a2, "2", "CI/crate/macOS");
    assert_eq!((code, va["slot"].as_str()), (0, Some("s1")), "{va}");
    for v in [&va, &vb] {
        release(&root, v["slot"].as_str().unwrap(), v["token"].as_str().unwrap());
    }
}

/// The kind's last slot is busy: the job takes a free one and says once that its cache will be cold. A key that names nothing
/// readable (a damaged record) behaves as no key.
#[test]
fn a_busy_last_slot_falls_back_with_one_cold_cache_notice_and_a_damaged_record_is_no_preference() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("ci");
    let job = |n: &str| {
        let p = d.path().join(n);
        std::fs::create_dir(&p).unwrap();
        p
    };
    let (first, blocker) = (job("first"), job("blocker"));
    let (_, v, _) = acquire_key(&root, &first, "2", "CI/crate/macOS");
    assert_eq!(v["slot"].as_str(), Some("s1"));
    release(&root, "s1", v["token"].as_str().unwrap());
    // Somebody else (no key) takes s1.
    let (_, other, _) = acquire(&root, &blocker, "2");
    assert_eq!(other["slot"].as_str(), Some("s1"));
    let (code, v, err) = acquire_key(&root, &job("second"), "2", "CI/crate/macOS");
    assert_eq!((code, v["slot"].as_str()), (0, Some("s2")), "{v} {err}");
    assert_eq!(err.matches("::notice::").count(), 1, "one notice: {err}");
    assert!(err.contains("s1") && err.contains("s2") && err.contains("cold"), "{err}");
    release(&root, "s2", v["token"].as_str().unwrap());
    release(&root, "s1", other["token"].as_str().unwrap());
    // A record that is not a slot name is read as no record.
    std::fs::write(root.join("slots/last/CI_crate_macOS"), "not a slot").unwrap();
    let (code, v, err) = acquire_key(&root, &job("third"), "2", "CI_crate_macOS");
    assert_eq!((code, v["slot"].as_str()), (0, Some("s1")), "{v} {err}");
    release(&root, "s1", v["token"].as_str().unwrap());
}
