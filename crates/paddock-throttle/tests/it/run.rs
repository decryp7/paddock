//! A run starts at once and never refuses for memory; its limits, and what its log and its lines hold. Fake load, real files in a temp folder;
//! the other "running" step is a real process (the count goes by identity).
use crate::helpers::*;
use paddock_proc::ProcessId;
use paddock_throttle::exit;
use paddock_throttle::runner::{LOW_MEMORY_MB, RunOpts, begin, run};
use paddock_throttle::safe::Argv;
use std::time::{Duration, Instant};

/// Plants the "running" entry of another live process (a `sleep` the test started) and returns its handle.
fn plant_other(rig: &Rig) -> paddock_testkit::TestChild {
    let child = paddock_testkit::TestCommand::new("sleep")
        .arg("60")
        .spawn()
        .expect("sleep");
    let id = ProcessId::of(child.id()).expect("identity");
    let dir = rig.root().join("running");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{}.{}", id.pid(), id.started().as_micros())),
        b"",
    )
    .unwrap();
    // A step that ended without removing its entry: not counted, and removed by the next count.
    std::fs::write(dir.join("4294967294.1"), b"").unwrap();
    child
}

fn start(memory_mb: u64) -> (String, String, Vec<String>) {
    let rig = Rig::new();
    rig.load.set_memory_mb(Some(memory_mb));
    let mut other = plant_other(&rig);
    let a = rig.agent(41);
    let mark = begin(&a.h, &req("A"));
    assert!(mark.is_some(), "the step is among the running ones");
    let said = a.said();
    let log = std::fs::read_to_string(rig.root().join("log-41.clef")).unwrap_or_default();
    let left: Vec<String> = std::fs::read_dir(rig.root().join("running"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    drop(mark);
    let _ = other.kill();
    let _ = other.wait();
    (said, log, left)
}

#[test]
fn under_8_gib_one_warning_with_the_figure_and_the_running_steps_and_both_in_the_log() {
    let (said, log, left) = start(4096);
    assert!(
        said.contains("::warning::throttle: A starts with 4.0 GiB"),
        "{said}"
    );
    assert!(
        said.contains("2 heavy steps running") && said.contains("not held back"),
        "{said}"
    );
    assert_eq!(said.matches("::warning::").count(), 1, "{said}");
    let record = log
        .lines()
        .find(|l| l.contains("admitted at once"))
        .expect("the admission record");
    assert!(
        record.contains("\"AvailableMemoryMb\":4096") && record.contains("\"RunningSteps\":2"),
        "{record}"
    );
    assert!(log.contains("low memory at the start of a step"), "{log}");
    assert!(
        !left.iter().any(|n| n.starts_with("4294967294")),
        "an ended step's entry is removed: {left:?}"
    );
}

#[test]
fn with_enough_memory_nothing_is_warned_but_the_record_still_has_the_figures() {
    let (said, log, _) = start(LOW_MEMORY_MB);
    assert!(!said.contains("::warning::"), "{said}");
    let record = log
        .lines()
        .find(|l| l.contains("admitted at once"))
        .expect("the admission record");
    assert!(
        record.contains(&format!("\"AvailableMemoryMb\":{LOW_MEMORY_MB}")),
        "{record}"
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
    let args = paddock_throttle::safe::Argv::new(["sh", "-c", "sleep 30"]);
    let t = std::time::Instant::now();
    let code = run(
        &n.h,
        req("N"),
        &args,
        RunOpts {
            run_max: Some(Duration::from_secs(1)),
            ..RunOpts::default()
        },
        &|| None,
    );
    assert_eq!(code, exit::RUN_LIMIT);
    assert!(t.elapsed() < Duration::from_secs(20));
    assert!(n.said().contains("run limit"), "{}", n.said());
}

/// A known value of no shape, as an argument that would stay: the activity log of a nested run does not hold it.
#[test]
fn a_nested_run_logs_its_command_without_the_values_this_machine_knows() {
    let value = ["quiet", "Harbour", "72"].concat();
    let rig = Rig::new();
    let mut cfg = rig.cfg();
    cfg.secrets =
        paddock_throttle::mask::Secrets::of([("NAS_PASSWORD".to_string(), value.clone())]);
    let n = rig.agent_with(12, cfg);
    let args = paddock_throttle::safe::Argv::new(["git", "no-such-command", &value]);
    let code = paddock_throttle::runner::run_nested(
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
    cfg.secrets =
        paddock_throttle::mask::Secrets::of([("NAS_PASSWORD".to_string(), value.clone())]);
    let n = rig.agent_with(12, cfg);
    let say = format!("echo could not sign in as {value} >&2; exit 3");
    let args = paddock_throttle::safe::Argv::new(["sh", "-c", &say]);
    assert_eq!(run(&n.h, req("N"), &args, RunOpts::default(), &|| None), 3);
    let log = std::fs::read_to_string(rig.root().join("log-12.clef")).unwrap();
    assert!(log.contains("could not sign in as ***"), "{log}");
    assert!(!log.contains(&value) && !n.said().contains(&value), "{log}");
}
