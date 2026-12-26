//! The short wait with real programs: who shares a folder starts one after the other, and work that goes first starts first. "Full" is a
//! limit that no machine meets, so nothing here depends on what the machine does.
#![cfg(unix)]

use crate::procutil::*;
use paddock_run::room::{Files, Front, Line};
use std::time::{Duration, SystemTime};

/// What a machine never has free.
const FULL: (&str, &str) = ("DEVKIT_RUN_WAIT_MEMORY_GB", "4096");
/// Limits that every machine meets.
const ROOM: [(&str, &str); 3] = [
    ("DEVKIT_RUN_ROOM", UNSET),
    ("DEVKIT_RUN_WAIT_IDLE", "0"),
    ("DEVKIT_RUN_WAIT_MEMORY_GB", "0"),
];

/// A world with a program that has the name of a test runner: it makes the file `at.<name>`, keeps its words, and works until the world is
/// released. The program is written here and never again: a run that starts it while it is written gets an empty script, which ends well and
/// has done nothing.
fn world() -> (World, String) {
    let w = World::new();
    let tool = w.path("vitest");
    let script = format!(
        "#!/bin/sh\nname=$1; [ $# -gt 3 ] && name=$2\necho \"$DEVKIT_RUN_ROOM $*\" > \"${{0%/*}}/at.$name\"\n{}\n",
        crate::wait_flag_loop!("${0%/*}/flag", "${0%/*}")
    );
    std::fs::write(&tool, script).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&tool, mode).unwrap();
    let tool = tool.to_str().unwrap().into();
    (w, tool)
}

/// When the runner `name` started; `None`: not yet.
fn started(w: &World, name: &str) -> Option<SystemTime> {
    std::fs::metadata(w.path(&format!("at.{name}")))
        .and_then(|m| m.modified())
        .ok()
}

fn start(w: &World, tool: &str, name: &str, env: &[(&str, &str)]) -> Guard {
    run_env(w, &["--name", name, "--", tool, name, "b", "c"], env)
}

/// Waits until the command of each of these runs has made its file. A run that ended before that fails the test at once, with what it said.
fn wait_until_started(w: &World, runs: &mut [(&str, Guard)]) {
    wait_until("all runs have started their commands", || {
        let mut all = true;
        for (name, run) in &mut *runs {
            let ended = run.child.ended();
            if started(w, name).is_some() {
                continue;
            }
            all = false;
            if let Some(status) = ended {
                panic!(
                    "{name} ended ({status}) before its command made its file. It said: {}",
                    run.said()
                );
            }
        }
        all
    });
}

#[test]
fn three_that_start_together_start_one_after_the_other() {
    let (w, tool) = world();
    // The long look, which a step that waited takes, is kept short: else it alone holds the starts apart and nothing shows the place kept.
    let env = [
        &ROOM[..],
        &[
            ("DEVKIT_RUN_WAIT_APART", "2"),
            ("DEVKIT_RUN_WAIT_LOOK", "0.2"),
        ],
    ]
    .concat();
    let before = std::time::SystemTime::now();
    let mut all = ["A", "B", "C"].map(|n| (n, start(&w, &tool, n, &env)));
    wait_until_started(&w, &mut all);
    let mut at = all.each_ref().map(|(n, _)| started(&w, n).unwrap());
    w.release();
    for (_, g) in &mut all {
        assert!(g.finish().success());
    }
    at.sort();
    // The place is kept for two seconds before the next may start. Counted from before any of them started, so that a slow start makes the
    // gaps longer and never shorter; a tenth is left for the coarseness of a file's time.
    for (after_others, started) in at.iter().enumerate().skip(1) {
        // clock: data — a lower bound from before any start: load lengthens it
        let since = started.duration_since(before).unwrap();
        // clock: data — a lower bound from before any start: load lengthens it
        let at_least = Duration::from_millis(1900) * u32::try_from(after_others).unwrap();
        assert!(
            since >= at_least,
            "{since:?} for the start after {after_others}: {at:?}"
        );
    }
}

#[test]
fn work_that_goes_first_starts_before_those_who_wait() {
    let (w, tool) = world();
    std::fs::create_dir_all(w.root()).unwrap();
    let line = Files::of(&w.root());
    let Front::Mine(Some(front)) = line.front() else {
        panic!("nobody else is here");
    };
    // The long look, which a step that waited takes, is kept short: else it alone holds the starts apart and nothing shows the place kept.
    let env = [
        &ROOM[..],
        &[
            ("DEVKIT_RUN_WAIT_APART", "2"),
            ("DEVKIT_RUN_WAIT_LOOK", "0.2"),
        ],
    ]
    .concat();
    let first = [&env[..], &[("DEVKIT_RUN_FIRST", "1")]].concat();
    let mut all = vec![
        ("A", start(&w, &tool, "A", &env)),
        ("B", start(&w, &tool, "B", &env)),
    ];
    // Both wait before the third one comes.
    let log = |n: &str| {
        w.path(&format!("dev-targets/runs/{n}"))
            .try_exists()
            .unwrap()
    };
    wait_until("both are there", || log("A") && log("B"));
    all.push(("L", start(&w, &tool, "L", &first)));
    wait_until("the third one waits too", || line.first_waits());
    drop(front);
    wait_until_started(&w, &mut all);
    let at = |n: &str| started(&w, n).unwrap();
    let (a, b, l) = (at("A"), at("B"), at("L"));
    w.release();
    for (_, g) in &mut all {
        assert!(g.finish().success());
    }
    assert!(l < a && l < b, "{l:?} is after {a:?} or {b:?}");
}

/// The longest wait ends in a start with one thread, never in a refusal; what the caller says goes before the machine's settings.
#[test]
fn a_full_machine_ends_in_a_start_and_the_options_say_otherwise() {
    let full = [("DEVKIT_RUN_ROOM", UNSET), FULL];
    let run = |options: &[&str], env: &[(&str, &str)]| {
        let (w, tool) = world();
        w.release();
        let line = [options, &["--name", "A", "--", &tool, "A", "b", "c"]].concat();
        let (code, _, e) = run_out(&w, &line, env);
        assert_eq!(code, 0, "{e}");
        (std::fs::read_to_string(w.path("at.A")).unwrap(), e)
    };
    let (given, said) = run(&["--max-wait", "1"], &full);
    assert_eq!(given, "1 --maxWorkers=1 A b c\n");
    assert!(said.contains("::warning::run: A no room after"), "{said}");
    assert!(said.contains("GB of memory is free"), "{said}");
    let (given, said) = run(&["--no-wait"], &full);
    assert_eq!(given, "1 A b c\n", "nothing below it waits either");
    assert!(!said.contains("room"), "{said}");
    let (given, _) = run(&["--no-wait", "--threads", "3"], &full);
    assert_eq!(given, "1 --maxWorkers=3 A b c\n");
    let off = [&full[..], &[("DEVKIT_RUN_WAIT_MAX", "0")]].concat();
    assert_eq!(run(&[], &off).0, "1 A b c\n");
    // Below a run that has waited nobody waits.
    assert_eq!(run(&[], &[FULL]).0, "1 A b c\n");
}

#[test]
fn a_look_says_yes_or_no() {
    let w = World::new();
    let look = |env: &[(&str, &str)]| {
        let (code, o, e) = run_out(&w, &["--look"], env);
        (code, o, e)
    };
    let (code, said, e) = look(&ROOM);
    assert_eq!(code, 0, "{said} {e}");
    assert!(said.starts_with("yes: processor idle "), "{said}");
    let (code, said, e) = look(&[FULL]);
    assert_eq!(code, 1, "{said} {e}");
    assert!(said.starts_with("no: only "), "{said}");
}

/// The memory that a good run of a step used is kept: the next one needs it, in the place of the machine's number.
#[test]
fn what_a_step_used_is_known_the_next_time() {
    let (w, tool) = world();
    let env = [
        ("CI", UNSET),
        ("DEVKIT_RECORD", "1"),
        ("DEVKIT_RUN_ROW", "A"),
    ];
    let env = [&ROOM[..], &env].concat();
    let mut a = start(&w, &tool, "A", &env);
    // A program is written down at the second look at it.
    wait_until("the launcher has looked at the program", || {
        crate::capture::below(&w.path("dev-targets"))
            .iter()
            .any(|(p, text)| {
                let name = p.file_name().unwrap().to_string_lossy();
                // The step's own first line names the command too, before any look.
                name.starts_with("programs-") && text.contains("program.start")
            })
    });
    w.release();
    assert!(a.finish().success());
    let kept = paddock_run::history::History::of_memory(&w.root())
        .highest("A")
        .unwrap();
    assert!(kept > Some(0), "{kept:?}, and the run said: {}", a.said());
}

/// A step that waited too long gets one thread; one whose command takes no number runs as typed, and its record says so.
#[test]
fn a_late_step_without_a_thread_count_is_in_the_record() {
    let (w, vitest) = world();
    w.release();
    let tool = w.path("npm");
    std::fs::rename(vitest, &tool).unwrap();
    let env = [("DEVKIT_RUN_ROOM", UNSET), FULL, ("DEVKIT_RECORD", "1")];
    let (code, _, e) = run_out(
        &w,
        &[
            "--max-wait",
            "1",
            "--name",
            "A",
            "--",
            tool.to_str().unwrap(),
            "test",
        ],
        &env,
    );
    assert_eq!(code, 0, "{e}");
    assert!(e.contains("threads unchanged"), "{e}");
    let mut left = vec![w.path("dev-targets/runs/A")];
    let mut record = String::new();
    while let Some(dir) = left.pop() {
        for path in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
            if paddock_testkit::path::is_dir(&path) {
                left.push(path);
            } else if path.extension().is_some_and(|x| x == "clef") {
                record.push_str(&std::fs::read_to_string(path).unwrap());
            }
        }
    }
    assert!(
        record.contains(r#""Service":"room-threads""#)
            && record.contains(r#""Answer":"unchanged""#),
        "{record}"
    );
}
