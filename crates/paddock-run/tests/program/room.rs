//! The short wait with real programs. "Full" and "room" are limits that every machine meets, so nothing here depends on what the machine does.
#![cfg(unix)]

use crate::procutil::*;

/// By this limit every machine is full.
const FULL: (&str, &str) = ("DEVKIT_RUN_WAIT_IDLE", "101");

/// A world with a program that has the name of a test runner: it keeps its words in the file `at.<name>` and ends.
fn world() -> (World, String) {
    let w = World::new();
    let tool = w.path("vitest");
    let script = "#!/bin/sh\nname=$1; [ $# -gt 3 ] && name=$2\necho \"$DEVKIT_RUN_ROOM $*\" > \"${0%/*}/at.$name\"\n";
    paddock_testkit::exe::write_program(&tool, script).unwrap();
    let tool = tool.to_str().unwrap().into();
    (w, tool)
}

/// The longest wait ends in a start with one thread, never in a refusal; what the caller says goes before the machine's settings.
#[test]
fn a_full_machine_ends_in_a_start_and_the_options_say_otherwise() {
    let full = [("DEVKIT_RUN_ROOM", UNSET), FULL];
    let run = |options: &[&str], env: &[(&str, &str)]| {
        let (w, tool) = world();
        let line = [options, &["--name", "A", "--", &tool, "A", "b", "c"]].concat();
        let (code, _, e) = run_out(&w, &line, env);
        assert_eq!(code, 0, "{e}");
        (std::fs::read_to_string(w.path("at.A")).unwrap(), e)
    };
    let (given, said) = run(&["--max-wait", "1"], &full);
    assert_eq!(given, "1 --maxWorkers=1 A b c\n");
    assert!(said.contains("::warning::run: A no room after"), "{said}");
    assert!(said.contains("every processor is in use ("), "{said}");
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
    let (code, said, e) = look(&[("DEVKIT_RUN_WAIT_IDLE", "0")]);
    assert_eq!(code, 0, "{said} {e}");
    assert!(said.starts_with("yes: processor idle "), "{said}");
    assert!(said.contains(" GB"), "the free memory is shown: {said}");
    let (code, said, e) = look(&[FULL]);
    assert_eq!(code, 1, "{said} {e}");
    assert!(
        said.starts_with("no: every processor is in use ("),
        "{said}"
    );
}

/// A step that waited too long gets one thread; one whose command takes no number runs as typed, and its record says so.
#[test]
fn a_late_step_without_a_thread_count_is_in_the_record() {
    let (w, vitest) = world();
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
    let record: String = below(&w.path("dev-targets/runs/A"))
        .into_iter()
        .filter(|(path, _)| path.extension().is_some_and(|x| x == "clef"))
        .map(|(_, text)| text)
        .collect();
    assert!(
        record.contains(r#""Service":"room-threads""#)
            && record.contains(r#""Answer":"unchanged""#),
        "{record}"
    );
}
