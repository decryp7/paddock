//! Steps that do not queue (user decision 584) warn about low memory and never refuse; the log record carries the figures so the trial can
//! be judged. Fake load, real files in a temp folder; the other "running" step is a real process (the count goes by identity).
use crate::helpers::*;
use paddock_proc::ProcessId;
use paddock_throttle::runner::{LOW_MEMORY_MB, RunOpts, admit};

fn opts() -> RunOpts {
    RunOpts {
        gate: false,
        low: false,
        queue_max: None,
        queue_stall: None,
        run_max: None,
        stall: None,
    }
}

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
    let mut cfg = rig.cfg();
    cfg.queue = false;
    let mut other = plant_other(&rig);
    let a = rig.agent_with(41, cfg);
    let admitted = admit(&a.h, &req("A"), &opts(), &|| None);
    assert!(admitted.is_ok(), "a step is never refused for memory");
    let said = a.said();
    let log = std::fs::read_to_string(rig.root().join("log-41.clef")).unwrap_or_default();
    let left: Vec<String> = std::fs::read_dir(rig.root().join("running"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    drop(admitted);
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
