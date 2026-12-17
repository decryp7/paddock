//! Steps do not queue (user decision 584, 2026-12-17; `paddock_throttle::config::QUEUE_DEFAULT`): every step starts at once, at nice 10,
//! with the fixed thread numbers. The controls run the same steps with `THROTTLE_QUEUE=1`, the old behaviour. No test reads the clock:
//! a step is "started" when it has written its marker file, and every wait is `wait_until`'s bounded poll.
#![cfg(unix)]

use crate::procutil::*;

/// The niceness of the shell itself, and of a shell it starts (`ps`, as `nice` prints nothing useful on macOS).
const NICE: &str = "ps -o ni= -p $$";
const NICE_TWICE: &str = "ps -o ni= -p $$; sh -c 'ps -o ni= -p $$'";
const OFF: [(&str, &str); 1] = [("THROTTLE_QUEUE", "0")];
const ON: [(&str, &str); 1] = [("THROTTLE_QUEUE", "1")];

/// A holder that writes `<out>.started.<name>` as soon as it runs, then waits for the flag like [`HOLD`].
fn marked_hold<'a>(name: &'a str, flag: &'a str, out: &'a str, script: &'a str) -> Vec<&'a str> {
    vec!["run", "--no-gate", name, "--", "sh", "-c", script, flag, out, name]
}

/// How many steps have written their marker (the world's folder, beside the flag; `World::count` reads the lock folder).
fn started(w: &World) -> usize {
    std::fs::read_dir(w.dir.path())
        .map(|r| {
            r.filter_map(Result::ok)
                .filter(|e| e.file_name().to_string_lossy().starts_with("out.started."))
                .count()
        })
        .unwrap_or(0)
}

fn script() -> String {
    format!(r#"touch "$1.started.$2"; {HOLD}"#)
}

#[test]
fn three_steps_overlap_when_the_queue_is_off() {
    let w = World::new();
    let (flag, out) = (w.flag(), w.path("out"));
    let (flag, out) = (flag.to_str().unwrap(), out.to_str().unwrap());
    let sc = script();
    let mut g: Vec<_> = ["A", "B", "C"].map(|n| heavy_env(&w, &marked_hold(n, flag, out, &sc), &OFF)).into();
    wait_until("all three started", || started(&w) == 3);
    assert!(!w.locked(), "no slot is held");
    assert_eq!(w.count("pitcrew-heavy.ticket."), 0, "no ticket is made");
    w.release();
    for x in &mut g {
        assert!(x.finish().success());
    }
}

#[test]
fn with_the_queue_set_back_a_third_step_waits_as_before() {
    let w = World::new();
    let (flag, out) = (w.flag(), w.path("out"));
    let (flag, out) = (flag.to_str().unwrap(), out.to_str().unwrap());
    let sc = script();
    let mut a = heavy_env(&w, &marked_hold("A", flag, out, &sc), &ON);
    wait_until("A started", || started(&w) == 1);
    let mut b = heavy_env(&w, &marked_hold("B", flag, out, &sc), &ON);
    wait_until("B queued", || w.count("pitcrew-heavy.ticket.") >= 1);
    let mut c = heavy_env(&w, &marked_hold("C", flag, out, &sc), &ON);
    wait_until("C queued", || w.count("pitcrew-heavy.ticket.") >= 2);
    assert_eq!(started(&w), 1, "B and C wait while A holds the slot");
    w.release();
    for x in [&mut a, &mut b, &mut c] {
        assert!(x.finish().success());
    }
}

#[test]
fn a_step_and_its_children_run_at_nice_10_when_the_queue_is_off() {
    let w = World::new();
    let (code, o, e) = heavy_out(&w, &["run", "--no-gate", "N", "--", "sh", "-c", NICE_TWICE], &OFF);
    assert_eq!(code, 0, "{e}");
    assert_eq!(
        o.lines().map(str::trim).collect::<Vec<_>>(),
        ["10", "10"],
        "the step and a child it started: {o}"
    );
}

#[test]
fn low_is_really_nice_10_on_unix_with_the_queue_too() {
    let w = World::new();
    let (code, o, e) = heavy_out(&w, &["run", "--no-gate", "--low", "N", "--", "sh", "-c", NICE], &ON);
    assert_eq!(code, 0, "{e}");
    assert_eq!(o.trim(), "10");
}

#[test]
fn a_stalled_step_is_still_ended_when_the_queue_is_off() {
    let w = World::new();
    let (code, _o, e) = heavy_out(&w, &["run", "--no-gate", "--stall", "2", "H", "--", "sh", "-c", "sleep 60"], &OFF);
    assert_eq!(code, 81, "{e}");
    assert!(e.contains("hung: no output and no CPU for 2 s"), "{e}");
}

#[test]
fn the_lines_say_no_queue_and_the_status_file_keeps_its_events() {
    let w = World::new();
    let status = w.path("status.jsonl");
    let (code, _o, e) = heavy_out(
        &w,
        &["run", "--no-gate", "S", "--", "sh", "-c", "exit 0"],
        &[("THROTTLE_QUEUE", "0"), ("THROTTLE_STATUS_FILE", status.to_str().unwrap())],
    );
    assert_eq!(code, 0, "{e}");
    assert!(e.contains("S starts at once (no queue)"), "{e}");
    assert!(!e.contains("waited") && !e.contains("holds the lock"), "{e}");
    let text = w.read(&status);
    let events: Vec<&str> = ["queued", "admitted", "done"]
        .into_iter()
        .filter(|k| text.contains(&format!("\"event\":\"{k}\"")))
        .collect();
    assert_eq!(events, ["queued", "admitted", "done"], "{text}");
}

#[test]
fn the_step_gets_the_fixed_threads_of_its_cores_when_the_queue_is_off() {
    let w = World::new();
    let probe = [
        "run",
        "--no-gate",
        "J",
        "--",
        "sh",
        "-c",
        "echo jobs=${CARGO_BUILD_JOBS-unset} nextest=${NEXTEST_TEST_THREADS-unset} rust=${RUST_TEST_THREADS-unset}",
    ];
    for (cpus, want) in [
        ("4", "jobs=2 nextest=2 rust=2"),
        ("14", "jobs=2 nextest=7 rust=7"),
        ("64", "jobs=2 nextest=32 rust=32"),
    ] {
        let (code, o, e) = heavy_out(
            &w,
            &probe,
            &[
                ("THROTTLE_QUEUE", "0"),
                ("CARGO_BUILD_JOBS", UNSET),
                ("NEXTEST_TEST_THREADS", UNSET),
                ("RUST_TEST_THREADS", UNSET),
                ("THROTTLE_CPUS", cpus),
            ],
        );
        assert_eq!(code, 0, "{e}");
        assert!(o.contains(want), "{cpus} cores: {o}");
    }
}

#[test]
fn the_end_file_tells_a_caller_how_the_run_ended_without_any_queue_line() {
    use paddock_throttle::capture::read_end_of;
    let w = World::new();
    let end = w.path("end.json");
    let envs = [("THROTTLE_QUEUE", "0"), ("THROTTLE_END_FILE", end.to_str().unwrap())];
    let (code, _o, e) = heavy_out(&w, &["run", "--no-gate", "--stall", "2", "H", "--", "sh", "-c", "sleep 60"], &envs);
    assert_eq!(code, 81, "{e}");
    assert!(!e.contains("timing queued"), "no queue line to read: {e}");
    let r = read_end_of(&end).expect("the end record");
    assert!(r.hung && r.exit == 81, "{r:?}");
    let (code, _o, e) = heavy_out(&w, &["run", "--no-gate", "R", "--", "sh", "-c", "exit 3"], &envs);
    assert_eq!(code, 3, "{e}");
    let r = read_end_of(&end).expect("the end record of the second run");
    assert!(!r.hung && r.exit == 3, "{r:?}");
}
