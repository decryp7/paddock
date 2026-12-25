//! A build waits for room and never is refused; a run's limits, and what its log and its lines hold. Fake load, real files in a temp folder;
//! the other "running" step is a file that is held locked, as a step holds its own.
use crate::helpers::*;
#[cfg(unix)]
use paddock_env::held_lock::{HeldLock, Mode};
#[cfg(unix)]
use paddock_run::exit;
use paddock_run::room::{Admission, Asks, learn};
#[cfg(unix)]
use paddock_run::runner::{Given, step};
use paddock_run::runner::{RunOpts, run};
use paddock_run::safe::Argv;
use std::time::{Duration, Instant};

/// Plants the "running" entry of another step that still runs: a file somebody holds locked, for as long as the answer lives.
#[cfg(unix)]
fn plant_other(rig: &Rig) -> HeldLock {
    let dir = rig.root().join("running");
    std::fs::create_dir_all(&dir).unwrap();
    let other = dir.join("41.1.0");
    std::fs::write(&other, b"other").unwrap();
    // A step that ended without removing its entry: nobody holds it, so the next count removes it.
    std::fs::write(dir.join("4294967294.1"), b"").unwrap();
    HeldLock::try_lock(std::fs::File::open(&other).unwrap(), Mode::Shared)
        .unwrap()
        .expect("nobody else holds the planted file")
}

/// A build on a machine with `memory_mb` MiB free, beside another running step: its exit code, what was said, the log.
#[cfg(unix)]
fn build(memory_mb: u64) -> (i32, String, String) {
    let rig = Rig::new();
    rig.load.set_memory_mb(Some(memory_mb));
    let other = plant_other(&rig);
    let a = rig.agent(41);
    let args = Argv::new(["vitest", "run"]);
    let mut given = Given::of(&args);
    // What the command was given, and that it was told not to wait again.
    given.command = Box::new(|words| {
        let mut c = paddock_proc::command("sh");
        let script = r#"echo "$DEVKIT_RUN_ROOM" > "$0"; echo "$@" >> "$0""#;
        c.args(["-c", script]).arg(rig.root().join("given"));
        c.args(words);
        c
    });
    let over = step(&a.h, &req("A"), given, RunOpts::default(), &|| None);
    let log = std::fs::read_to_string(rig.root().join("log-41.clef")).unwrap_or_default();
    let left = std::fs::read_dir(rig.root().join("running")).unwrap();
    assert_eq!(left.count(), 1, "only the other step's entry is left");
    drop(other);
    let given = std::fs::read_to_string(rig.root().join("given")).unwrap();
    (over.end.exit, a.said(), log + "\n" + &given)
}

#[cfg(unix)]
#[test]
fn a_build_on_a_full_machine_waits_says_why_and_starts_with_one_thread_in_the_end() {
    let (code, said, log) = build(4096);
    assert_eq!(code, 0, "{said}");
    let line = "A waits for room: only 4.0 GB of memory is free; it starts after";
    assert!(said.contains(line), "{said}");
    assert!(said.contains("Running now: other"), "{said}");
    assert!(
        said.contains("::warning::run: A no room after 60"),
        "{said}"
    );
    assert!(log.ends_with("\n1\nvitest --maxWorkers=1 run\n"), "{log}");
    let looked = log.lines().find(|l| l.contains("looked for room")).unwrap();
    for part in [
        "free memory 4.0 GB",
        "\"NeededMemoryMb\":8192",
        "\"Missing\":",
    ] {
        assert!(looked.contains(part), "{looked}");
    }
}

#[cfg(unix)]
#[test]
fn a_build_on_a_machine_with_room_starts_as_it_is() {
    let (code, said, log) = build(9000);
    assert_eq!(code, 0, "{said}");
    assert!(
        !said.contains("room") && !said.contains("::warning::"),
        "{said}"
    );
    assert!(log.ends_with("\n1\nvitest run\n"), "{log}");
}

/// A stop that comes during the wait ends the step before its command exists.
#[cfg(unix)]
#[test]
fn a_stop_during_the_wait_starts_nothing() {
    let rig = Rig::new();
    rig.load.set_memory_mb(Some(4096));
    let a = rig.agent(45);
    let args = Argv::new(["vitest", "run"]);
    let mut given = Given::of(&args);
    let made = std::sync::atomic::AtomicBool::new(false);
    given.command = Box::new(|_| {
        made.store(true, std::sync::atomic::Ordering::SeqCst);
        paddock_proc::command("true")
    });
    let stop = || a.said().contains("waits for room").then_some(143);
    let over = step(&a.h, &req("A"), given, RunOpts::default(), &stop);
    assert_eq!((over.end.exit, over.by), (143, None), "{}", a.said());
    assert!(!made.load(std::sync::atomic::Ordering::SeqCst));
}

/// Whether a build whose last good runs needed `bytes` waits on a machine with 4 GiB free.
fn waits_with_a_need_of(bytes: u64) -> bool {
    let rig = Rig::new();
    rig.load.set_memory_mb(Some(4096));
    let a = rig.agent(44);
    learn(&a.h, "row", Some(bytes)).unwrap();
    let asks = Asks {
        name: "A",
        key: Some("row"),
        words: &["cargo", "build"].map(String::from),
        ..Asks::default()
    };
    let waits = || a.said().contains("waits for room");
    assert!(Admission::of(Some(&a.h), &asks, &waits).has_looked());
    waits()
}

/// What the last good runs of the row needed is the limit, in the place of the machine's number. A run waits once, and another run of the
/// same process has a wait of its own.
#[test]
fn a_step_waits_only_when_it_needed_more_than_is_free() {
    assert!(!waits_with_a_need_of(1 << 30));
    assert!(waits_with_a_need_of(6 << 30));
}

/// Two steps of one run wait together: the one that joins leaves at its own stop, and what it needs counts for the look of the first.
#[test]
fn a_step_that_joins_a_wait_keeps_its_stop_and_brings_its_need() {
    use std::sync::mpsc::channel;
    let rig = Rig::new();
    rig.load.set_memory_mb(Some(512));
    let a = rig.agent(46);
    let h = &a.h;
    learn(h, "small", Some(1 << 30)).unwrap();
    learn(h, "large", Some(6 << 30)).unwrap();
    let words = ["cargo", "build"].map(String::from);
    let asks = |name| Asks {
        name,
        key: Some(name),
        words: &words,
        ..Asks::default()
    };
    let (begun, has_begun) = channel();
    let (go, may_go) = channel::<()>();
    let asks = &asks;
    let first = std::thread::scope(|s| {
        let first = s.spawn(move || {
            // Asked in each turn of the wait; the first turn stands until the test lets it go on.
            let stopped = || {
                let _ = begun.send(());
                let _ = may_go.recv();
                false
            };
            Admission::of(Some(h), &asks("small"), &stopped)
        });
        has_begun.recv().unwrap();
        let joins = s.spawn(move || Admission::of(Some(h), &asks("large"), &|| true));
        paddock_testkit::wait::wait_until("the one that is stopped leaves", || joins.is_finished());
        assert!(
            joins.join().unwrap().words().is_none(),
            "nothing of the wait"
        );
        // Enough for the first alone, and not for both.
        rig.load.set_memory_mb(Some(4096));
        drop(go);
        first.join().unwrap()
    });
    assert!(first.words().is_some(), "no room for both, so one thread");
    assert!(
        a.said().contains("only 4.0 GB of memory is free"),
        "{}",
        a.said()
    );
}

/// A typed command of a few milliseconds must not wait for the next look of a slow loop. One quick start out of many proves it, so a
/// loaded machine makes this test longer and never red: a loop that sleeps longer than the limit cannot give a single one.
#[test]
fn a_short_command_costs_little_more_than_the_command() {
    const MORE: Duration = Duration::from_millis(15);
    let rig = Rig::new();
    let a = rig.agent(43);
    let me = std::env::current_exe().unwrap();
    let words = [me.to_str().unwrap(), "--exact", "no_test_has_this_name"];
    let mut least = Duration::MAX;
    for _ in 0..200 {
        let from = Instant::now();
        let alone = paddock_testkit::TestCommand::new(words[0])
            .args(&words[1..])
            .output()
            .unwrap();
        // clock: data — the cost of the command alone, measured: it is taken off the cost of the run
        let took = from.elapsed();
        assert!(alone.status.success());
        let from = Instant::now();
        assert_eq!(
            run(
                &a.h,
                req("N"),
                &Argv::new(words),
                RunOpts::default(),
                &|| None
            ),
            0
        );
        // clock: data — the subject is this cost and the verdict is a time: the least of up to 200 starts, red only when all of them are slow
        least = least.min(from.elapsed().saturating_sub(took));
        if least < MORE {
            return;
        }
    }
    panic!("the least a run added to the command is {least:?}");
}

#[cfg(unix)]
#[test]
fn a_command_over_the_run_limit_is_ended_with_the_run_limit_code() {
    let rig = Rig::new();
    let n = rig.agent(12);
    let args = paddock_run::safe::Argv::new(["sh", "-c", "sleep 30"]);
    let code = run(
        &n.h,
        req("N"),
        &args,
        RunOpts {
            // clock: expires — `sleep 30`, which outlasts it
            run_max: Some(Duration::from_secs(1)),
            ..RunOpts::default()
        },
        &|| None,
    );
    assert_eq!(code, exit::RUN_LIMIT);
    assert!(n.said().contains("run limit"), "{}", n.said());
}

/// A known value of no shape, as an argument that would stay: the activity log of a nested run does not hold it.
#[test]
fn a_nested_run_logs_its_command_without_the_values_this_machine_knows() {
    let value = ["quiet", "Harbour", "72"].concat();
    let rig = Rig::new();
    let mut cfg = rig.cfg();
    cfg.secrets = paddock_run::mask::Secrets::of([("NAS_PASSWORD".to_string(), value.clone())]);
    let n = rig.agent_with(12, cfg);
    let args = paddock_run::safe::Argv::new(["git", "no-such-command", &value]);
    let code = paddock_run::runner::run_nested(
        &n.h,
        &"N".into(),
        &args,
        RunOpts::default(),
        &|| None,
        "r-1:7",
    );
    assert_ne!(code, 0);
    let log = std::fs::read_to_string(rig.root().join("log-12.clef")).unwrap();
    assert!(log.contains("git no-such-command ***"), "{log}");
    assert!(!log.contains(&value) && !n.said().contains(&value), "{log}");
}

/// The same for what a failing command wrote as errors: its tail is in the log, the value is not.
#[cfg(unix)]
#[test]
fn a_failed_run_logs_the_end_of_its_errors_without_the_values_this_machine_knows() {
    let value = ["quiet", "Harbour", "72"].concat();
    let rig = Rig::new();
    let mut cfg = rig.cfg();
    cfg.secrets = paddock_run::mask::Secrets::of([("NAS_PASSWORD".to_string(), value.clone())]);
    let n = rig.agent_with(12, cfg);
    let say = format!("echo could not sign in as {value} >&2; exit 3");
    let args = paddock_run::safe::Argv::new(["sh", "-c", &say]);
    assert_eq!(run(&n.h, req("N"), &args, RunOpts::default(), &|| None), 3);
    let log = std::fs::read_to_string(rig.root().join("log-12.clef")).unwrap();
    assert!(log.contains("could not sign in as ***"), "{log}");
    assert!(!log.contains(&value) && !n.said().contains(&value), "{log}");
}
