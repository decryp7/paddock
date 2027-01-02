//! `StandIn`: every action, the record (arguments with spaces and non-ASCII), the defaults and the failures. Each test runs the
//! installed program for real, so a pass means it also runs on Windows, where a `#!/bin/sh` fixture could not.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_testkit::{
    Actions, STAND_IN_UNNAMED_CALL, Scratch, Spawn, StandIn, TestCommand, wait_until,
};
use std::path::Path;
use std::process::Output;
use std::time::Duration;

fn run(program: &Path, args: &[&str]) -> Output {
    TestCommand::new(program).args(args).output().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n")
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).replace("\r\n", "\n")
}

#[test]
fn prints_stdout_and_stderr_lines_and_exits_with_the_code() {
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "cargo")
        .stdout("added 3 packages")
        .stderr("warning: x")
        .stdout("done")
        .exit(7)
        .install()
        .unwrap();
    let o = run(p.program(), &["build"]);
    assert_eq!(o.status.code(), Some(7));
    assert_eq!(out(&o), "added 3 packages\ndone\n");
    assert_eq!(err(&o), "warning: x\n");
}

#[test]
fn installs_under_the_program_name_with_the_platform_suffix() {
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "smartctl").install().unwrap();
    assert_eq!(
        p.program(),
        s.work()
            .join(format!("smartctl{}", std::env::consts::EXE_SUFFIX))
    );
    assert_eq!(p.dir(), s.work());
    assert!(run(p.program(), &[]).status.success());
}

#[test]
fn a_program_name_with_a_dot_finds_its_script() {
    // `python3.12`: the script is `python3.12.stand-in.json`, never `python3.stand-in.json` (a file stem would cut at the dot).
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "python3.12")
        .stdout("3.12.1")
        .records_args()
        .install()
        .unwrap();
    assert_eq!(out(&run(p.program(), &["--version"])), "3.12.1\n");
    assert_eq!(p.calls().unwrap(), [["--version"]]);
}

#[test]
fn writes_and_appends_files() {
    let s = Scratch::new();
    let f = s.work().join("made.txt");
    let p = StandIn::new(&s.work(), "tool")
        .writes(&f, "one\n")
        .appends(&f, "two\n")
        .install()
        .unwrap();
    run(p.program(), &[]);
    run(p.program(), &[]);
    // Each call truncates with `writes`, then appends: the second call leaves the same file.
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "one\ntwo\n");
}

#[test]
fn records_arguments_with_spaces_quotes_and_non_ascii() {
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "git")
        .records_args()
        .install()
        .unwrap();
    let args = [
        "commit",
        "-m",
        "two words",
        "say \"hi\"",
        "naïve 日本 😀",
        "back\\slash",
        "line\nbreak",
        "",
    ];
    run(p.program(), &args);
    run(p.program(), &["--version"]);
    let calls = p.calls().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0], args.map(String::from));
    assert_eq!(calls[1], ["--version"]);
}

#[test]
fn records_the_environment_variables_asked_for_and_none_for_unset_ones() {
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "cargo")
        .records_env(&["STAND_IN_SET", "STAND_IN_UNSET"])
        .install()
        .unwrap();
    TestCommand::new(p.program())
        .env("STAND_IN_SET", "väl ue")
        .output()
        .unwrap();
    let calls = p.invocations().unwrap();
    assert_eq!(
        calls[0].env,
        [
            ("STAND_IN_SET".to_string(), Some("väl ue".to_string())),
            ("STAND_IN_UNSET".to_string(), None)
        ]
    );
    assert_eq!(calls[0].stdin, None);
}

#[test]
fn reads_stdin_records_it_and_echoes_it() {
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "tee")
        .reads_stdin()
        .echoes_stdin()
        .install()
        .unwrap();
    let mut child = TestCommand::new(p.program())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all("héllo\nworld".as_bytes())
            .unwrap();
    }
    let o = child.wait_with_output().unwrap();
    assert_eq!(out(&o), "héllo\nworld");
    assert_eq!(
        p.invocations().unwrap()[0].stdin.as_deref(),
        Some("héllo\nworld")
    );
}

#[test]
fn sleeps_then_goes_on() {
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "slow")
        .sleeps(Duration::from_millis(20)) // clock: data — the stand-in program's own sleep step
        .stdout("after")
        .install()
        .unwrap();
    assert_eq!(out(&run(p.program(), &[])), "after\n");
}

#[test]
fn starts_a_named_grandchild_beside_it_and_writes_its_pid() {
    let s = Scratch::new();
    let marker = s.work().join("child-ran");
    let pid_file = s.work().join("child.pid");
    StandIn::new(&s.work(), "child")
        .writes(&marker, "yes")
        .install()
        .unwrap();
    let parent = StandIn::new(&s.work(), "parent")
        .spawns(&Spawn::new("child").pid_file(&pid_file))
        .stdout("parent done")
        .install()
        .unwrap();
    assert_eq!(out(&run(parent.program(), &[])), "parent done\n");
    let text = std::fs::read_to_string(&pid_file).unwrap();
    // A complete record is a pid and a newline, what `paddock_testkit_start::recorded::read_pid_file` waits for.
    assert!(
        text.ends_with('\n'),
        "the pid record is not a complete line: {text:?}"
    );
    let pid: u32 = text.trim().parse().unwrap();
    assert!(pid > 0);
    wait_until("the grandchild wrote its marker", || {
        marker.try_exists().unwrap()
    });
}

#[test]
fn the_first_matching_case_answers_and_a_later_rule_overrides_an_earlier_one() {
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "tool")
        .stdout("default")
        .when_args(&["--scan"], Actions::new().stdout("scan-1"))
        .when_args(&["--scan"], Actions::new().stdout("scan-2").exit(4))
        .when_args(&["info", "usb"], Actions::new().stderr("usb"))
        .install()
        .unwrap();
    let scan = run(p.program(), &["--scan", "extra"]);
    assert_eq!(
        (out(&scan), scan.status.code()),
        ("scan-2\n".to_string(), Some(4))
    );
    assert_eq!(err(&run(p.program(), &["info", "usb", "x"])), "usb\n");
    assert_eq!(out(&run(p.program(), &["info"])), "default\n");
    assert_eq!(out(&run(p.program(), &[])), "default\n");
}

#[test]
fn a_case_can_match_any_argument_that_contains_a_text_and_the_latest_rule_wins() {
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "smartctl")
        .stdout("ok")
        .when_arg_contains("usb-", Actions::new().stderr("cannot open").exit(2))
        .install()
        .unwrap();
    let usb = run(p.program(), &["-a", "-j", "IOService:/x/usb-drd1@B"]);
    assert_eq!(
        (usb.status.code(), err(&usb)),
        (Some(2), "cannot open\n".to_string())
    );
    assert_eq!(out(&run(p.program(), &["-a", "-j", "/dev/nvme0"])), "ok\n");
}

#[test]
fn a_stand_in_that_does_not_record_says_so() {
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "quiet").install().unwrap();
    run(p.program(), &[]);
    assert!(p.calls().unwrap_err().to_string().contains("records_args"));
}

#[test]
fn a_recording_stand_in_that_was_never_called_has_no_calls() {
    let s = Scratch::new();
    assert!(
        StandIn::new(&s.work(), "idle")
            .records_args()
            .install()
            .unwrap()
            .calls()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn installing_again_replaces_the_script_and_empties_the_record() {
    let s = Scratch::new();
    let first = StandIn::new(&s.work(), "tool")
        .records_args()
        .stdout("one")
        .install()
        .unwrap();
    run(first.program(), &[]);
    let second = StandIn::new(&s.work(), "tool")
        .records_args()
        .stdout("two")
        .install()
        .unwrap();
    assert!(second.calls().unwrap().is_empty());
    assert_eq!(out(&run(second.program(), &[])), "two\n");
}

/// The names in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// Somebody who looks while the stand-in is installed: once its program is there, its script is there too.
#[test]
fn a_program_that_is_there_has_its_script_already() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let s = Scratch::new();
    let over = AtomicBool::new(false);
    let file = format!("tool{}", std::env::consts::EXE_SUFFIX);
    let dirs: Vec<_> = (0..100).map(|n| s.work().join(n.to_string())).collect();
    for dir in &dirs {
        std::fs::create_dir(dir).unwrap();
    }
    std::thread::scope(|threads| {
        let looks = threads.spawn(|| {
            for dir in &dirs {
                while !paddock_testkit::path::is_file(dir.join(&file)) {
                    if over.load(Ordering::Relaxed) {
                        break;
                    }
                }
                if !paddock_testkit::path::is_file(dir.join("tool.stand-in.json")) {
                    return Err(names(dir));
                }
            }
            Ok(())
        });
        let ended = crate::exe::Over(&over);
        for dir in &dirs {
            StandIn::new(dir, "tool").install().unwrap();
        }
        drop(ended);
        assert_eq!(looks.join().unwrap(), Ok(()));
    });
}

/// Where the program is a hard link, renaming one link over another does nothing and leaves both names.
#[test]
fn installing_again_leaves_nothing_beside_the_stand_in() {
    let s = Scratch::new();
    for _ in 0..2 {
        StandIn::new(&s.work(), "tool").install().unwrap();
        let program = format!("tool{}", std::env::consts::EXE_SUFFIX);
        assert_eq!(names(&s.work()), [program.as_str(), "tool.stand-in.json"]);
    }
}

#[test]
fn a_broken_script_exits_70_and_says_why() {
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "tool").install().unwrap();
    std::fs::write(s.work().join("tool.stand-in.json"), "{ not json").unwrap();
    let o = run(p.program(), &[]);
    assert_eq!(o.status.code(), Some(70));
    assert!(
        err(&o).contains("paddock-stand-in:") && err(&o).contains("tool.stand-in.json"),
        "{}",
        err(&o)
    );
}

#[test]
fn a_missing_script_exits_70_and_names_the_file() {
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "tool").install().unwrap();
    std::fs::remove_file(s.work().join("tool.stand-in.json")).unwrap();
    let o = run(p.program(), &[]);
    assert_eq!(o.status.code(), Some(70));
    assert!(err(&o).contains("cannot read its script"), "{}", err(&o));
}

#[test]
fn an_unknown_step_is_refused_not_ignored() {
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "tool").install().unwrap();
    std::fs::write(
        s.work().join("tool.stand-in.json"),
        r#"{"actions":{"steps":[{"explode":1}]}}"#,
    )
    .unwrap();
    let o = run(p.program(), &[]);
    assert_eq!(o.status.code(), Some(70));
    assert!(err(&o).contains("unknown step `explode`"), "{}", err(&o));
}

#[test]
fn install_refuses_names_that_are_not_a_bare_program_name() {
    let s = Scratch::new();
    for bad in ["", "a/b", "a\\b", "git.exe", "GIT.EXE"] {
        assert!(StandIn::new(&s.work(), bad).install().is_err(), "{bad:?}");
    }
}

#[test]
fn install_into_a_missing_folder_is_an_error_naming_it() {
    let s = Scratch::new();
    let e = StandIn::new(&s.work().join("missing"), "tool")
        .install()
        .unwrap_err();
    assert!(e.to_string().contains("missing"), "{e}");
}

#[test]
fn a_call_that_nobody_named_is_refused_and_says_which_one() {
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "git")
        .when_args(&["rev-parse", "HEAD"], Actions::new().stdout("c0"))
        .records_args()
        .install()
        .unwrap();
    assert_eq!(out(&run(p.program(), &["rev-parse", "HEAD"])), "c0\n");
    let o = run(p.program(), &["status", "--porcelain"]);
    assert_eq!(o.status.code(), Some(STAND_IN_UNNAMED_CALL));
    assert_eq!(out(&o), "");
    assert!(
        err(&o).contains("stand-in git: nobody named this call: status --porcelain"),
        "{}",
        err(&o)
    );
    assert_eq!(
        p.calls().unwrap().len(),
        2,
        "a refused call is recorded too"
    );
}

#[test]
fn whoever_wants_the_silent_answer_writes_it_down() {
    let s = Scratch::new();
    let named = || StandIn::new(&s.work(), "git").when_args(&["fetch"], Actions::new().exit(3));
    // Each of these is an answer that somebody wrote: nothing at all, a code, a line.
    for (written, code, line) in [
        (named().answers(Actions::new()), 0, ""),
        (named().exit(0), 0, ""),
        (named().stdout("x"), 0, "x\n"),
        (named().exit(4), 4, ""),
    ] {
        let p = written.install().unwrap();
        let o = run(p.program(), &["status"]);
        assert_eq!((o.status.code(), out(&o).as_str()), (Some(code), line));
        assert_eq!(run(p.program(), &["fetch"]).status.code(), Some(3));
    }
    // Without a case nothing was named, so every call is this one's.
    let p = StandIn::new(&s.work(), "tool").install().unwrap();
    assert_eq!(run(p.program(), &["any"]).status.code(), Some(0));
}

#[test]
fn a_call_that_nobody_named_goes_to_the_real_program_when_the_test_says_so() {
    let s = Scratch::new();
    let seen = s.work().join("seen");
    let p = StandIn::new(&s.work(), "git")
        .appends(&seen, "asked\n")
        .when_args(&["fetch"], Actions::new().stderr("no network").exit(9))
        .otherwise_real()
        .unwrap()
        .install()
        .unwrap();
    assert_eq!(run(p.program(), &["fetch"]).status.code(), Some(9));
    assert!(!seen.try_exists().unwrap());
    let real = run(p.program(), &["--version"]);
    assert!(out(&real).starts_with("git version "), "{real:?}");
    // The real program's own refusal comes through, and what stood before it was done.
    assert!(!run(p.program(), &["no-such-command"]).status.success());
    assert_eq!(std::fs::read_to_string(&seen).unwrap(), "asked\nasked\n");
}

#[test]
fn a_real_program_that_is_not_there_is_an_error_and_never_the_stand_in_itself() {
    let s = Scratch::new();
    let why = StandIn::new(&s.work(), "no-such-program-here")
        .otherwise_real()
        .unwrap_err()
        .to_string();
    assert!(why.contains("no-such-program-here"), "{why}");
}

#[test]
fn an_exit_code_a_unix_status_cannot_hold_is_refused_at_install() {
    let s = Scratch::new();
    for bad in [256, -1, 1000] {
        let e = StandIn::new(&s.work(), "tool").exit(bad).install();
        let c = StandIn::new(&s.work(), "tool")
            .when_args(&["x"], Actions::new().exit(bad))
            .install();
        if cfg!(unix) {
            assert!(
                e.unwrap_err()
                    .to_string()
                    .contains("does not exist on Unix"),
                "{bad}"
            );
            assert!(c.is_err(), "{bad}: a case counts too");
        } else {
            assert!(e.is_ok() && c.is_ok());
        }
    }
    assert!(StandIn::new(&s.work(), "tool").exit(255).install().is_ok());
}

#[test]
fn echoing_stdin_in_a_case_reads_stdin_without_asking_for_it_twice() {
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "tee")
        .when_args(&["--echo"], Actions::new().echoes_stdin())
        .install()
        .unwrap();
    let mut child = TestCommand::new(p.program())
        .arg("--echo")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"piped text")
            .unwrap();
    }
    assert_eq!(out(&child.wait_with_output().unwrap()), "piped text");
}

// What the shell-script fixtures needed (the 2026-11-19 conversion): output filled from the call, conditions, wrappers, pipes, installs.

use paddock_testkit::{Case, Exec};

#[test]
fn templates_fill_in_the_arguments_the_folder_the_environment_and_stdin() {
    let s = Scratch::new();
    let log = s.work().join("calls");
    let p = StandIn::new(&s.work(), "tool")
        .answers(
            Actions::new()
                .appends_with(
                    &log.to_string_lossy(),
                    "{name} {args}|{arg:2}|{arg:9}|{env:STAND_IN_T}|{env:STAND_IN_UNSET|unset}|{{literal}}\n",
                )
                .stdout_with("cwd={cwd} line=<{stdin_line}>"),
        )
        .install()
        .unwrap();
    let mut child = TestCommand::new(p.program())
        .args(["a b", "c"])
        .env("STAND_IN_T", "tv")
        .current_dir(s.work())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"first\nsecond\n")
            .unwrap();
    }
    let o = child.wait_with_output().unwrap();
    assert!(out(&o).contains("line=<first>"), "{}", out(&o));
    assert!(out(&o).starts_with("cwd="), "{}", out(&o));
    assert_eq!(
        std::fs::read_to_string(&log).unwrap().replace("\r\n", "\n"),
        "tool a b c|c||tv|unset|{literal}\n"
    );
}

#[test]
fn an_unknown_template_token_breaks_the_stand_in_instead_of_printing_it() {
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "tool")
        .answers(Actions::new().stdout_with("{nope}"))
        .install()
        .unwrap();
    let o = run(p.program(), &[]);
    assert_eq!(o.status.code(), Some(70));
    assert!(err(&o).contains("unknown template token"), "{}", err(&o));
}

#[test]
fn a_case_with_several_conditions_needs_all_of_them() {
    let s = Scratch::new();
    let flag = s.work().join("flag");
    let case = Case::new()
        .args_start_with(&["deny"])
        .file_exists(&flag)
        .has_none_of(&["licenses", "bans"]);
    let p = StandIn::new(&s.work(), "cargo")
        .exit(0)
        .when(&case, Actions::new().stderr("error: denied").exit(1))
        .when(
            &Case::new().has_arg("only-me").file_missing(&flag),
            Actions::new().stdout("no flag").exit(2),
        )
        .install()
        .unwrap();
    assert_eq!(
        run(p.program(), &["deny"]).status.code(),
        Some(0),
        "the file is not there"
    );
    assert_eq!(run(p.program(), &["only-me"]).status.code(), Some(2));
    std::fs::write(&flag, "").unwrap();
    assert_eq!(
        run(p.program(), &["only-me"]).status.code(),
        Some(0),
        "the flag exists now"
    );
    let o = run(p.program(), &["deny", "advisories"]);
    assert_eq!(
        (o.status.code(), err(&o).as_str()),
        (Some(1), "error: denied\n")
    );
    assert_eq!(
        run(p.program(), &["deny", "licenses"]).status.code(),
        Some(0),
        "an excluded argument"
    );
    assert_eq!(
        run(p.program(), &["check"]).status.code(),
        Some(0),
        "the prefix differs"
    );
}

#[test]
fn a_case_on_the_working_folder_reads_the_folder_the_call_ran_in() {
    let s = Scratch::new();
    let app = s.work().join("apps").join("dyno");
    std::fs::create_dir_all(&app).unwrap();
    let p = StandIn::new(&s.work(), "cargo")
        .when(
            &Case::new().cwd_ends_with("/apps/dyno"),
            Actions::new().exit(1),
        )
        .install()
        .unwrap();
    assert_eq!(
        TestCommand::new(p.program())
            .current_dir(&app)
            .status()
            .unwrap()
            .code(),
        Some(1)
    );
    assert_eq!(
        TestCommand::new(p.program())
            .current_dir(s.work())
            .status()
            .unwrap()
            .code(),
        Some(STAND_IN_UNNAMED_CALL)
    );
}

#[test]
fn exec_runs_another_program_with_the_call_arguments_and_its_exit_code() {
    let s = Scratch::new();
    let inner = StandIn::new(&s.work(), "inner")
        .records_args()
        .stdout("inner ran")
        .exit(4)
        .install()
        .unwrap();
    let wrapper = StandIn::new(&s.work(), "wrapper")
        .answers(
            Actions::new()
                .appends_with(&s.work().join("log").to_string_lossy(), "{args}\n")
                .execs(
                    &Exec::program(&inner.program().to_string_lossy())
                        .args(["first"])
                        .env("WRAPPED", "{name}"),
                ),
        )
        .install()
        .unwrap();
    let o = run(wrapper.program(), &["x", "y z"]);
    assert_eq!(o.status.code(), Some(4));
    assert_eq!(out(&o), "inner ran\n");
    assert_eq!(inner.calls().unwrap(), [["first", "x", "y z"]]);
}

#[test]
fn exec_of_the_call_arguments_and_exec_after_a_separator() {
    let s = Scratch::new();
    let inner = StandIn::new(&s.work(), "inner")
        .records_args()
        .install()
        .unwrap();
    let all = StandIn::new(&s.work(), "all")
        .answers(Actions::new().execs(&Exec::call_arguments()))
        .install()
        .unwrap();
    run(
        all.program(),
        &[&inner.program().to_string_lossy(), "p", "q"],
    );
    let after = StandIn::new(&s.work(), "after")
        .answers(Actions::new().execs(&Exec::call_arguments().after("--")))
        .install()
        .unwrap();
    run(
        after.program(),
        &["dropped", "--", &inner.program().to_string_lossy(), "r"],
    );
    assert_eq!(inner.calls().unwrap(), [vec!["p", "q"], vec!["r"]]);
    let none = run(after.program(), &["no separator"]);
    assert_eq!(none.status.code(), Some(70));
    assert!(err(&none).contains("no `--`"), "{}", err(&none));
}

#[test]
fn a_stand_in_that_waits_for_a_file_runs_on_only_once_it_exists() {
    let s = Scratch::new();
    let go = s.work().join("go");
    let p = StandIn::new(&s.work(), "gated")
        .answers(
            Actions::new()
                .waits_for_file(&go.to_string_lossy())
                .stdout("went"),
        )
        .install()
        .unwrap();
    let mut child = TestCommand::new(p.program())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // clock: absence — the child waits for a file that never comes; a slow machine can only pass this vacuously, never turn it red
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        child.try_wait().unwrap().is_none(),
        "it ran on without the file"
    );
    std::fs::write(&go, "").unwrap();
    assert_eq!(out(&child.wait_with_output().unwrap()), "went\n");
}

#[test]
fn the_exit_code_can_come_from_the_environment() {
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "npm")
        .answers(Actions::new().exits_with_env("FAKE_NPM_EXIT", 0))
        .install()
        .unwrap();
    assert_eq!(run(p.program(), &[]).status.code(), Some(0));
    assert_eq!(
        TestCommand::new(p.program())
            .env("FAKE_NPM_EXIT", "3")
            .status()
            .unwrap()
            .code(),
        Some(3)
    );
    let bad = TestCommand::new(p.program())
        .env("FAKE_NPM_EXIT", "x")
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(70));
}

#[test]
fn writes_atomically_and_makes_folders() {
    let s = Scratch::new();
    let f = s.work().join("deep").join("er").join("pid");
    let p = StandIn::new(&s.work(), "tool")
        .answers(
            Actions::new()
                .makes_dir(&s.work().join("deep").join("er").to_string_lossy())
                .writes_atomically(&f.to_string_lossy(), "{pid}\n"),
        )
        .install()
        .unwrap();
    run(p.program(), &[]);
    let pid = std::fs::read_to_string(&f).unwrap();
    assert!(pid.trim().parse::<u32>().is_ok(), "{pid:?}");
    assert!(
        !f.with_file_name("pid.part").try_exists().unwrap(),
        "no half-written file is left"
    );
}

#[test]
fn installs_a_second_stand_in_that_answers_for_itself() {
    let s = Scratch::new();
    let out_dir = s.work().join("release");
    let built = StandIn::new(&s.work(), "built")
        .answers(Actions::new().stdout_with("embedded {env:STAND_IN_HASH}"))
        .when_args(&["--version"], Actions::new().stdout("0"))
        .when_args(
            &["args"],
            Actions::new().stdout_with("got {{args}} from {env:STAND_IN_HASH}"),
        );
    let builder = StandIn::new(&s.work(), "cargo")
        .answers(
            Actions::new()
                .makes_dir(&out_dir.to_string_lossy())
                .installs(
                    &out_dir
                        .join(format!("paddock-dev{}", std::env::consts::EXE_SUFFIX))
                        .to_string_lossy(),
                    &built,
                ),
        )
        .install()
        .unwrap();
    let o = TestCommand::new(builder.program())
        .env("STAND_IN_HASH", "abc")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", err(&o));
    let made = out_dir.join(format!("paddock-dev{}", std::env::consts::EXE_SUFFIX));
    assert_eq!(out(&run(&made, &["--version"])), "0\n");
    assert_eq!(out(&run(&made, &["args", "k"])), "got args k from abc\n");
    assert_eq!(
        out(&run(&made, &[])),
        "embedded abc\n",
        "the token was filled when it was installed"
    );
    // One self-contained file: copied alone, to another name, it still answers (a wrapper that caches a built tool does this).
    let copy = s.work().join("copy");
    std::fs::create_dir_all(&copy).unwrap();
    let copied = copy.join("elsewhere");
    std::fs::copy(&made, &copied).unwrap();
    assert_eq!(out(&run(&copied, &["--version"])), "0\n");
    assert!(
        !out_dir
            .join("paddock-dev.stand-in.json")
            .try_exists()
            .unwrap(),
        "no script is left beside it"
    );
}

#[cfg(unix)]
#[test]
fn a_named_pipe_hands_one_stand_in_to_another_and_the_reader_blocks_until_it_is_written() {
    let s = Scratch::new();
    let fifo = s.work().join("go");
    let maker = StandIn::new(&s.work(), "maker")
        .answers(
            Actions::new()
                .makes_fifo(&fifo.to_string_lossy())
                .reads_file(&fifo.to_string_lossy())
                .stdout("released")
                .exit(3),
        )
        .install()
        .unwrap();
    let mut child = TestCommand::new(maker.program())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    wait_until("the named pipe exists", || fifo.try_exists().unwrap());
    // clock: absence — the reader blocks on a pipe nobody writes; a slow machine can only pass this vacuously
    std::thread::sleep(Duration::from_millis(150));
    assert!(
        child.try_wait().unwrap().is_none(),
        "the reader did not block"
    );
    let writer = StandIn::new(&s.work(), "writer")
        .answers(Actions::new().writes(&fifo, "go\n"))
        .install()
        .unwrap();
    assert!(run(writer.program(), &[]).status.success());
    let o = child.wait_with_output().unwrap();
    assert_eq!((o.status.code(), out(&o).as_str()), (Some(3), "released\n"));
}

#[cfg(unix)]
#[test]
fn a_stand_in_that_ignores_term_survives_it_and_dies_of_kill() {
    use std::os::unix::process::ExitStatusExt;
    let s = Scratch::new();
    let ready = s.work().join("ready");
    let p = StandIn::new(&s.work(), "stubborn")
        .answers(
            Actions::new()
                .ignores_term()
                .writes(&ready, "up")
                .sleeps(Duration::from_secs(60)), // clock: data — the stand-in program's own sleep step
        )
        .install()
        .unwrap();
    let mut child = TestCommand::new(p.program()).spawn().unwrap();
    wait_until("it is up", || ready.try_exists().unwrap());
    // conformance: pid-kill — the pid is of a child this test spawned and still holds (not reaped), so it cannot have been handed on
    let term = paddock_env::command::command("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(term.success());
    // clock: absence — the child ignores TERM; a slow machine can only pass this vacuously
    std::thread::sleep(Duration::from_millis(200));
    assert!(child.try_wait().unwrap().is_none(), "SIGTERM ended it");
    child.kill().unwrap();
    assert_eq!(child.wait().unwrap().signal(), Some(9));
}

#[test]
fn the_flag_token_is_what_follows_a_prefix_in_the_last_argument_that_has_it() {
    let s = Scratch::new();
    let f = s.work().join("port");
    let p = StandIn::new(&s.work(), "browser")
        .answers(Actions::new().writes_with(
            &f.to_string_lossy(),
            "dir=<{flag:--user-data-dir=}> none=<{flag:--nope=}>\n",
        ))
        .install()
        .unwrap();
    run(
        p.program(),
        &[
            "--headless",
            "--user-data-dir=/first",
            "--user-data-dir=/second dir",
        ],
    );
    assert_eq!(
        std::fs::read_to_string(&f).unwrap().replace("\r\n", "\n"),
        "dir=</second dir> none=<>\n"
    );
}

#[cfg(unix)]
#[test]
fn a_stand_in_that_stops_itself_goes_on_after_sigcont() {
    let s = Scratch::new();
    let before = s.work().join("before");
    let after = s.work().join("after");
    let p = StandIn::new(&s.work(), "stopper")
        .answers(
            Actions::new()
                .writes(&before, "x")
                .stops_itself()
                .writes(&after, "y"),
        )
        .install()
        .unwrap();
    let mut child = TestCommand::new(p.program()).spawn().unwrap();
    wait_until("it wrote before stopping", || before.try_exists().unwrap());
    // clock: absence — the child stops itself; a slow machine can only pass this vacuously
    std::thread::sleep(Duration::from_millis(300));
    assert!(!after.try_exists().unwrap(), "it did not stop");
    let id = child.id().to_string();
    assert!(
        // conformance: pid-kill — the pid is of a child this test spawned and still holds (not reaped), so it cannot have been handed on
        paddock_env::command::command("kill")
            .args(["-CONT", &id])
            .status()
            .unwrap()
            .success()
    );
    assert!(child.wait().unwrap().success());
    assert!(after.try_exists().unwrap());
}

/// A program the OS killed: the caller sees signal 9 and no exit code, after what it printed before.
#[cfg(unix)]
#[test]
fn a_stand_in_that_kills_itself_ends_by_signal_9_after_its_output() {
    use std::os::unix::process::ExitStatusExt;
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "df")
        .answers(
            Actions::new()
                .stderr("about to go")
                .kills_itself()
                .stdout("never"),
        )
        .install()
        .unwrap();
    let o = run(p.program(), &[]);
    assert_eq!(
        (o.status.code(), o.status.signal()),
        (None, Some(9)),
        "{o:?}"
    );
    assert_eq!(err(&o), "about to go\n");
    assert_eq!(out(&o), "");
}

#[test]
fn files_are_the_program_and_its_script_to_pack_or_serve_and_they_run_where_they_are_put() {
    let s = Scratch::new();
    let f = StandIn::new(&s.work(), "Packed Tool")
        .stdout("from the archive")
        .exit(2)
        .files()
        .unwrap();
    assert_eq!(f.script_name, "Packed Tool.stand-in.json");
    let elsewhere = s.work().join("unpacked");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let program = elsewhere.join(&f.program_name);
    paddock_testkit::exe::write_program(&program, &f.program).unwrap();
    std::fs::write(elsewhere.join(&f.script_name), &f.script).unwrap();
    let o = run(&program, &[]);
    assert_eq!(
        (o.status.code(), out(&o).as_str()),
        (Some(2), "from the archive\n")
    );
    let e = StandIn::new(&s.work(), "r")
        .records_args()
        .files()
        .unwrap_err();
    assert!(e.to_string().contains("cannot be packed"), "{e}");
}

#[test]
fn a_case_on_the_joined_arguments_and_on_file_contents_answers_only_when_they_hold() {
    let s = Scratch::new();
    let work = s.work();
    std::fs::write(work.join("a.toml"), "x = base64\n").unwrap();
    std::fs::write(work.join("b.toml"), "y = serde\n").unwrap();
    let p = StandIn::new(&work, "tool")
        .when(
            &Case::new()
                .args_text_contains(" -C x rev-parse HEAD ")
                .file_contains(&work.join("a.toml"), "base64")
                .file_lacks(&work.join("b.toml"), "base64"),
            Actions::new().exit(3),
        )
        .install()
        .unwrap();
    let call = |a: &[&str]| run(p.program(), a).status.code();
    assert_eq!(call(&["-C", "x", "rev-parse", "HEAD"]), Some(3));
    // Each condition alone can fail it: the joined text is a whole-word match, the files are read at the call.
    assert_eq!(
        call(&["-C", "x", "rev-parse", "HEAD2"]),
        Some(STAND_IN_UNNAMED_CALL)
    );
    assert_eq!(
        call(&["-C", "xy", "rev-parse", "HEAD"]),
        Some(STAND_IN_UNNAMED_CALL)
    );
    std::fs::write(work.join("b.toml"), "y = base64\n").unwrap();
    assert_eq!(
        call(&["-C", "x", "rev-parse", "HEAD"]),
        Some(STAND_IN_UNNAMED_CALL),
        "file_lacks"
    );
    std::fs::write(work.join("b.toml"), "y = serde\n").unwrap();
    std::fs::write(work.join("a.toml"), "x = serde\n").unwrap();
    assert_eq!(
        call(&["-C", "x", "rev-parse", "HEAD"]),
        Some(STAND_IN_UNNAMED_CALL),
        "file_contains"
    );
    // A missing file holds nothing: file_lacks is true.
    std::fs::write(work.join("a.toml"), "x = base64\n").unwrap();
    std::fs::remove_file(work.join("b.toml")).unwrap();
    assert_eq!(call(&["-C", "x", "rev-parse", "HEAD"]), Some(3));
}

#[test]
fn the_run_token_is_what_a_program_prints_in_the_working_folder() {
    let s = Scratch::new();
    let work = s.work();
    let p = StandIn::new(&work, "gates")
        .answers(Actions::new().stdout_with(
            "inside=<{run:git|rev-parse|--is-inside-work-tree}> bad=<{run:git|no-such-subcommand}>",
        ))
        .install()
        .unwrap();
    let repo = work.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    assert!(
        TestCommand::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    let o = TestCommand::new(p.program())
        .current_dir(&repo)
        .output()
        .unwrap();
    assert_eq!(out(&o), "inside=<true> bad=<>\n");
}

#[test]
fn an_exact_name_may_end_in_exe_on_any_host_and_answers_for_itself() {
    let s = Scratch::new();
    let work = s.work();
    assert!(
        StandIn::new(&work, "sccache.exe").install().is_err(),
        "a plain name still refuses `.exe`"
    );
    let p = StandIn::new(&work, "sccache.exe")
        .exact_name()
        .stdout("sccache 0.19.0")
        .install()
        .unwrap();
    assert!(p.program().ends_with("sccache.exe"));
    assert_eq!(out(&run(p.program(), &[])), "sccache 0.19.0\n");
    let files = StandIn::new(&work, "sccache.exe")
        .exact_name()
        .files()
        .unwrap();
    assert!(
        files.program_name.ends_with("sccache.exe")
            && files.script_name.ends_with(".stand-in.json")
    );
}

#[test]
fn the_environ_token_lists_every_variable_the_call_was_given() {
    let s = Scratch::new();
    let log = s.work().join("env");
    let p = StandIn::new(&s.work(), "tool")
        .answers(Actions::new().appends_with(&log.to_string_lossy(), "{environ}\n"))
        .install()
        .unwrap();
    TestCommand::new(p.program())
        .env("PADDOCK_STAND_IN_CANARY", "a b")
        .status()
        .unwrap();
    let seen = std::fs::read_to_string(&log).unwrap();
    assert!(
        seen.lines().any(|l| l == "PADDOCK_STAND_IN_CANARY=a b"),
        "{seen}"
    );
}

#[test]
fn runs_starts_a_program_and_goes_on_with_the_next_step() {
    let s = Scratch::new();
    let work = s.work();
    let helper = StandIn::new(&work, "helper")
        .answers(Actions::new().stdout_with("helper {args}").exit(9))
        .install()
        .unwrap();
    let p = StandIn::new(&work, "tool")
        .answers(
            Actions::new()
                .runs(
                    &Exec::program(&helper.program().to_string_lossy())
                        .args(["first"])
                        .without_call_arguments(),
                )
                .stdout("after")
                .exit(4),
        )
        .install()
        .unwrap();
    let o = run(p.program(), &["x"]);
    assert_eq!(
        o.status.code(),
        Some(4),
        "the helper's exit code 9 is not the stand-in's"
    );
    // The helper's output goes to the stand-in's own stdout, before the next step's line.
    assert_eq!(out(&o), "helper first\nafter\n");
}

#[test]
fn an_env_condition_a_templated_file_condition_lines_and_a_flag_suffix_read_the_call() {
    let s = Scratch::new();
    let work = s.work();
    let count = work.join("runs");
    let p = StandIn::new(&work, "cargo")
        .answers(
            Actions::new()
                .appends_with(&count.to_string_lossy(), "run\n")
                .stdout_with("target={flag:build.target-dir='|'} runs={lines:%COUNT%|2} none={lines:%COUNT%.missing}"
                    .replace("%COUNT%", &count.to_string_lossy())
                    .as_str()),
        )
        .when(
            &Case::new().env_is_set("STAND_IN_FORBIDDEN"),
            Actions::new().stderr("forbidden").exit(97),
        )
        .when(
            &Case::new().file_missing_with("{flag:build.target-dir='|'}/marker"),
            Actions::new().stdout("cold").exit(3),
        )
        .install()
        .unwrap();
    let marker_dir = work.join("t");
    std::fs::create_dir_all(&marker_dir).unwrap();
    let arg = format!("build.target-dir='{}'", marker_dir.display());
    let call = |env: Option<(&str, &str)>| {
        let mut c = TestCommand::new(p.program());
        c.args(["--config", &arg]);
        if let Some((k, v)) = env {
            c.env(k, v);
        }
        c.output().unwrap()
    };
    let cold = call(None);
    assert_eq!(
        (cold.status.code(), out(&cold)),
        (Some(3), "cold\n".to_string()),
        "no marker yet"
    );
    std::fs::write(marker_dir.join("marker"), "").unwrap();
    for runs in 1..=3 {
        let o = call(None);
        let want = format!(
            "target={} runs={} none=0\n",
            marker_dir.display(),
            runs.min(2)
        );
        assert_eq!(
            out(&o),
            want,
            "the suffix quote is dropped and the count is capped"
        );
    }
    let o = call(Some(("STAND_IN_FORBIDDEN", "1")));
    assert_eq!(
        (o.status.code(), err(&o)),
        (Some(97), "forbidden\n".to_string())
    );
    let o = call(Some(("STAND_IN_FORBIDDEN", "")));
    assert_eq!(o.status.code(), Some(0), "an empty variable is not set");
}

#[test]
fn a_single_file_stand_in_answers_from_its_own_bytes_when_copied_alone() {
    let s = Scratch::new();
    let work = s.work();
    let tool = StandIn::new(&work, "ignored")
        .answers(Actions::new().stdout_with("name={name} args={args}"))
        .exit(5);
    let first = work.join("one");
    tool.write_single_file(&first).unwrap();
    let elsewhere = work.join("sub");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let second = elsewhere.join("renamed-tool");
    std::fs::copy(&first, &second).unwrap();
    let o = run(&second, &["a", "b"]);
    assert_eq!(
        (o.status.code(), out(&o)),
        (Some(5), "name=renamed-tool args=a b\n".to_string())
    );
    assert_eq!(
        std::fs::read(&first).unwrap(),
        tool.single_file_bytes().unwrap()
    );
}

#[test]
fn copies_a_binary_file_to_the_place_the_call_names() {
    let s = Scratch::new();
    let src = s.work().join("archive.bin");
    let bytes: Vec<u8> = vec![0, 159, 146, 150, 255, 10, 0];
    std::fs::write(&src, &bytes).unwrap();
    let p = StandIn::new(&s.work(), "curl")
        .answers(Actions::new().copies_file(&src.to_string_lossy(), "{arg:2}"))
        .install()
        .unwrap();
    let dest = s.work().join("copy.bin");
    let o = run(p.program(), &["-o", &dest.to_string_lossy()]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(std::fs::read(&dest).unwrap(), bytes);
    // A source that is missing is a broken stand-in, not a silent success.
    std::fs::remove_file(&src).unwrap();
    assert!(
        !run(p.program(), &["-o", &dest.to_string_lossy()])
            .status
            .success()
    );
}

/// A fake build runs twice for one place: the second call leaves a new file there, as cargo does, and doesn't write into the old one. Written
/// over in place while an earlier start of it still runs, a program is ended by macOS at its next start (SIGKILL, Code Signature Invalid; run 14475).
/// Whoever has the old file open goes on reading the old bytes: that shows a new file on every system, also where there is no inode number.
#[test]
fn a_second_copy_to_one_place_leaves_a_new_file_there() {
    use std::io::Read;
    let s = Scratch::new();
    let built = StandIn::new(&s.work(), "built").exit(3).files().unwrap();
    let (first, second) = (
        built.bundled(),
        [built.bundled(), b"second".to_vec()].concat(),
    );
    let src = s.work().join("built.bin");
    let folder = s.work().join("release");
    std::fs::create_dir_all(&folder).unwrap();
    let dest = folder.join(format!("tool{}", std::env::consts::EXE_SUFFIX));
    let p = StandIn::new(&s.work(), "cargo")
        .answers(Actions::new().copies_file(&src.to_string_lossy(), &dest.to_string_lossy()))
        .install()
        .unwrap();
    let build = |bytes: &[u8]| {
        paddock_testkit::exe::write_program(&src, bytes).unwrap();
        let o = run(p.program(), &["build"]);
        assert!(o.status.success(), "{}", err(&o));
    };

    build(&first);
    assert_eq!(
        run(&dest, &[]).status.code(),
        Some(3),
        "the right to run came along"
    );
    let mut old = std::fs::File::open(&dest).unwrap();
    #[cfg(unix)]
    let before = std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(&dest).unwrap());
    build(&second);

    let mut still = Vec::new();
    old.read_to_end(&mut still).unwrap();
    assert!(
        still == first,
        "the second copy was written into the file of the first"
    );
    assert!(
        std::fs::read(&dest).unwrap() == second,
        "the second copy did not arrive"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let after = std::fs::metadata(&dest).unwrap();
        assert_ne!(
            after.ino(),
            before,
            "the file of the first copy is still there"
        );
        assert_eq!(
            after.mode() & 0o777,
            std::fs::metadata(&src).unwrap().mode() & 0o777
        );
    }
    let names: Vec<_> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(
        names,
        [dest.file_name().unwrap()],
        "nothing is left beside it"
    );
}

#[test]
fn a_bundled_program_finds_its_script_at_its_own_end_and_a_plain_one_alone_is_broken() {
    let s = Scratch::new();
    let f = StandIn::new(&s.work(), "tool")
        .stdout("alone")
        .exit(4)
        .files()
        .unwrap();
    let bundled = s.work().join("one").join(&f.program_name);
    std::fs::create_dir_all(bundled.parent().unwrap()).unwrap();
    paddock_testkit::exe::write_program(&bundled, f.bundled()).unwrap();
    let o = run(&bundled, &[]);
    assert_eq!((o.status.code(), out(&o).as_str()), (Some(4), "alone\n"));
    // Control: the program without its script (nothing beside it, nothing at its end) is a broken stand-in.
    let plain = s.work().join("two").join(&f.program_name);
    std::fs::create_dir_all(plain.parent().unwrap()).unwrap();
    paddock_testkit::exe::write_program(&plain, &f.program).unwrap();
    let o = run(&plain, &[]);
    assert_eq!(o.status.code(), Some(70), "{}", err(&o));
}

#[test]
fn the_unquoted_flag_token_drops_one_pair_of_single_quotes_around_the_value() {
    let s = Scratch::new();
    let f = s.work().join("dir");
    let p = StandIn::new(&s.work(), "cargo")
        .answers(Actions::new().writes_with(
            &f.to_string_lossy(),
            "<{flag_unquoted:build.target-dir=}> <{flag_unquoted:other=}> <{flag_unquoted:none=}>\n",
        ))
        .install()
        .unwrap();
    run(
        p.program(),
        &["--config", "build.target-dir='/t dir'", "other=plain"],
    );
    assert_eq!(
        std::fs::read_to_string(&f).unwrap().replace("\r\n", "\n"),
        "</t dir> <plain> <>\n"
    );
}

#[test]
fn a_bundled_install_runs_under_any_name_it_is_copied_to() {
    let s = Scratch::new();
    let built = StandIn::new(&s.work(), "made").answers(
        Actions::new()
            .stdout_with("built {{args}}")
            .stdout("none")
            .exit(5),
    );
    let path = s
        .work()
        .join(format!("made{}", std::env::consts::EXE_SUFFIX));
    let maker = StandIn::new(&s.work(), "maker")
        .answers(Actions::new().installs(&path.to_string_lossy(), &built))
        .install()
        .unwrap();
    assert!(run(maker.program(), &[]).status.success());
    // No script beside it, and a copy under another name: it still answers.
    assert!(!s.work().join("made.stand-in.json").try_exists().unwrap());
    let other = s
        .work()
        .join(format!("other{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(&path, &other).unwrap();
    let o = run(&other, &["a", "b"]);
    assert_eq!(
        (o.status.code(), out(&o).as_str()),
        (Some(5), "built a b\nnone\n")
    );
}

#[test]
fn reads_one_stdin_line_without_waiting_for_the_end_of_stdin() {
    use std::io::{BufRead, Write};
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "runner")
        .answers(
            Actions::new()
                .reads_stdin_line()
                .stdout_with("got <{stdin_line}>"),
        )
        .install()
        .unwrap();
    let mut child = TestCommand::new(p.program())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"go\nmore").unwrap();
    // stdin stays open: the line alone is enough.
    let mut line = String::new();
    std::io::BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line.trim_end(), "got <go>");
    drop(stdin);
    assert!(child.wait().unwrap().success());
}

#[test]
fn repeats_its_steps_until_it_is_ended_and_burns_cpu_until_it_is_ended() {
    use std::io::BufRead;
    let s = Scratch::new();
    let p = StandIn::new(&s.work(), "ticker")
        .answers(
            Actions::new().repeats(
                &Actions::new()
                    .stdout("tick")
                    .sleeps(Duration::from_millis(10)), // clock: data — the stand-in program's own sleep step
            ),
        )
        .install()
        .unwrap();
    let mut child = TestCommand::new(p.program())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = std::io::BufReader::new(child.stdout.take().unwrap()).lines();
    for _ in 0..3 {
        assert_eq!(lines.next().unwrap().unwrap(), "tick");
    }
    child.kill().unwrap();
    child.wait().unwrap();

    let b = StandIn::new(&s.work(), "burner")
        .answers(Actions::new().burns_cpu())
        .install()
        .unwrap();
    let mut burner = TestCommand::new(b.program()).spawn().unwrap();
    // clock: absence — the burner never ends by itself; a slow machine can only pass this vacuously
    std::thread::sleep(Duration::from_millis(200));
    assert!(burner.try_wait().unwrap().is_none(), "it ended by itself");
    burner.kill().unwrap();
    burner.wait().unwrap();
}

#[test]
fn the_nice_token_is_a_number_and_the_cgroup_token_falls_back_when_the_file_is_not_there() {
    let s = Scratch::new();
    let fallback = StandIn::new(&s.work(), "cgroup")
        .answers(Actions::new().stdout_with("mh={cgroup:no-such-file.here|none}"))
        .install()
        .unwrap();
    let o = run(fallback.program(), &[]);
    assert_eq!(out(&o).trim_end(), "mh=none", "{}", err(&o));
    let p = StandIn::new(&s.work(), "probe")
        .answers(Actions::new().stdout_with("ni={nice}"))
        .install()
        .unwrap();
    let o = run(p.program(), &[]);
    let text = out(&o);
    if cfg!(unix) {
        let ni = text
            .trim_end()
            .strip_prefix("ni=")
            .unwrap_or_else(|| panic!("stdout {text:?}, stderr {:?}", err(&o)));
        assert!(ni.parse::<i32>().is_ok(), "{text}");
    } else {
        // Windows has no nice value: the token is an error of the script, which names it (run 8327 read it as a number).
        assert_eq!(
            o.status.code(),
            Some(70),
            "stdout {text:?}, stderr {:?}",
            err(&o)
        );
        assert!(
            err(&o).contains("{nice} exists only on Unix"),
            "{}",
            err(&o)
        );
    }
}

/// Two fake builds of one compiler "build" into one folder at once (a test's stand-in `cargo` has no build-folder lock, which real
/// cargo has): every install must succeed and leave a whole, runnable program. Run 8327: one install removed the file between the
/// other's write and its chmod, that stand-in exited 70, its wrapper never reached the barrier, and the test hung to its timeout.
#[test]
fn concurrent_installs_of_one_path_all_succeed_and_leave_a_runnable_program() {
    const BUILDERS: usize = 2;
    let s = Scratch::new();
    let out_dir = s.work().join("release");
    std::fs::create_dir_all(&out_dir).unwrap();
    let made = out_dir.join(format!("tool{}", std::env::consts::EXE_SUFFIX));
    let built =
        StandIn::new(&s.work(), "built").when_args(&["--version"], Actions::new().stdout("0"));
    let mut builds = Actions::new();
    // Two builders, as in the wrapper test, 10 installs each of a 1 MB program: the race failed 6 of 20 runs on macOS before the
    // fix. Six builders x 50 installs stalled a local Linux container (OrbStack kernel 7.2) in openat for up to a minute.
    for _ in 0..10 {
        builds = builds.installs(&made.to_string_lossy(), &built);
    }
    let builder = StandIn::new(&s.work(), "cargo")
        .answers(builds)
        .install()
        .unwrap();
    let children: Vec<_> = (0..BUILDERS)
        .map(|_| {
            TestCommand::new(builder.program())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let outs: Vec<_> = children
        .into_iter()
        .map(|c| c.wait_with_output().unwrap())
        .collect();
    let failed: Vec<String> = outs
        .iter()
        .filter(|o| !o.status.success())
        .map(err)
        .collect();
    assert!(
        failed.is_empty(),
        "{} of {BUILDERS} concurrent builders failed: {failed:?}",
        failed.len()
    );
    assert_eq!(out(&run(&made, &["--version"])), "0\n");
}

/// A stand-in whose file is replaced while it starts (a second build publishing the same tool by a rename, as `./dev` does)
/// still reads its own script: the running program is the old file, whatever the path now names. Run 8327's wrapper test on
/// Linux, after its install race was fixed: `cannot read its script .../paddock-dev-test-host (deleted).stand-in.json` (exit 70)
/// in 6 of 300 runs, because the stand-in read its script through the path `current_exe` gave for a replaced file.
#[cfg(unix)]
#[test]
fn a_stand_in_replaced_while_it_starts_still_reads_its_own_script() {
    let s = Scratch::new();
    let out_dir = s.work().join("bin");
    std::fs::create_dir_all(&out_dir).unwrap();
    let tool_path = out_dir.join("tool");
    let tool = StandIn::new(&s.work(), "tool").answers(Actions::new().stdout("ok"));
    // A bounded number of replacements (each writes the 1 MB program): 20 failed 10 of 30 Linux runs before the fix; an endless
    // publisher wrote gigabytes a run and stalled a local Linux container for a minute.
    let mut publishing = Actions::new()
        .installs(&tool_path.to_string_lossy(), &tool)
        .writes(&s.work().join("ready"), "");
    for _ in 0..20 {
        publishing = publishing.installs(&tool_path.to_string_lossy(), &tool);
    }
    let publisher = StandIn::new(&s.work(), "publisher")
        .answers(publishing)
        .install()
        .unwrap();
    let mut publisher = TestCommand::new(publisher.program()).spawn().unwrap();
    wait_until("the publisher's first install", || {
        s.work().join("ready").try_exists().unwrap()
    });
    let (mut starts, mut failed) = (0, Vec::new());
    // Start the tool while the publisher replaces it, and once more after it has ended.
    loop {
        let publishing = matches!(publisher.try_wait(), Ok(None));
        let o = run(&tool_path, &[]);
        starts += 1;
        if o.status.code() != Some(0) || out(&o) != "ok\n" {
            failed.push(format!("exit {:?}: {}", o.status.code(), err(&o)));
        }
        if !publishing {
            break;
        }
    }
    assert!(publisher.wait().unwrap().success(), "the publisher failed");
    assert!(
        failed.is_empty(),
        "{} of {starts} starts failed while the file was replaced: {:?}",
        failed.len(),
        failed.first()
    );
}

#[test]
fn a_sleep_over_the_cap_is_refused_at_install_wherever_it_hides() {
    use paddock_testkit::MAX_SLEEP;
    let s = Scratch::new();
    // clock: data — a sleep one second over the cap: the install refuses it
    let long = MAX_SLEEP + Duration::from_secs(1);
    assert!(
        StandIn::new(&s.work(), "ok")
            .sleeps(MAX_SLEEP)
            .install()
            .is_ok(),
        "the cap itself is allowed"
    );
    let default = StandIn::new(&s.work(), "a")
        .sleeps(long)
        .install()
        .unwrap_err();
    assert!(default.to_string().contains("over the cap"), "{default}");
    let in_case = StandIn::new(&s.work(), "b")
        .when_args(&["x"], Actions::new().sleeps(long))
        .install();
    assert!(in_case.is_err(), "a case counts");
    let repeated = StandIn::new(&s.work(), "c")
        .answers(Actions::new().repeats(&Actions::new().sleeps(long)))
        .install();
    assert!(repeated.is_err(), "a repeat counts");
    let nested = StandIn::new(&s.work(), "d")
        .answers(Actions::new().installs("x", &StandIn::new(&s.work(), "inner").sleeps(long)))
        .files();
    assert!(nested.is_err(), "an installed program counts");
}

#[test]
fn burn_and_repeat_end_at_the_cap_and_say_so() {
    let s = Scratch::new();
    let burn = StandIn::new(&s.work(), "burn")
        .answers(Actions::new().burns_cpu())
        .install()
        .unwrap();
    let repeat = StandIn::new(&s.work(), "rep")
        .answers(Actions::new().repeats(&Actions::new().sleeps(Duration::from_millis(20)))) // clock: data — the stand-in program's own sleep step
        .install()
        .unwrap();
    for p in [&burn, &repeat] {
        // The cap is two minutes; the variable lowers it so the control can run.
        let o = TestCommand::new(p.program())
            .env("PADDOCK_STAND_IN_CAP_MS", "300")
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(70), "{}", err(&o));
        assert!(err(&o).contains("cap of two minutes"), "{}", err(&o));
    }
}

#[test]
fn a_single_file_program_written_to_a_path_runs_and_replaces_one_that_is_there() {
    let s = Scratch::new();
    let path = s
        .work()
        .join(format!("tool{}", std::env::consts::EXE_SUFFIX));
    StandIn::new(&s.work(), "tool")
        .stdout("one")
        .write_single_file(&path)
        .unwrap();
    assert_eq!(out(&run(&path, &[])), "one\n");
    StandIn::new(&s.work(), "tool")
        .stdout("two")
        .write_single_file(&path)
        .unwrap();
    assert_eq!(out(&run(&path, &[])), "two\n");
}

#[test]
fn a_literal_with_braces_reaches_the_output_unchanged_through_a_template_method() {
    let s = Scratch::new();
    let text = r#"{"path":"C:\{x}\y"}"#;
    let p = StandIn::new(&s.work(), "tool")
        .answers(Actions::new().stdout_with(&paddock_testkit::template_literal(text)))
        .install()
        .unwrap();
    assert_eq!(out(&run(p.program(), &[])), format!("{text}\n"));
}

/// On macOS every installed stand-in is a file of its own, never a hard link of the kit's binary. syspolicyd scans a provenance-tagged
/// program when it starts; when the path it scans is gone (another test removed its scratch, and with it its link of the same inode)
/// it ends a process that shares the inode with SIGKILL ("Unable (errno: 2) to read file", "Terminating process due to Malware
/// rejection"). Stress on the Mac mini, 16 to 24 workers: hard links whose folders are removed, 14 kills in 26,000 starts; copies,
/// 0 in 26,000 (docs/lessons.md, "A removed hard link of a program gets its siblings killed on macOS").
#[cfg(target_os = "macos")]
#[test]
fn on_macos_an_installed_stand_in_shares_its_file_with_no_other() {
    use std::os::unix::fs::MetadataExt;
    let s = Scratch::new();
    let a = StandIn::new(&s.work().join("a"), "curl");
    let b = StandIn::new(&s.work().join("b"), "curl");
    std::fs::create_dir_all(s.work().join("a")).unwrap();
    std::fs::create_dir_all(s.work().join("b")).unwrap();
    let (a, b) = (a.install().unwrap(), b.install().unwrap());
    let (ma, mb) = (
        std::fs::metadata(a.program()).unwrap(),
        std::fs::metadata(b.program()).unwrap(),
    );
    assert_eq!(
        ma.nlink(),
        1,
        "{} is a hard link of another file",
        a.program().display()
    );
    assert_ne!(ma.ino(), mb.ino(), "two installs share one file");
    // Each copy still runs.
    assert_eq!(run(b.program(), &[]).status.code(), Some(0));
}
