//! Steps do not queue (decision 584 of 2026-12-17): every step starts at once, at normal priority, and no thread number is set for it. No
//! test reads the clock: a step is "started" when it has written its marker file, and every wait is `wait_until`'s bounded poll.
#![cfg(unix)]

use crate::procutil::*;

/// A holder that writes `<out>.started.<name>` as soon as it runs, then waits for the flag like [`HOLD`].
fn marked_hold<'a>(name: &'a str, flag: &'a str, out: &'a str, script: &'a str) -> Vec<&'a str> {
    vec![name, "--", "sh", "-c", script, flag, out, name]
}

/// How many steps have written their marker (the world's folder, beside the flag).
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
fn three_steps_overlap() {
    let w = World::new();
    let (flag, out) = (w.flag(), w.path("out"));
    let (flag, out) = (flag.to_str().unwrap(), out.to_str().unwrap());
    let sc = script();
    let mut g: Vec<_> = ["A", "B", "C"]
        .map(|n| run(&w, &marked_hold(n, flag, out, &sc)))
        .into();
    wait_until("all three started", || started(&w) == 3);
    assert_eq!(w.running(), 3);
    w.release();
    for x in &mut g {
        assert!(x.finish().success());
    }
}

#[test]
fn a_stalled_step_is_ended() {
    let w = World::new();
    let (code, _o, e) = run_out(
        &w,
        &["--stall", "2", "H", "--", "sh", "-c", "sleep 60"],
        &[],
    );
    assert_eq!(code, 81, "{e}");
    assert!(e.contains("hung: no output, CPU or I/O for 2 s"), "{e}");
}

#[test]
fn the_lines_say_no_queue_and_the_status_file_keeps_its_events() {
    let w = World::new();
    let status = w.path("status.jsonl");
    let (code, _o, e) = run_out(
        &w,
        &["S", "--", "sh", "-c", "exit 0"],
        &[("DEVKIT_RUN_STATUS_FILE", status.to_str().unwrap())],
    );
    assert_eq!(code, 0, "{e}");
    assert!(e.contains("S starts at once (no queue)"), "{e}");
    assert!(
        !e.contains("waited") && !e.contains("holds the lock"),
        "{e}"
    );
    let text = w.read(&status);
    let events: Vec<&str> = ["queued", "admitted", "done"]
        .into_iter()
        .filter(|k| text.contains(&format!("\"event\":\"{k}\"")))
        .collect();
    assert_eq!(events, ["queued", "admitted", "done"], "{text}");
}

#[test]
fn a_step_is_given_no_thread_or_job_number_and_the_caller_keeps_its_own() {
    let w = World::new();
    let probe = [
        "J",
        "--",
        "sh",
        "-c",
        "echo jobs=${CARGO_BUILD_JOBS-unset} nextest=${NEXTEST_TEST_THREADS-unset} rust=${RUST_TEST_THREADS-unset}",
    ];
    {
        let (code, o, e) = run_out(
            &w,
            &probe,
            &[
                ("CARGO_BUILD_JOBS", UNSET),
                ("NEXTEST_TEST_THREADS", UNSET),
                ("RUST_TEST_THREADS", UNSET),
            ],
        );
        assert_eq!(code, 0, "{e}");
        assert!(o.contains("jobs=unset nextest=unset rust=unset"), "{o}");
    }
    // The caller's own variable still reaches the command (ER-47).
    let (code, o, e) = run_out(
        &w,
        &probe,
        &[
            ("CARGO_BUILD_JOBS", "7"),
            ("NEXTEST_TEST_THREADS", UNSET),
            ("RUST_TEST_THREADS", UNSET),
        ],
    );
    assert_eq!(code, 0, "{e}");
    assert!(o.contains("jobs=7 nextest=unset rust=unset"), "{o}");
}

#[test]
fn the_end_file_tells_a_caller_how_the_run_ended_without_any_queue_line() {
    use paddock_run::capture::read_end_of;
    let w = World::new();
    let end = w.path("end.json");
    let envs = [("DEVKIT_RUN_END_FILE", end.to_str().unwrap())];
    let (code, _o, e) = run_out(
        &w,
        &["--stall", "2", "H", "--", "sh", "-c", "sleep 60"],
        &envs,
    );
    assert_eq!(code, 81, "{e}");
    assert!(!e.contains("timing queued"), "no queue line to read: {e}");
    let r = read_end_of(&end).expect("the end record");
    assert!(r.hung && r.exit == 81, "{r:?}");
    let (code, _o, e) = run_out(&w, &["R", "--", "sh", "-c", "exit 3"], &envs);
    assert_eq!(code, 3, "{e}");
    let r = read_end_of(&end).expect("the end record of the second run");
    assert!(!r.hung && r.exit == 3, "{r:?}");
}
