//! The real binary with real processes (Unix: the commands are `sh`). All waits are bounded.
#![cfg(unix)]

use crate::procutil::*;
use paddock_proc::{ProcessId, ask};
use paddock_testkit::TestCommand;
use paddock_testkit_start::Recorded;
use std::fs;

#[test]
fn the_exit_code_is_passed_on_and_a_failure_is_explained_in_the_log() {
    let w = World::new();
    let log = w.path("run.clef");
    let (code, _o, e) = run_env_out(
        &w,
        &[
            "--log-file",
            log.to_str().unwrap(),
            "F",
            "--",
            "sh",
            "-c",
            "echo boom-line >&2; exit 3",
        ],
        &[("CI", "1")],
    );
    assert_eq!(code, 3);
    assert!(
        e.contains("boom-line"),
        "stderr still reaches the caller: {e}"
    );
    assert!(
        e.lines().filter(|l| l.starts_with("::error::")).count() == 1,
        "exactly one ::error:: line: {e}"
    );
    assert!(
        e.contains("::error::run ")
            && e.contains("exit 0x00000003")
            && e.contains("exit code 3")
            && e.contains("Next:"),
        "{e}"
    );
    let text = w.read(&log);
    let failed = text
        .lines()
        .find(|l| l.contains("the command failed"))
        .expect("failure line");
    assert!(
        failed.contains("\"ExitCode\":3")
            && failed.contains("boom-line")
            && failed.contains("\"@l\":\"Error\""),
        "{failed}"
    );
    assert!(
        failed.contains("sh -c"),
        "the exact (masked) command is logged: {failed}"
    );
}

fn run_env_out(w: &World, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
    run_out(w, args, env)
}

#[test]
fn a_command_killed_by_a_signal_is_named() {
    let w = World::new();
    let log = w.path("run.clef");
    let (code, _o, _e) = run_out(
        &w,
        &[
            "--log-file",
            log.to_str().unwrap(),
            "K",
            "--",
            "sh",
            "-c",
            "kill -9 $$",
        ],
        &[],
    );
    assert_eq!(code, 137);
    assert!(w.read(&log).contains("killed by signal 9 (SIGKILL)"));
}

#[test]
fn a_missing_command_exits_127_and_says_so() {
    let w = World::new();
    let (code, _o, e) = run_out(&w, &["M", "--", "/no/such/program-xyz"], &[]);
    assert_eq!(code, 127);
    assert!(e.contains("cannot run"), "{e}");
}

#[test]
fn usage_errors_exit_64() {
    let w = World::new();
    assert_eq!(run_out(&w, &["X"], &[]).0, 64);
    assert_eq!(run_out(&w, &["bogus"], &[]).0, 64);
    assert_eq!(run_out(&w, &["--wat", "X", "--", "true"], &[]).0, 64);
}

#[test]
fn the_home_guard_refuses_a_build_folder_inside_home() {
    let w = World::new();
    let home = w.path("home");
    fs::create_dir_all(&home).unwrap();
    let inside = home.join("target");
    let (code, _, e) = run_out(
        &w,
        &[
            "G",
            "--",
            "sh",
            "-c",
            "echo ran >> \"$0\"",
            w.path("out").to_str().unwrap(),
        ],
        &[("CARGO_TARGET_DIR", inside.to_str().unwrap())],
    );
    assert_eq!(code, 78, "{e}");
    assert!(e.contains("inside your home folder") && w.out().is_empty());
    let (code, _, _) = run_out(
        &w,
        &[
            "G",
            "--",
            "sh",
            "-c",
            "echo ran >> \"$0\"",
            w.path("out").to_str().unwrap(),
        ],
        &[
            ("CARGO_TARGET_DIR", inside.to_str().unwrap()),
            ("DEVKIT_RUN_ALLOW_HOME_TARGET", "1"),
        ],
    );
    assert_eq!(code, 0);
    let elsewhere = w.path("elsewhere");
    let (code, _, _) = run_out(
        &w,
        &[
            "G",
            "--",
            "true",
            "--target-dir",
            elsewhere.to_str().unwrap(),
        ],
        &[],
    );
    assert_eq!(code, 0);
    let (code, _, _) = run_out(
        &w,
        &[
            "G",
            "--",
            "true",
            &format!("--target-dir={}", inside.display()),
        ],
        &[],
    );
    assert_eq!(code, 78);
}

#[test]
fn sigterm_ends_the_command_and_everything_it_started() {
    let w = World::new();
    let pidfile = w.path("child.pid");
    let script = format!("sleep 60 & echo $! > {}; wait", pidfile.display());
    let mut g = run(&w, &["T", "--", "sh", "-c", &script]);
    wait_until("grandchild started", || {
        w.read(&pidfile).trim().parse::<u32>().is_ok()
    });
    let grandchild: u32 = w.read(&pidfile).trim().parse().unwrap();
    // conformance: recorded-pid — the shell waits on the sleep and `run` holds the shell until the SIGTERM below
    let gc = ProcessId::of(grandchild).expect("grandchild runs");
    assert!(ask(ProcessId::of(g.pid()).expect("it runs")));
    assert_eq!(g.finish().code(), Some(143));
    wait_until("the grandchild to end", || gc.has_ended());
}

// ---- review fixes -------------------------------------------------------------------------------------------------------

/// Ends a process this test started by identity (rule 53), if it still runs. Its identity was taken from its pid file
/// (`paddock_testkit_start::recorded`), so a pid handed on after it ended is never ended here (ER-14).
fn end_by_identity(bg: Recorded) {
    if let Some(id) = bg.running() {
        let _ = paddock_proc::end(id);
    }
}

/// What the pid file `f` names, read as soon as it is complete: `Ended` once the background process has ended.
fn pid_from(f: &std::path::Path) -> Recorded {
    paddock_testkit_start::recorded::read_pid_file(f, "the background process")
}

/// A person who pressed Ctrl-C is told what the run still waits for, and a second press ends that wait.
#[test]
fn a_stop_that_waits_says_for_what_and_a_second_one_ends_it() {
    use std::io::BufRead as _;
    let w = World::new();
    let pidfile = w.path("deaf.pid");
    // The command ends on the signal; its helper does not hear it, and writes its number only once that is so.
    let script = format!(
        r#"sh -c 'trap "" TERM; echo $$ > {}; exec sleep 60' & wait"#,
        pidfile.display()
    );
    let mut g = run(&w, &["S", "--", "sh", "-c", &script]);
    let helper = pid_from(&pidfile).expect_running("the helper");
    let err = g.child.stderr.take().expect("piped");
    let (send, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(err).lines().map_while(Result::ok) {
            let _ = send.send(line);
        }
    });
    let said = |what: &str| {
        let mut before = Vec::new();
        loop {
            let line = lines
                .recv_timeout(HANG_GUARD)
                .unwrap_or_else(|why| panic!("{what:?} was never said ({why}): {before:#?}"));
            if line.contains(what) {
                return line;
            }
            before.push(line);
        }
    };
    let id = ProcessId::of(g.pid()).expect("it runs");
    assert!(ask(id));
    let waiting = said("launcher: waiting for ");
    assert!(
        waiting.contains("sleep (") && waiting.contains("Stop again"),
        "{waiting}"
    );
    assert!(ask(id));
    said("stopped again");
    assert_eq!(g.finish().code(), Some(143));
    let gone = std::panic::catch_unwind(|| wait_until("the helper to end", || helper.has_ended()));
    let _ = paddock_proc::end(helper);
    assert!(gone.is_ok(), "the helper still runs");
}

/// Runs `args` around a command that tidies up when it is asked to stop, and takes until the test lets it: what `signals` sends in that
/// time must not count as the second stop, which only counts once it has been said how to ask for one.
fn a_clean_up_is_left_its_time(args: &[&str], signals: usize) {
    use std::io::BufRead as _;
    let w = World::new();
    let (ready, started, go, done) = (
        w.path("ready.pid"),
        w.path("started"),
        w.path("go"),
        w.path("done"),
    );
    let script = format!(
        r#"trap 'echo 1 > {started}; while [ ! -e {go} ]; do sleep 0.1; done; echo 1 > {done}; exit 0' TERM
sleep 600 & echo $! > {ready}; wait"#,
        started = started.display(),
        go = go.display(),
        done = done.display(),
        ready = ready.display()
    );
    let mut all = args.to_vec();
    all.extend(["sh", "-c", &script]);
    let mut g = run(&w, &all);
    pid_from(&ready).expect_running("the command's helper");
    let err = g.child.stderr.take().expect("piped");
    let (send, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(err).lines().map_while(Result::ok) {
            let _ = send.send(line);
        }
    });
    let id = ProcessId::of(g.pid()).expect("it runs");
    assert!(ask(id));
    wait_until("the clean-up to start", || started.try_exists().unwrap());
    for _ in 1..signals {
        assert!(ask(id));
    }
    let mut before = Vec::new();
    loop {
        let line = lines.recv_timeout(HANG_GUARD).unwrap_or_else(|why| {
            panic!("the wait for the clean-up was never said ({why}): {before:#?}")
        });
        if line.contains("launcher: waiting for ") {
            break;
        }
        before.push(line);
    }
    assert!(
        !before.iter().any(|l| l.contains("stopped again")),
        "{before:#?}"
    );
    fs::write(&go, "").unwrap();
    assert_eq!(g.finish().code(), Some(143));
    assert!(done.try_exists().unwrap(), "the clean-up was cut off");
}

/// A parent that passes on a signal the terminal has also sent makes two of one stop.
#[test]
fn two_signals_of_one_stop_leave_the_clean_up_its_time() {
    a_clean_up_is_left_its_time(&["S", "--"], 2);
}

/// Each launcher passes the signal to everything below it, so one signal reaches the inner ones more than once.
#[test]
fn one_signal_to_nested_runs_leaves_the_clean_up_its_time() {
    a_clean_up_is_left_its_time(&["S", "--", BIN, "T", "--", BIN, "U", "--"], 1);
}

#[test]
fn a_background_process_holding_stderr_does_not_hold_the_run() {
    let w = World::new();
    let pidfile = w.path("bg.pid");
    let script = format!(
        "sleep 600 >/dev/null & echo $! > {}; echo hi >&2",
        pidfile.display()
    );
    let (code, _, e) = run_out(&w, &["B", "--", "sh", "-c", &script], &[]);
    let bg = pid_from(&pidfile);
    assert_eq!(code, 0, "{e}");
    // It holds the command's errors open for far longer than any run here: a run that waited for it would not have come back before it.
    assert!(
        bg.running().is_some(),
        "run waited for a background process's stderr"
    );
    assert!(e.contains("hi"));
    end_by_identity(bg);
}

#[test]
fn sigterm_while_a_helper_still_prints_stops_the_run_at_once() {
    let w = World::new();
    let pidfile = w.path("bg.pid");
    let shell = w.path("sh.pid");
    // The command is over at once; its helper prints on, so the output is waited for (10 s at most) until the stop ends that.
    let script = format!(
        "echo $$ > {}; (n=0; while [ $n -lt 1000 ]; do n=$((n+1)); echo on; sleep 0.1; done) & echo $! > {}",
        shell.display(),
        pidfile.display()
    );
    let mut g = run(&w, &["D", "--", "sh", "-c", &script]);
    let bg = pid_from(&pidfile);
    let shell = pid_from(&shell);
    wait_until("the command's own end", || shell.has_ended());
    assert!(ask(ProcessId::of(g.pid()).expect("it runs")));
    let st = g.finish();
    assert_eq!(
        st.code(),
        Some(143),
        "SIGTERM during the drain must give 143, not 0"
    );
    end_by_identity(bg);
}

#[test]
fn the_stderr_tail_in_the_log_is_masked() {
    let w = World::new();
    let log = w.path("tail.clef");
    let (code, _, _) = run_out(
        &w,
        &[
            "--log-file",
            log.to_str().unwrap(),
            "M",
            "--",
            "sh",
            "-c",
            "echo token=SUPERSECRET42 >&2; echo 'npm //reg/:_authToken abc123tok' >&2; exit 4",
        ],
        &[],
    );
    assert_eq!(code, 4);
    let text = w.read(&log);
    assert!(
        text.contains("the command failed") && text.contains("token=***"),
        "{text}"
    );
    assert!(
        !text.contains("SUPERSECRET42") && !text.contains("abc123tok"),
        "{text}"
    );
}

#[test]
fn the_run_id_is_reused_and_passed_on() {
    let w = World::new();
    let log = w.path("id.clef");
    let seen = w.path("seen");
    let script = format!("echo \"$DEVKIT_RUN_ID\" > {}", seen.display());
    let (code, _, _) = run_out(
        &w,
        &[
            "--log-file",
            log.to_str().unwrap(),
            "I",
            "--",
            "sh",
            "-c",
            &script,
        ],
        &[("DEVKIT_RUN_ID", "run-from-the-caller")],
    );
    assert_eq!(code, 0);
    assert_eq!(w.read(&seen).trim(), "run-from-the-caller");
    let said = w.read(&log);
    let others: Vec<&str> = said
        .lines()
        .filter(|l| !l.contains("\"SessionId\":\"run-from-the-caller\""))
        .collect();
    assert!(
        others.is_empty(),
        "lines without the caller's run id: {others:#?}"
    );
    // without one, `run` makes its own and passes that on
    let (code, _, _) = run_out(&w, &["I", "--", "sh", "-c", &script], &[]);
    assert_eq!(code, 0);
    assert!(w.read(&seen).trim().contains('-'));
}

#[test]
fn failures_of_its_own_get_one_annotation_in_ci_with_version_os_and_hex_code() {
    let w = World::new();
    let (code, _, e) = run_out(&w, &["X"], &[("CI", "1")]);
    assert_eq!(code, 64);
    let lines: Vec<&str> = e.lines().filter(|l| l.starts_with("::error::")).collect();
    assert_eq!(lines.len(), 1, "{e}");
    assert!(
        lines[0].contains(env!("CARGO_PKG_VERSION"))
            && lines[0].contains(std::env::consts::OS)
            && lines[0].contains("exit 0x00000040")
            && lines[0].contains("Next:"),
        "{}",
        lines[0]
    );
    let inside = w.path("home").join("t");
    let (code, _, e) = run_out(
        &w,
        &["G", "--", "true"],
        &[("CI", "1"), ("CARGO_TARGET_DIR", inside.to_str().unwrap())],
    );
    assert_eq!(code, 78);
    assert!(
        e.lines().filter(|l| l.starts_with("::error::")).count() == 1
            && e.contains("exit 0x0000004E"),
        "{e}"
    );
    // outside CI: a plain line, no annotation
    let (_, _, e) = run_out(&w, &["X"], &[]);
    assert!(
        !e.contains("::error::") && e.contains("exit 0x00000040"),
        "{e}"
    );
}

#[test]
fn the_home_guard_also_reads_cargo_build_target_dir_and_cargo_config() {
    let w = World::new();
    let home = w.path("home");
    fs::create_dir_all(&home).unwrap();
    let inside = home.join("viaenv");
    let (code, _, e) = run_out(
        &w,
        &["G", "--", "true"],
        &[("CARGO_BUILD_TARGET_DIR", inside.to_str().unwrap())],
    );
    assert_eq!(code, 78, "{e}");
    // a project with .cargo/config.toml naming a target dir inside home (relative to the project)
    let proj = home.join("proj");
    fs::create_dir_all(proj.join(".cargo")).unwrap();
    fs::write(
        proj.join(".cargo/config.toml"),
        "[build]\ntarget-dir = \"build-out\"\n",
    )
    .unwrap();
    let (code, _, e) = run_out_in(&w, Some(proj.as_path()), &["G", "--", "true"], &[]);
    assert_eq!(code, 78, "{e}");
    // the same config pointing outside home is fine
    let outside = w.path("outside");
    fs::write(
        proj.join(".cargo/config.toml"),
        format!("[build]\ntarget-dir = \"{}\"\n", outside.display()),
    )
    .unwrap();
    let (code, _, e) = run_out_in(&w, Some(proj.as_path()), &["G", "--", "true"], &[]);
    assert_eq!(code, 0, "{e}");
}

/// Whether a build folder is configured can't be read: the command is not started, and the way out is named.
#[test]
fn the_home_guard_refuses_when_it_cannot_tell() {
    let w = World::new();
    let proj = w.path("proj");
    fs::create_dir_all(proj.join(".cargo/config.toml")).unwrap();
    let ask = |env: &[(&str, &str)]| {
        let out = w.path("out");
        let args = [
            "G",
            "--",
            "sh",
            "-c",
            "echo ran >> \"$0\"",
            out.to_str().unwrap(),
        ];
        run_out_in(&w, Some(proj.as_path()), &args, env)
    };
    let (code, _, e) = ask(&[]);
    assert_eq!(code, 78, "{e}");
    assert!(
        e.contains("is not known") && e.contains("DEVKIT_RUN_ALLOW_HOME_TARGET=1"),
        "{e}"
    );
    assert!(w.out().is_empty());
    let (code, _, e) = ask(&[("DEVKIT_RUN_ALLOW_HOME_TARGET", "1")]);
    assert_eq!(code, 0, "{e}");
}

/// `run` of `cat; echo eof-seen` with the caller's standard input an open pipe nobody writes to or closes.
fn run_with_open_stdin(
    w: &World,
    env: &[(&str, &str)],
    limit: std::time::Duration,
) -> Option<(String, String)> {
    use std::io::Read;
    use std::process::Stdio;
    let mut c = TestCommand::new(BIN);
    base_env(&mut c, w);
    c.args(["S", "--", "sh", "-c", "cat; echo eof-seen"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        c.env(k, v);
    }
    let mut g = Guard {
        child: Held::start(c),
        label: "`run` with an open stdin".into(),
    };
    let ended = g.wait(limit)?;
    assert!(ended.success(), "it failed: {ended:?}");
    let (mut o, mut e) = (String::new(), String::new());
    g.child.stdout.take().map(|mut s| s.read_to_string(&mut o));
    g.child.stderr.take().map(|mut s| s.read_to_string(&mut e));
    Some((o, e))
}

#[test]
fn a_command_never_waits_on_the_standard_input_of_the_caller() {
    // The prompt policy (ER-47): the command reads end-of-file at once, though the caller holds the pipe open.
    let w = World::new();
    let (o, e) = run_with_open_stdin(&w, &[], HANG_GUARD).expect(
        "the command waited on the caller's standard input (a prompt would have hung the run)",
    );
    assert!(o.contains("eof-seen"), "{o} {e}");
}

#[test]
fn stdin_inherit_is_the_explicit_opt_in_and_the_probe_sees_an_open_pipe() {
    // Positive control: the same run with the opt-in does wait for the open pipe, so the test above could have failed.
    let w = World::new();
    let r = run_with_open_stdin(
        &w,
        &[("DEVKIT_RUN_STDIN", "inherit")],
        // clock: expires — a command that reads an input nobody closes
        std::time::Duration::from_secs(4),
    );
    assert!(
        r.is_none(),
        "with DEVKIT_RUN_STDIN=inherit the command should wait on the open pipe: {r:?}"
    );
}

#[test]
fn a_passing_row_is_recorded_in_the_history_and_a_failing_one_is_not() {
    let w = World::new();
    let hist = w.root().join(paddock_run::history::FILE);
    let (code, _o, e) = run_out(
        &w,
        &["R", "--", "sh", "-c", "exit 0"],
        &[("DEVKIT_RUN_ROW", "clippy apps/dyno")],
    );
    assert_eq!(code, 0, "{e}");
    let text = w.read(&hist);
    assert!(
        text.lines().count() == 1 && text.trim_end().ends_with("\tclippy apps/dyno"),
        "{text}, and the run said: {e}"
    );
    // A failure is not the row's usual time.
    let (code, _o, _e) = run_out(
        &w,
        &["R", "--", "sh", "-c", "exit 3"],
        &[("DEVKIT_RUN_ROW", "other row")],
    );
    assert_eq!(code, 3);
    assert!(!w.read(&hist).contains("other row"));
    // Control: without DEVKIT_RUN_ROW nothing is kept.
    let w2 = World::new();
    let (code, _o, _e) = run_out(&w2, &["R", "--", "sh", "-c", "exit 0"], &[]);
    assert_eq!(code, 0);
    assert!(
        !w2.root()
            .join(paddock_run::history::FILE)
            .try_exists()
            .unwrap()
    );
}

#[test]
fn a_silent_idle_command_is_ended_by_stall_and_the_line_names_its_class_limit_and_basis() {
    let w = World::new();
    let (code, _o, e) = run_out(
        &w,
        &["--stall", "2", "H", "--", "sh", "-c", "sleep 60"],
        &[],
    );
    assert_eq!(code, 81, "{e}");
    assert!(
        e.contains("hung: no output, CPU or I/O for 2 s (class other, default 1800 s, provisional"),
        "the line names the class, the limit and the basis: {e}"
    );
}

#[test]
fn stall_zero_turns_the_detector_off_and_the_command_runs_to_its_end() {
    let w = World::new();
    let (code, _o, e) = run_out(&w, &["--stall", "0", "H", "--", "sh", "-c", "exit 0"], &[]);
    assert_eq!(code, 0, "{e}");
    assert!(!e.contains("hung:"), "{e}");
}

/// The command that runs is stopped; in CI that is one annotation.
#[test]
fn a_stop_in_ci_is_annotated() {
    let w = World::new();
    let (flag, started) = (w.flag(), w.path("started"));
    // The run's entry is there before its command: a stop that comes in between ends a run that "stopped before it started".
    let hold = concat!(r#": > "$1"; "#, crate::wait_flag_loop!("$0", "${0%/*}"));
    let args = [
        "S",
        "--",
        "sh",
        "-c",
        hold,
        flag.to_str().unwrap(),
        started.to_str().unwrap(),
    ];
    let mut g = run_env(&w, &args, &[("CI", "1")]);
    wait_until("the command has started", || started.try_exists().unwrap());
    assert!(ask(ProcessId::of(g.pid()).expect("it runs")));
    assert_eq!(g.finish().code(), Some(143));
    let mut e = String::new();
    use std::io::Read;
    g.child
        .stderr
        .take()
        .expect("stderr")
        .read_to_string(&mut e)
        .expect("read");
    assert!(
        e.contains("::error::")
            && e.contains("exit 0x0000008F")
            && e.contains("stopped by a signal"),
        "{e}"
    );
    assert_eq!(w.running(), 0, "its entry is gone with it");
}

/// An inner run is told apart from a step of its own, and its exit code reaches the outer command.
#[test]
fn a_run_inside_a_run_is_a_part_of_its_step() {
    let w = World::new();
    let inner = r#""$0" INNER -- sh -c 'exit 7'; exit $?"#;
    let (code, _o, e) = run_out(&w, &["OUTER", "--", "sh", "-c", inner, BIN], &[]);
    assert_eq!(code, 7, "{e}");
    assert!(e.contains("INNER runs as a part of the step"), "{e}");
    assert_eq!(e.matches(" starts\n").count(), 1, "one step: {e}");
    // Its log ends like every other's: a reader that waits for the end finds it.
    let of_inner = std::fs::read_dir(w.path("dev-targets/runs/INNER")).unwrap();
    let logs: Vec<_> = of_inner
        .flatten()
        .map(|f| f.path())
        .filter(|p| paddock_testkit::path::is_file(p))
        .collect();
    let end = paddock_run::capture::read_end(&w.read(&logs[0]), &logs[0]);
    assert_eq!(end.map(|e| e.exit), Some(7), "{logs:?}");
    // What it starts belongs to the outer step too, not to it.
    let marker = r#"echo "$DEVKIT_RUN_HELD"; "$0" INNER -- sh -c 'echo "$DEVKIT_RUN_HELD"'"#;
    let (_, o, _) = run_out(&w, &["OUTER", "--", "sh", "-c", marker, BIN], &[]);
    let said: Vec<&str> = o.lines().collect();
    assert!(said.len() == 2 && said[0] == said[1], "{o}");
    let without = format!("unset DEVKIT_RUN_HELD; {inner}");
    let (code, _o, e) = run_out(&w, &["OUTER", "--", "sh", "-c", &without, BIN], &[]);
    assert_eq!(code, 7, "{e}");
    assert_eq!(
        e.matches(" starts\n").count(),
        2,
        "control: without the marker it is a step of its own: {e}"
    );
}

/// What older branches and texts say keeps working.
#[test]
fn an_option_of_the_queue_is_named_and_the_command_runs() {
    let w = World::new();
    let (code, o, e) = run_out(
        &w,
        &[
            "--high",
            "--no-gate",
            "--queue-max",
            "9",
            "Q",
            "--",
            "echo",
            "ran",
        ],
        &[],
    );
    assert_eq!((code, o.trim()), (0, "ran"), "{e}");
    assert!(
        e.contains("--high, --no-gate, --queue-max 9: no effect any more"),
        "{e}"
    );
}

/// It would have no effect, so it ends nothing: one that is forgotten on a machine does not turn every step red.
#[test]
fn a_setting_of_a_tool_that_is_gone_is_named_and_the_command_runs() {
    let w = World::new();
    let old = [
        ("PLOCK_DIR", "/x"),
        ("HEAVY_SLOTS", "2"),
        ("HEAVY_HELD", "r:1"),
    ];
    let (code, o, e) = run_out(&w, &["Q", "--", "echo", "ran"], &old);
    assert_eq!((code, o.trim()), (0, "ran"), "{e}");
    assert!(e.contains("HEAVY_SLOTS, PLOCK_DIR: no effect"), "{e}");
}

/// The marker of a run of an older tree counts as this one's: the step is not counted twice.
#[test]
fn a_run_inside_a_run_of_an_older_tree_is_a_part_of_its_step() {
    let w = World::new();
    let (flag, out) = (w.flag(), w.path("out"));
    let hold = run_env(
        &w,
        &hold_args("H", flag.to_str().unwrap(), out.to_str().unwrap()),
        &[],
    );
    wait_until("H runs", || w.running() == 1);
    let marker = format!("run-1:{}", hold.pid());
    let args = ["INNER", "--", "sh", "-c", "exit 7"];
    let (code, _, e) = run_out(&w, &args, &[("THROTTLE_HELD", &marker)]);
    w.release();
    assert_eq!(code, 7, "{e}");
    assert!(e.contains("INNER runs as a part of the step run-1:"), "{e}");
}

/// Changed into valid text it would name another file.
#[test]
fn an_argument_that_is_no_text_is_refused_and_not_changed() {
    use std::os::unix::ffi::OsStrExt;
    let w = World::new();
    let mut c = TestCommand::new(BIN);
    base_env(&mut c, &w);
    let out = c
        .args(["N", "--", "echo"])
        .arg(std::ffi::OsStr::from_bytes(b"x\xff\xfe"))
        .output()
        .unwrap();
    let e = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        (out.status.code(), out.stdout.as_slice()),
        (Some(64), &b""[..]),
        "{e}"
    );
    assert!(e.contains("argument 4 is not valid text"), "{e}");
}

/// A value the machine knows is in none of the files of a run, whatever it was given as: the name, an argument, an error of its own.
#[test]
fn a_known_value_is_in_no_file_of_a_run() {
    let w = World::new();
    let value = ["quiet", "Harbour", "72"].concat();
    let row = format!("row {value}");
    let env = [
        ("NAS_PASSWORD", value.as_str()),
        ("DEVKIT_RUN_ROW", &row),
        ("DEVKIT_RECORD", "1"),
    ];
    let name = format!("ag-{value}");
    for (words, want) in [
        (vec!["git", "no-such-command", &value], 1),
        (vec![value.as_str()], 127),
        (vec!["true"], 0),
    ] {
        let args: Vec<&str> = [&name, "--"].into_iter().chain(words).collect();
        let (code, _, e) = run_out(&w, &args, &env);
        assert_eq!(code, want, "{e}");
        assert!(!e.contains(&value), "{e}");
    }
    let mut files = 0;
    let mut folders = vec![w.path("dev-targets"), w.root()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap().map(Result::unwrap) {
            let path = entry.path();
            assert!(
                !path.to_string_lossy().contains(&value),
                "{}",
                path.display()
            );
            if paddock_testkit::path::is_dir(&path) {
                folders.push(path);
            } else {
                files += 1;
                assert!(!w.read(&path).contains(&value), "{}", path.display());
            }
        }
    }
    assert!(
        files >= 6,
        "three run logs, the record, the troubleshooting log and the history: {files}"
    );
}
