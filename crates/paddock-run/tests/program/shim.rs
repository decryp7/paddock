//! The shim through the real binary: `run` called as `cargo` finds a stand-in tool further along PATH, runs it with
//! the same arguments, streams and exit code, and records the run (user decision 77). Unix only: the links are symlinks and the
//! stand-in tools are shell scripts.
#![cfg(unix)]

use crate::procutil::*;
use paddock_testkit::TestCommand;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

/// A shims folder (written by `run front install`), a folder with the stand-in `cargo`, and a project folder with a `.git`.
struct Rig {
    w: World,
    shims: PathBuf,
    proj: PathBuf,
}

/// The stand-in `cargo`: prints what it was given and what the shim told it, then waits for the flag file when `WAIT_FLAG` is set.
const STAND_IN: &str = concat!(
    "#!/bin/sh\necho \"real-cargo $*\"\necho \"held=${DEVKIT_RUN_HELD:-none}\"\nif [ -n \"$WAIT_FLAG\" ]; then ",
    crate::wait_flag_loop!("$WAIT_FLAG", "${WAIT_FLAG%/*}"),
    "; fi\n",
    r#"exit "${STAND_EXIT:-0}"
"#
);

/// A stand-in that nobody releases ends by itself within a minute (looks of a tenth of a second). One that is paused then is ended with the
/// test: it runs as the process that [`Held`] keeps.
const HOLD_MAX: &str = "500";

fn exe(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    paddock_testkit::exe::write_program(path, text).unwrap();
}

fn rig() -> Rig {
    let w = World::new();
    let (shims, real, proj) = (w.path("shims"), w.path("real"), w.path("proj"));
    exe(&real.join("cargo"), STAND_IN);
    std::fs::create_dir_all(proj.join(".git")).unwrap();
    let mut c = TestCommand::new(BIN);
    base_env(&mut c, &w);
    let out = c
        .args(["front", "install", shims.to_str().unwrap()])
        .args(["cargo", "npm", "npx", "node", "git"])
        .output()
        .expect("run shims install");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Rig { w, shims, proj }
}

impl Rig {
    fn path_var(&self) -> String {
        format!(
            "{}:{}:/usr/bin:/bin",
            self.shims.display(),
            self.w.path("real").display()
        )
    }

    fn command(&self, args: &[&str], env: &[(&str, &str)]) -> TestCommand {
        let mut c = TestCommand::new(self.shims.join("cargo"));
        base_env(&mut c, &self.w);
        c.current_dir(&self.proj)
            .env("PATH", self.path_var())
            .env("HOLD_MAX", HOLD_MAX)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in env {
            c.env(k, v);
        }
        c
    }

    fn start(&self, args: &[&str], env: &[(&str, &str)]) -> Guard {
        Guard {
            child: Held::start(self.command(args, env)),
            label: format!("cargo {args:?}"),
        }
    }

    /// [`Rig::run`] for programs that could start each other for ever: that is seen by the processor time they use, and not by a limit of time.
    fn run_in_a_few(&self, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
        let mut g = self.start(args, env);
        let id = paddock_proc::ProcessId::of(g.pid());
        wait_until("it ends or starts itself again and again", || {
            // A front takes the place of the one before it in the same process; one call takes a few hundredths of a second.
            let cpu = id.and_then(paddock_proc::tree_progress);
            if cpu.is_some_and(|p| p.cpu_micros > 10_000_000) {
                id.map(paddock_proc::kill_tree);
                panic!("the fronts start each other");
            }
            g.child.ended().is_some()
        });
        Rig::ended(g)
    }

    /// Runs the shim to its end: (exit code, stdout, stderr).
    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
        Rig::ended(self.start(args, env))
    }

    fn ended(mut g: Guard) -> (i32, String, String) {
        let st = g.finish();
        let (mut o, mut e) = (String::new(), String::new());
        if let Some(mut s) = g.child.stdout.take() {
            let _ = s.read_to_string(&mut o);
        }
        if let Some(mut s) = g.child.stderr.take() {
            let _ = s.read_to_string(&mut e);
        }
        (st.code().unwrap_or(-1), o, e)
    }
}

#[test]
fn a_stand_in_tool_is_found_past_the_shim_folder_and_gets_the_same_arguments() {
    let r = rig();
    let (code, out, err) = r.run(&["build", "--release", "-p", "x y"], &[]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("real-cargo build --release -p x y"), "{out}");
    assert!(
        err.is_empty(),
        "the shim adds nothing to the tool's standard error when nothing waits: {err}"
    );
}

#[test]
fn the_exit_code_of_the_tool_is_the_exit_code_of_the_shim() {
    let r = rig();
    for want in [0, 1, 7, 101] {
        let (code, _, err) = r.run(&["test"], &[("STAND_EXIT", &want.to_string())]);
        assert_eq!(code, want, "{err}");
    }
}

#[test]
fn standard_input_reaches_the_tool_untouched() {
    let r = rig();
    exe(&r.w.path("real/cargo"), "#!/bin/sh\ncat\n");
    let mut c = r.command(&["x"], &[]);
    c.stdin(Stdio::piped());
    let mut g = Guard {
        child: Held::start(c),
        label: "cargo with stdin".into(),
    };
    g.child
        .stdin
        .take()
        .unwrap()
        .write_all(b"typed input\n")
        .unwrap();
    assert!(g.finish().success());
    let mut o = String::new();
    g.child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut o)
        .unwrap();
    assert_eq!(o, "typed input\n");
}

#[test]
fn no_real_tool_on_the_path_is_said_with_the_next_step_and_exit_127() {
    let r = rig();
    let (code, _, err) = r.run(&["x"], &[("PATH", &r.shims.display().to_string())]);
    assert_eq!(code, 127, "{err}");
    assert!(
        err.contains("no real `cargo`") && err.contains("Next:"),
        "{err}"
    );
}

/// Two builds of the front in two folders, as an update leaves them: neither is the other's file, so each took the other for the real tool
/// and they started each other for ever.
#[test]
fn two_builds_of_the_front_find_the_real_tool_past_each_other() {
    let r = rig();
    let older = r.w.path("older/cargo");
    std::fs::create_dir_all(older.parent().unwrap()).unwrap();
    std::fs::copy(BIN, &older).unwrap();
    let mut bytes = std::fs::OpenOptions::new()
        .append(true)
        .open(&older)
        .unwrap();
    bytes.write_all(b"1").unwrap();
    drop(bytes);
    let fronts = format!("{}:{}", r.shims.display(), r.w.path("older").display());
    let with_tool = format!("{fronts}:{}", r.w.path("real").display());
    for env in [
        &[("STAND_EXIT", "7")][..],
        &[("STAND_EXIT", "7"), ("DEVKIT_FRONT", "off")],
    ] {
        let on = |path| [&[("PATH", path)], env].concat();
        let (code, out, err) = r.run_in_a_few(&["build"], &on(&with_tool));
        assert_eq!(code, 7, "{env:?}: {out}{err}");
        assert_eq!(out.matches("real-cargo build").count(), 1, "{out}");
        // Nothing but fronts: it ends, and says where it looked.
        let (code, _, err) = r.run_in_a_few(&["build"], &on(&fronts));
        assert_eq!(code, 127, "{env:?}: {err}");
        for folder in fronts.split(':') {
            assert!(err.contains(folder), "{folder}: {err}");
        }
    }
}

/// Links on PATH lead to folders whose names hold the character that separates the folders of a list: no front could tell the next one of
/// itself, and the two started each other for ever.
#[test]
fn a_front_that_the_next_one_cannot_be_told_of_starts_nothing() {
    let r = rig();
    let mut path = String::new();
    for (link, odd) in [("one", "a:b"), ("two", "c:d")] {
        let (link, odd) = (r.w.path(link), r.w.path(odd));
        std::fs::create_dir_all(&odd).unwrap();
        std::fs::copy(BIN, odd.join("cargo")).unwrap();
        std::os::unix::fs::symlink(&odd, &link).unwrap();
        path += &format!("{}:", link.display());
    }
    path += &r.w.path("real").display().to_string();
    for front in ["on", "off"] {
        let env = [("PATH", path.as_str()), ("DEVKIT_FRONT", front)];
        let (code, out, err) = r.run_in_a_few(&["build"], &env);
        assert_eq!(code, 126, "{front}: {out}{err}");
        assert_eq!(out, "", "{front}");
        assert!(err.contains("`cargo` was not started"), "{front}: {err}");
        assert!(err.contains("a:b/cargo") && err.contains("Next: "), "{err}");
    }
}

#[test]
fn the_shim_is_among_the_running_steps_and_hands_the_tool_the_held_marker() {
    let r = rig();
    let flag = r.w.flag();
    let on = [
        ("WAIT_FLAG", flag.to_str().unwrap()),
        ("DEVKIT_RECORD", "1"),
    ];
    let mut g = r.start(&["build"], &on);
    wait_until("the shim runs", || r.w.running() == 1);
    r.w.release();
    assert!(g.finish().success());
    let mut o = String::new();
    g.child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut o)
        .unwrap();
    let held = o
        .lines()
        .find_map(|l| l.strip_prefix("held="))
        .unwrap_or("");
    assert!(
        held.contains(&format!(":{}-", g.pid())),
        "DEVKIT_RUN_HELD names the shim by its pid and its start: {o}"
    );
    wait_until("it is shown no longer", || r.w.running() == 0);
}

#[test]
fn a_nested_shim_is_a_part_of_its_step_and_records_nothing() {
    let r = rig();
    let (flag, out) = (r.w.flag(), r.w.path("out"));
    let hold = run_env(
        &r.w,
        &hold_args("H", flag.to_str().unwrap(), out.to_str().unwrap()),
        &[],
    );
    wait_until("H runs", || r.w.running() == 1);
    let start = paddock_proc::ProcessId::of(hold.pid())
        .expect("H runs")
        .started()
        .as_micros();
    let marker = format!("run-1:{}-{start}", hold.pid());
    // A step of a tree from before the marks held a start.
    let before = format!("run-1:{}", hold.pid());
    for (name, value) in [
        ("DEVKIT_RUN_HELD", &marker),
        (paddock_run::runner::HELD_BEFORE, &before),
    ] {
        let (code, o, err) = r.run(&["check"], &[(name, value), ("DEVKIT_RECORD", "1")]);
        assert_eq!(code, 0, "{err}");
        assert!(o.contains("real-cargo check"), "{o}");
        assert_eq!(
            o.contains(&format!("held={marker}")),
            name == "DEVKIT_RUN_HELD",
            "the marker passes through unchanged: {o}"
        );
        assert_eq!(
            typed(&r),
            [""; 0],
            "{name}: a nested run is part of its holder's run"
        );
    }
    // A shell that a step left behind keeps the mark, and another program has the step's number by now: this command is its own step.
    let handed_on = format!("run-1:{}-{}", hold.pid(), start - 3_600_000_000);
    for (n, stale) in [handed_on, before].iter().enumerate() {
        let env = [("DEVKIT_RUN_HELD", stale.as_str()), ("DEVKIT_RECORD", "1")];
        let (code, o, err) = r.run(&["check"], &env);
        assert_eq!(code, 0, "{err}");
        assert!(!o.contains(stale), "{o}");
        assert_eq!(ends(&r, n + 1).len(), n + 1, "{stale} is no step that runs");
    }
    r.w.release();
}

#[test]
fn a_project_marker_or_the_switch_runs_the_tool_with_no_record() {
    let r = rig();
    let (code, o, err) = r.run(&["a"], &[("DEVKIT_FRONT", "off"), ("DEVKIT_RECORD", "1")]);
    assert_eq!((code, o.contains("held=none")), (0, true), "{err}\n{o}");
    // The marker in the project folder.
    std::fs::write(r.proj.join(".devkit-front-off"), "").unwrap();
    let (code, _, err) = r.run(&["b"], &[("DEVKIT_RECORD", "1")]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(typed(&r), [""; 0]);
}

#[test]
fn the_installer_never_replaces_a_file_it_did_not_write() {
    let w = World::new();
    let dir = w.path("shims");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("npm"), "mine").unwrap();
    let mut c = TestCommand::new(BIN);
    base_env(&mut c, &w);
    let out = c
        .args(["front", "install", dir.to_str().unwrap()])
        .output()
        .expect("run");
    assert_eq!(
        out.status.code(),
        Some(78),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::fs::read_to_string(dir.join("npm")).unwrap(), "mine");
    assert_eq!(
        std::fs::read_dir(&dir).unwrap().count(),
        1,
        "all or nothing"
    );
    std::fs::remove_file(dir.join("npm")).unwrap();
    let install = || {
        let mut c = TestCommand::new(BIN);
        base_env(&mut c, &w);
        c.args(["front", "install", dir.to_str().unwrap()])
            .output()
            .expect("run")
    };
    assert!(install().status.success());
    let again = install();
    assert!(
        String::from_utf8_lossy(&again.stdout).contains("cargo: already"),
        "{}",
        String::from_utf8_lossy(&again.stdout)
    );
}

/// The names of the folder that are not there for this case run the real tool all the same (design: what may go wrong with the copy).
#[test]
fn a_pruned_half_written_or_older_front_does_not_stand_in_the_tools_way() {
    let r = rig();
    let through_path = |env: &[(&str, &str)]| {
        let mut c = TestCommand::new("/bin/sh");
        base_env(&mut c, &r.w);
        c.current_dir(&r.proj)
            .env("PATH", r.path_var())
            .args(["-c", "cargo build"]);
        for (k, v) in env {
            c.env(k, v);
        }
        let out = c.output().unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };
    // Older than the repository: a setting it does not know is left alone.
    let (code, said) = through_path(&[("DEVKIT_RUN_OF_TOMORROW", "1")]);
    assert!(
        code == Some(0) && said.contains("real-cargo build"),
        "{code:?} {said}"
    );
    // Half written: what was being made has no name on PATH.
    std::fs::write(r.shims.join(".front-new-1"), "cut").unwrap();
    assert!(through_path(&[]).1.contains("real-cargo build"));
    // Pruned: the copy is gone, so every name leads nowhere and the search goes past it.
    let copy = std::fs::read_link(r.shims.join("cargo")).unwrap();
    assert!(
        copy.parent().is_some_and(|p| p.as_os_str().is_empty()),
        "the copy lies in the folder: {copy:?}"
    );
    std::fs::remove_file(r.shims.join(copy)).unwrap();
    let (code, said) = through_path(&[]);
    assert!(
        code == Some(0) && said.contains("real-cargo build") && said.contains("held=none"),
        "{code:?} {said}"
    );
}

/// Nothing that keeps the record from being made reaches the typed command: it starts, and its own exit code comes back.
#[test]
fn a_record_that_cannot_be_made_costs_the_command_nothing() {
    let r = rig();
    // A file that is opened and never answers, as on a disk that is gone: the open waits for the other side, which never comes.
    let never_answers = |at: &Path| {
        let made = paddock_proc::command("mkfifo").arg(at).status();
        assert!(made.unwrap().success());
    };
    let log = r.w.path("silent");
    never_answers(&log);
    let own_settings = r.shims.join(paddock_run::testing::FRONT_SETTINGS);
    let build = |env: &[(&str, &str)]| {
        let (code, out, err) = r.run(&["build"], env);
        assert_eq!(code, 7, "{env:?}: {err}");
        assert!(out.contains("real-cargo build"), "{env:?}: {out}");
        assert_eq!(err, "", "who reads the errors finds only the command's");
        assert!(ended(&r).is_empty(), "the control: its record waits");
    };
    let on = [("DEVKIT_RECORD", "1"), ("STAND_EXIT", "7")];
    build(&[on[0], on[1], ("DEVKIT_RUN_LOG_FILE", log.to_str().unwrap())]);
    let_go_on(&r, &log);
    std::fs::remove_dir_all(r.w.path("dev-targets/runs")).unwrap();
    let settings = std::fs::read(&own_settings).unwrap();
    std::fs::remove_file(&own_settings).unwrap();
    never_answers(&own_settings);
    build(&on);
    let_go_on(&r, &own_settings);
    std::fs::remove_file(&own_settings).unwrap();
    std::fs::write(&own_settings, settings).unwrap();
}

/// A full disk: every write of the front fails, and only of the front (the tool prints into a pipe).
#[test]
fn a_full_disk_costs_the_command_its_record_only() {
    let r = rig();
    let build = |before: &str| {
        let mut c = TestCommand::new("/bin/sh");
        base_env(&mut c, &r.w);
        c.current_dir(&r.proj)
            .env("F", &r.shims)
            .env("PATH", r.path_var())
            .env("DEVKIT_RECORD", "1")
            .env("STAND_EXIT", "7")
            .args(["-c", &format!("{before}exec \"$F/cargo\" build")]);
        let done = c.output().unwrap();
        let out = String::from_utf8_lossy(&done.stdout);
        assert_eq!(done.status.code(), Some(7), "{out}");
        assert!(out.contains("real-cargo build"), "{out}");
        wait_until("the helper has ended", || {
            leaked_in(r.w.dir.path()).is_empty()
        });
        !ended(&r).is_empty()
    };
    assert!(!build("trap '' XFSZ; ulimit -f 0; "), "the disk was full");
    // The control: the same call is on record when the disk takes it.
    assert!(build(""));
}

/// A line of a shell in which `$F` is the folder of the front, with a stand-in `cargo` that runs `tool`. A front is called by its whole path, so
/// that the world sees a helper that is left (it looks at command lines).
fn in_a_shell(r: &Rig, tool: &str, line: &str) -> TestCommand {
    exe(&r.w.path("real/cargo"), tool);
    let mut c = TestCommand::new("/bin/sh");
    base_env(&mut c, &r.w);
    c.current_dir(&r.proj)
        .env("F", &r.shims)
        .env("PATH", r.path_var())
        .env("DEVKIT_RECORD", "1")
        .args(["-c", line]);
    c
}

/// The tool takes the front's place: it is the very process that was typed, with the same parent and in the same group. So a stop, a pause, a
/// closed window and a question at the terminal reach it as they would without a front.
#[test]
fn the_tool_takes_the_place_of_the_front() {
    let r = rig();
    let tool = "#!/bin/sh\necho tool $$ $PPID $(ps -o pgid= -p $$)\n";
    exe(&r.w.path("real/git"), tool);
    for name in ["cargo", "git"] {
        // The input is no terminal, as for a tool in a script.
        let line = format!(
            "\"$F/{name}\" status </dev/null & echo shell $! $$ $(ps -o pgid= -p $$); wait $!"
        );
        let out = in_a_shell(&r, tool, &line).output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        let of = |who: &str| {
            said.lines()
                .find_map(|l| l.strip_prefix(who))
                .unwrap_or("?")
        };
        assert_eq!(of("tool "), of("shell "), "{name}: {said}");
    }
}

/// A tool that waits for all its children waits for none that it did not start.
#[test]
fn the_tool_has_no_child_that_it_did_not_start() {
    let r = rig();
    // -1: it has none. 0: it has one, which runs.
    let tool = "#!/usr/bin/perl\nprint 'children: ', waitpid(-1, 1);\n";
    let out = in_a_shell(&r, tool, r#"exec "$F/cargo" build"#)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "children: -1");
    assert_eq!(ends(&r, 1), [0], "the control: a helper was there");
}

/// A signal that means something to the tool alone (`kill -USR1` turns node's inspector on).
#[test]
fn a_signal_of_the_tools_own_reaches_the_tool() {
    let r = rig();
    let tool = concat!(
        "#!/bin/sh\ntrap 'exit 6' USR1\n: > \"$READY\"\n",
        crate::wait_flag_loop!("$WAIT_FLAG", "${WAIT_FLAG%/*}"),
        "\nexit 9\n"
    );
    let line =
        r#""$F/cargo" build & while [ ! -e "$READY" ]; do sleep 0.1; done; kill -USR1 $!; wait $!"#;
    let mut c = in_a_shell(&r, tool, line);
    c.env("READY", r.w.path("ready"))
        .env("WAIT_FLAG", r.w.flag())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut g = Guard {
        child: Held::start(c),
        label: "a cargo with a signal of its own".into(),
    };
    assert_eq!(g.finish().code(), Some(6));
}

/// `nohup cargo build &`, and a script that ignores a signal: what the caller told the tool to ignore stays ignored.
#[test]
fn a_signal_that_the_caller_ignores_is_ignored_by_the_tool() {
    let r = rig();
    let tool = "#!/bin/sh\nkill -HUP $$\nkill -INT $$\necho lived\n";
    let said = |before: &str| {
        let line = format!("{before}exec \"$F/cargo\" build");
        let out = in_a_shell(&r, tool, &line).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert_eq!(said("trap '' HUP INT; "), "lived\n");
    // The control: without it the signal ends the tool.
    assert_eq!(said(""), "");
}

/// What a program finds when it starts and Rust's own start-up changes before any code of ours runs: a closed pipe that is ignored, a stream
/// that is closed. And the name it was called by.
#[test]
fn the_tool_finds_what_the_caller_left() {
    let r = rig();
    // A program and no script: the system opens a script in the first closed stream, and tells it the name of its file.
    let real = r.w.path("real/cargo");
    std::fs::remove_file(&real).unwrap();
    std::os::unix::fs::symlink("/bin/sh", &real).unwrap();
    let said = |line: &str| {
        let mut c = TestCommand::new("/bin/sh");
        base_env(&mut c, &r.w);
        let asks = concat!(
            r#"for n in 0 1; do if [ -e /dev/fd/$n ]; then echo open >&2; else echo closed >&2; fi; done; "#,
            "kill -PIPE $$; echo lived >&2"
        );
        c.env("F", r.shims.join("cargo"))
            .env("R", &real)
            .env("T", asks)
            .env("PATH", r.path_var())
            .args(["-c", line]);
        String::from_utf8_lossy(&c.output().unwrap().stderr).replace('\n', " ")
    };
    for (left, finds) in [
        ("trap '' PIPE; exec PROGRAM <&- >&-", "closed closed lived "),
        ("exec PROGRAM </dev/null", "open open "),
    ] {
        for program in [r#""$R""#, r#""$F""#] {
            let line = left.replace("PROGRAM", &format!("{program} -c \"$T\""));
            assert_eq!(said(&line), finds, "{line}");
        }
    }
    assert_eq!(said("cargo -c 'echo $0 >&2'"), "cargo ");
    // Called by a path it is told its own: one that looks beside itself for its files must not find the front's.
    let own = said(r#""$F" -c 'echo $0 >&2'"#);
    assert_eq!(Path::new(own.trim()), real);
}

/// A tool that ends at once has ended before a helper with much to let go of could look at it, so the front waits for the look.
#[test]
fn a_tool_that_ends_at_once_is_on_record_with_its_exit_code() {
    let r = rig();
    let real = r.w.path("real/cargo");
    std::fs::remove_file(&real).unwrap();
    std::os::unix::fs::symlink("/usr/bin/false", &real).unwrap();
    // The caller's open files are the tool's too, and the helper closes them before anything else.
    let caller = concat!(
        "use Fcntl; my @all; for (1..9000) { open(my $f, '<', '/dev/null') or die $!; fcntl($f, F_SETFD, 0); push @all, $f } ",
        "exec $ENV{FRONT}, 'build'"
    );
    // A look can be late on a busy machine, so a call may have none. Without the wait none has one, however many there are.
    for calls in 1.. {
        assert!(
            calls <= 100,
            "{} of 100 records have an exit code",
            ended(&r).len()
        );
        let mut c = TestCommand::new("/bin/sh");
        base_env(&mut c, &r.w);
        c.env("FRONT", r.shims.join("cargo"))
            .env("CALLER", caller)
            .env("PATH", r.path_var())
            .env("DEVKIT_RECORD", "1")
            .args(["-c", r#"ulimit -n 10000 && exec perl -e "$CALLER""#]);
        let out = c.output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{said}");
        wait_until("the helper has ended", || {
            leaked_in(r.w.dir.path()).is_empty()
        });
        if ended(&r).len() >= 3 {
            break;
        }
    }
}

/// Who looks for a program by the words of its command finds the program alone: `pkill -f server.js` would end the helper with it, and its
/// record had no end.
#[test]
fn a_search_by_the_words_of_the_command_finds_the_tool_alone() {
    let r = rig();
    let lines = |of: &str| {
        let mut all = paddock_proc::command("ps");
        let out = all.args(["-A", "-o", "args="]).output().unwrap();
        let all = String::from_utf8_lossy(&out.stdout).into_owned();
        let all = all.lines().filter(|l| l.contains(of));
        all.map(str::to_string).collect::<Vec<_>>()
    };
    let word = r.w.path("server.js");
    let mut g = r.start(
        &["run", word.to_str().unwrap()],
        &[
            ("DEVKIT_RECORD", "1"),
            ("WAIT_FLAG", r.w.flag().to_str().unwrap()),
        ],
    );
    let shims = r.shims.to_str().unwrap();
    wait_until("the helper is there, under the name of the tool", || {
        lines(shims).iter().any(|l| l.trim_end().ends_with("cargo"))
    });
    // Between its fork and its exec a new process still shows the command line of the tool that started it.
    let tool = r.w.path("real").join("cargo");
    paddock_testkit::wait::wait_for_seen("the tool alone has the word", || {
        match &lines(word.to_str().unwrap())[..] {
            [one] if one.contains(tool.to_str().unwrap()) => Ok(()),
            found => Err(found.to_vec()),
        }
    });
    r.w.release();
    assert!(g.finish().success());
}

/// A shell stops its loop at a Ctrl-C only when it sees that the command died by the signal.
#[test]
fn a_tool_that_a_signal_ends_has_ended_by_that_signal() {
    use std::os::unix::process::ExitStatusExt;
    let r = rig();
    let out = in_a_shell(&r, "#!/bin/sh\nkill -TERM $$\n", r#"exec "$F/cargo" build"#)
        .output()
        .unwrap();
    assert_eq!(out.status.signal(), Some(15), "{:?}", out.status);
    assert_eq!(ends(&r, 1), [143]);
}

/// Whoever ends the front has ended the tool: nobody waits for that tool any more.
#[test]
fn a_front_that_is_killed_leaves_no_tool_behind() {
    let r = rig();
    let pidfile = r.w.path("tool.pid");
    exe(
        &r.w.path("real/cargo"),
        concat!(
            "#!/bin/sh\necho $$ > \"$PIDFILE\"\n",
            crate::wait_flag_loop!("$WAIT_FLAG", "${WAIT_FLAG%/*}"),
            "\n"
        ),
    );
    let flag = r.w.flag();
    let env = [
        ("WAIT_FLAG", flag.to_str().unwrap()),
        ("PIDFILE", pidfile.to_str().unwrap()),
    ];
    let mut g = r.start(&["build"], &env);
    let tool = paddock_testkit_start::recorded::read_pid_file(&pidfile, "the tool");
    let tool = tool.expect_running("the tool");
    let _ = paddock_proc::end(paddock_proc::ProcessId::of(g.pid()).unwrap());
    assert_eq!(g.finish().code(), None, "it was killed");
    wait_until("the tool ends too", || tool.has_ended());
}

/// Whatever pauses a tool does not end it. This one pauses itself, and a helper of its own lets it go on when the file is there, after 40 s at
/// the latest. It says so until the tool goes on: macOS loses a CONT that comes at the moment of the stop, also with no front at all (362 of
/// 19,992 plain shells under load, each freed by a second one), and this test stood still once in 600 runs.
#[test]
fn a_paused_tool_is_not_an_ended_one() {
    let r = rig();
    let tool = r#"#!/bin/sh
(i=0; while [ ! -e "$GO" ] && [ $i -lt 400 ]; do sleep 0.1; i=$((i+1)); done
while [ ! -e "$GO.on" ] && [ $i -lt 500 ]; do kill -CONT $$; sleep 0.1; i=$((i+1)); done) &
kill -STOP $$
echo > "$GO.on"
wait
exit 3
"#;
    let mut c = in_a_shell(&r, tool, r#"exec "$F/cargo" build"#);
    c.env("GO", r.w.flag());
    c.stdout(Stdio::null()).stderr(Stdio::null());
    let mut g = Guard {
        child: Held::start(c),
        label: "a cargo that is paused".into(),
    };
    let id = paddock_proc::ProcessId::of(g.pid()).expect("it runs");
    assert!(
        paddock_testkit_start::wait_state(id, HANG_GUARD, |s| s == paddock_proc::RunState::Stopped),
        "the control: it was paused"
    );
    assert!(ended(&r).is_empty(), "paused is not ended");
    r.w.release();
    assert_eq!(g.finish().code(), Some(3));
    assert_eq!(ends(&r, 1), [3]);
}

/// Where nothing is recorded, nothing is beside the tool and no file of ours is opened. The disk of the log is silent, so whatever opened it
/// would still be there; that one with a record does is the test below.
#[test]
fn without_a_record_nothing_is_beside_the_tool() {
    let r = rig();
    let log = r.w.path("silent");
    let made = paddock_proc::command("mkfifo").arg(&log).status();
    assert!(made.unwrap().success());
    let mut c = in_a_shell(&r, "#!/bin/sh\nexit 3\n", r#"exec "$F/cargo" build"#);
    c.env("DEVKIT_RECORD", "0").env("DEVKIT_RUN_LOG_FILE", &log);
    assert_eq!(c.status().unwrap().code(), Some(3));
    let left = leaked_in(r.w.dir.path());
    if !left.is_empty() {
        let_go_on(&r, &log);
    }
    assert!(left.is_empty(), "{left:?}");
}

/// A record that waits for its disk keeps nothing of the caller's open: who reads the tool's output sees its end when the tool ends.
#[test]
fn a_record_that_stalls_holds_no_stream_of_the_caller() {
    let r = rig();
    let log = r.w.path("silent");
    let made = paddock_proc::command("mkfifo").arg(&log).status();
    assert!(made.unwrap().success());
    // The third stream too: a script's own pipe.
    let line = r#""$F/cargo" build 3>&1 >/dev/null 2>&1"#;
    let mut c = in_a_shell(&r, "#!/bin/sh\necho third >&3\n", line);
    c.env("DEVKIT_RUN_LOG_FILE", &log);
    let out = c.output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "third\n");
    // The control: the record was still waiting for its disk.
    assert!(ended(&r).is_empty());
    let_go_on(&r, &log);
    assert_eq!(ends(&r, 1), [0]);
}

/// Runs `run -- sh -c line` with `silent` as a file that is opened and never answers, made before or by the command itself, and gives its errors.
/// The step has to end by itself: after 50 s the file answers, and the test fails.
fn a_step_with_a_silent_file(r: &Rig, silent: &Path, line: &str, env: &[(&str, &str)]) -> String {
    let (ended, wait) = std::sync::mpsc::channel();
    let file = silent.to_path_buf();
    let answers = std::thread::spawn(move || {
        // clock: data — conformance: expiry-under-test — the step must end in this time (it was 70 s and more); else the disk answers, so the test ends
        let by_itself = wait.recv_timeout(Duration::from_secs(50)).is_ok();
        // Whoever waits for the file goes on, and whoever comes later finds a plain one.
        let open = std::fs::File::options().read(true).write(true).open(&file);
        std::fs::remove_file(&file).unwrap();
        drop(open.unwrap());
        by_itself
    });
    let mut c = TestCommand::new(BIN);
    base_env(&mut c, &r.w);
    c.env("SILENT", silent).envs(env.iter().copied());
    // As outside a test: the short wait is what is looked at.
    c.env_remove("DEVKIT_RUN_DISK_WAIT");
    c.args(["--name", "A", "--", "sh", "-c", line]);
    let out = c.output().unwrap();
    let _ = ended.send(());
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        answers.join().unwrap(),
        "only the disk's answer ended it: {err}"
    );
    assert_eq!(out.status.code(), Some(0), "{err}");
    err
}

/// The troubleshooting log is on a disk that never answers: it stood still until somebody read that file.
#[test]
fn a_silent_troubleshooting_log_does_not_hold_a_step() {
    let r = rig();
    let log = r.w.path("silent");
    let made = paddock_proc::command("mkfifo").arg(&log).status();
    assert!(made.unwrap().success());
    let env = [("DEVKIT_RUN_LOG_FILE", log.to_str().unwrap())];
    let err = a_step_with_a_silent_file(&r, &log, "exit 0", &env);
    assert!(
        err.contains("the troubleshooting log of this run is not whole: a write into "),
        "{err}"
    );
    // The mark that says "this step runs" waits its turn behind the log and not in the step's way. Its lock is free, so nobody is shown it.
    let marks = std::fs::read_dir(r.w.root().join("running")).unwrap();
    assert_eq!(marks.count(), 1);
}

/// The record ends without the facts of the tools, and the step after 10 s and not after 70.
#[test]
fn a_silent_file_of_facts_does_not_hold_a_step() {
    let r = rig();
    let line = format!(
        r#"mv "${0}" "$SILENT.old"; mkfifo "$SILENT"; ln -s "$SILENT" "${0}""#,
        paddock_run::programs::FACTS_FILE_VAR,
    );
    let env = [("DEVKIT_RECORD", "1")];
    let begun = Instant::now();
    let err = a_step_with_a_silent_file(&r, &r.w.path("silent"), &line, &env);
    // clock: data — it holds the command's time and the 10 s after it; a slow machine only makes it longer
    let all = begun.elapsed().as_secs_f64();
    assert!(err.contains("its end was not written within 10 s"), "{err}");
    // The 10 s are no time of the command: nowhere on the screen, and so not in the history either.
    let ran = err.split("summary: exit 0, ").nth(1).unwrap();
    let ran: f64 = ran.split(' ').next().unwrap().parse().unwrap();
    // It is shown in tenths: 0.06 s are "0.1 s".
    assert!(ran - 0.05 + 10.0 <= all, "{ran} s of {all} s: {err}");
}

/// What a step teaches the next one is not worth waiting for.
#[test]
fn a_silent_history_does_not_hold_a_step() {
    let r = rig();
    let history = r.w.root().join("history.tsv");
    let line = r#"rm -f "$SILENT"; mkfifo "$SILENT""#;
    let env = [("DEVKIT_RUN_ROW", "tests x")];
    let err = a_step_with_a_silent_file(&r, &history, line, &env);
    assert!(
        err.contains("the troubleshooting log of this run is not whole: a write into "),
        "{err}"
    );
    let lost = "the history of what this step takes is not whole: its time: not done within 2 s";
    assert!(err.contains(lost), "{err}");
}

/// A test reads what a run wrote at its end, so for a test the run waits for a disk that is only slow.
#[test]
fn a_slow_history_is_there_after_the_end_of_a_run_that_a_test_started() {
    let r = rig();
    let history = r.w.root().join("history.tsv");
    let line = r#"mkfifo "$0""#;
    let args = [
        "--name",
        "A",
        "--",
        "sh",
        "-c",
        line,
        history.to_str().unwrap(),
    ];
    let mut g = run_env(&r.w, &args, &[("DEVKIT_RUN_ROW", "tests x")]);
    wait_until("the command has made the file", || {
        history.try_exists().unwrap()
    });
    // clock: data — conformance: expiry-under-test — longer than the 2 s that a run waits outside a test
    let ended = g.wait(Duration::from_secs(3));
    assert!(ended.is_none(), "it waited no longer: {}", g.said());
    let_go_on(&r, &history);
    assert!(g.finish().success());
    // Reading what is still the pipe would never end.
    assert!(
        paddock_testkit::path::is_file(&history),
        "not written: {}",
        g.said()
    );
    let kept = r.w.read(&history);
    assert!(
        kept.contains("tests x"),
        "{kept}, and the run said: {}",
        g.said()
    );
}

/// ssh and git ask at the terminal, whatever their input is.
#[test]
fn a_tool_with_a_pipe_as_its_input_can_ask_at_the_terminal() {
    let r = rig();
    exe(
        &r.w.path("real/cargo"),
        "#!/bin/sh\nread -r piped\necho asks > /dev/tty\nread -r typed < /dev/tty\necho \"got $piped $typed\"\n",
    );
    let (mut g, mut keys, shows) = at_a_terminal(&r, r#"echo piped | "$F/cargo" login"#);
    wait_until("the tool asks", || shows("asks"));
    keys.write_all(b"answer\n").unwrap();
    wait_until("the tool has the answer", || shows("got piped answer"));
    assert!(g.finish().success());
}

/// An agent or a server that was started with `npx` or `node` runs for days: a build below it waits for room like any other.
#[test]
fn a_build_below_a_typed_tool_waits_for_room() {
    let r = rig();
    exe(&r.w.path("real/vitest"), "#!/bin/sh\necho \"build $*\"\n");
    let line = format!("exec {BIN} --max-wait 1 --name A -- vitest a b c");
    exe(&r.w.path("real/npx"), &format!("#!/bin/sh\n{line}\n"));
    let mut c = in_a_shell(&r, "", r#""$F/npx" agent"#);
    c.env_remove("DEVKIT_RUN_ROOM")
        .env("DEVKIT_RUN_WAIT_MEMORY_GB", "4096");
    let out = c.output().unwrap();
    let (said, err) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(err.contains("no room after"), "{said}{err}");
    assert!(said.contains("build --maxWorkers=1 a b c"), "{said}{err}");
}

/// Runs `line` in a shell that has a terminal of its own: the program, what is typed there, and whether it shows a text.
fn at_a_terminal(r: &Rig, line: &str) -> (Guard, std::process::ChildStdin, impl Fn(&str) -> bool) {
    let mut c = TestCommand::new("script");
    base_env(&mut c, &r.w);
    if cfg!(target_os = "linux") {
        c.args(["-qec", line, "/dev/null"]);
    } else {
        c.args(["-q", "/dev/null", "/bin/sh", "-c", line]);
    }
    let shown = r.w.path("shown");
    c.current_dir(&r.proj)
        .env("PATH", r.path_var())
        .env("SHELL", "/bin/sh")
        .env("F", &r.shims)
        .env("WAIT_FLAG", r.w.flag())
        .env("HOLD_MAX", HOLD_MAX)
        .env("DEVKIT_RECORD", "1")
        .stdin(Stdio::piped())
        .stdout(std::fs::File::create(&shown).unwrap())
        .stderr(Stdio::null());
    let mut g = Guard {
        child: Held::start(c),
        label: format!("at a terminal: {line}"),
    };
    let keys = g.child.stdin.take().unwrap();
    let shows = move |what: &str| std::fs::read_to_string(&shown).is_ok_and(|t| t.contains(what));
    (g, keys, shows)
}

/// What a Ctrl-C at a terminal means is the tool's to say: an editor under `git commit` goes on.
#[test]
fn a_ctrl_c_at_a_terminal_is_left_to_the_tool() {
    let r = rig();
    exe(
        &r.w.path("real/cargo"),
        concat!(
            "#!/bin/sh\ntrap 'echo heard' INT\n[ -t 0 ] && echo at a terminal\n",
            crate::wait_flag_loop!("$WAIT_FLAG", "${WAIT_FLAG%/*}"),
            "\nexit 5\n"
        ),
    );
    // The shell becomes the command: some shells end by a Ctrl-C that their command took for itself.
    let (mut g, mut keys, shows) = at_a_terminal(&r, r#"exec "$F/cargo" build"#);
    wait_until("the tool runs", || shows("at a terminal"));
    keys.write_all(b"\x03").unwrap();
    wait_until("the tool hears the key", || shows("heard"));
    r.w.release();
    assert_eq!(g.finish().code(), Some(5), "its own exit code");
    assert_eq!(ends(&r, 1), [5], "the key was not for the helper either");
}

/// A helper that a tool leaves for later goes on, however the tool ended, as it does without the front.
#[test]
fn what_a_failed_tool_leaves_running_goes_on() {
    let r = rig();
    let (flag, after) = (r.w.flag(), r.w.path("after"));
    exe(
        &r.w.path("real/cargo"),
        concat!(
            "#!/bin/sh\n( ",
            crate::wait_flag_loop!("$WAIT_FLAG", "${WAIT_FLAG%/*}"),
            "; echo on > \"$AFTER\" ) >/dev/null 2>&1 &\nexit 3\n"
        ),
    );
    let env = [
        ("WAIT_FLAG", flag.to_str().unwrap()),
        ("AFTER", after.to_str().unwrap()),
    ];
    // Kept until the end: the guard of this test ends what it started together with everything below.
    let mut g = r.start(&["build"], &env);
    assert_eq!(g.finish().code(), Some(3));
    r.w.release();
    wait_until("the helper goes on", || after.try_exists().unwrap());
}

/// A front that cannot record (here: its log folder is a file) still runs the tool, and what is missing stands in the troubleshooting log.
#[test]
fn a_front_that_cannot_record_runs_the_real_tool_and_leaves_a_line() {
    let r = rig();
    let taken = r.w.path("taken");
    std::fs::write(&taken, "").unwrap();
    let env = [
        ("DEVKIT_RUN_LOGS", taken.to_str().unwrap()),
        ("DEVKIT_RECORD", "1"),
    ];
    let (code, out, err) = r.run(&["build"], &env);
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(out.contains("real-cargo build"), "{out}");
    wait_until("the missing record is told", || {
        not_on_record(&r).contains("\"SourceContext\"")
    });
}

/// The lines of the troubleshooting log about typed commands whose record is missing or lacks its end.
fn not_on_record(r: &Rig) -> String {
    let source = format!(
        "\"SourceContext\":\"{}\"",
        paddock_run::testing::NOT_RECORDED
    );
    let logs = below(&r.w.root().join("logs"));
    let lines = logs.iter().flat_map(|(_, text)| text.lines());
    lines.filter(|l| l.contains(&source)).collect()
}

/// The machine has no room for one more process: the tool runs, and that it is not on record stands in the log before it begins.
#[test]
fn a_front_that_gets_no_helper_leaves_a_line_too() {
    // SAFETY: it has no arguments and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        paddock_testkit::not_measured!("root is under no limit of processes");
    }
    if cfg!(target_os = "linux") {
        // There the limit counts threads too, and the thread that writes the line is refused as well.
        paddock_testkit::not_measured!(
            "Linux's limit of processes also takes the thread that writes the line"
        );
    }
    let r = rig();
    in_force(&r, "damaged");
    let build = |record: &str, before: &str| {
        let line = format!("{before}exec \"$F/cargo\" build");
        let mut c = in_a_shell(&r, "#!/bin/sh\necho real\n", &line);
        c.env("CLAUDE_CODE_CHILD_SESSION", "1")
            .env("DEVKIT_RECORD", record);
        let done = c.output().unwrap();
        assert_eq!(String::from_utf8_lossy(&done.stdout), "real\n");
        assert!(done.status.success());
    };
    build("1", "ulimit -u 1; ");
    let said = not_on_record(&r);
    assert!(said.contains("no helper could be started"), "{said}");
    // Nobody is left who could still write it; where nothing is recorded, nothing else is waited for.
    assert_eq!(unjudged(&r), 1);
    build("0", "ulimit -u 1; ");
    assert_eq!(unjudged(&r), 2);
    assert!(ended(&r).is_empty());
    // The control: with room for one it is on record.
    build("1", "");
    assert_eq!(ends(&r, 1), [0]);
}

/// What the installing program calls its folders reaches the front, which is told nothing by its own environment.
#[test]
fn the_front_records_where_the_program_that_installed_it_looks() {
    let r = rig();
    let mut c = r.command(&["build"], &[("DEVKIT_RECORD", "1")]);
    c.env_remove("DEVKIT_RUN_LOGS").env_remove("DEVKIT_RUN_DIR");
    let out = c.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(ends(&r, 1), [0]);
    assert_eq!(typed(&r), ["cargo build"]);
}

/// git is a front like the others, and no step is opened around it: what a hook of it starts waits and is recorded as its own.
#[test]
fn git_runs_through_the_front_and_holds_nothing() {
    let r = rig();
    exe(
        &r.w.path("real").join("git"),
        "#!/bin/sh\necho \"real-git $* held=${DEVKIT_RUN_HELD:-none}\"\n",
    );
    let mut c = TestCommand::new(r.shims.join("git"));
    base_env(&mut c, &r.w);
    let out = c
        .current_dir(&r.proj)
        .env("PATH", r.path_var())
        .args(["status"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "real-git status held=none\n"
    );
}

/// Settings that cannot be read: nobody knows whether to record. That is said once, by the command that a person typed, and not where the
/// answer changes nothing.
#[test]
fn settings_that_cannot_be_read_are_said_once_by_the_outermost_command() {
    let r = rig();
    for place in ["Library/Application Support", ".config"] {
        let file = r.w.path("home").join(place).join("devkit-run/config.toml");
        std::fs::create_dir_all(file).unwrap();
    }
    let said = |env: &[(&str, &str)]| {
        let (code, out, err) = r.run(&["build"], env);
        assert_eq!(code, 0, "{err}");
        assert!(out.contains("real-cargo build"), "{out}");
        err
    };
    let one = said(&[]);
    assert!(
        one.lines().count() == 1 && one.contains("config.toml") && one.contains("not recorded"),
        "{one}"
    );
    let own = paddock_proc::ProcessId::of(std::process::id()).unwrap();
    let held = format!("run-1:{}-{}", own.pid(), own.started().as_micros());
    let off = [
        ("DEVKIT_FRONT", "off"),
        ("DEVKIT_RECORD", "0"),
        ("CI", "1"),
        ("DEVKIT_RUN_HELD", &held),
    ];
    for env in off {
        assert_eq!(said(&[env]), "", "{env:?}");
    }
}

/// The same with a tool that starts others, each behind a front of its own: one line for all of them.
#[test]
fn settings_that_cannot_be_read_are_said_once_for_a_tool_that_starts_others() {
    let r = rig();
    for place in ["Library/Application Support", ".config"] {
        let file = r.w.path("home").join(place).join("devkit-run/config.toml");
        std::fs::create_dir_all(file).unwrap();
    }
    let real = r.w.path("real");
    exe(&real.join("cargo"), "#!/bin/sh\nnode a && node b\n");
    exe(&real.join("node"), "#!/bin/sh\necho \"real-node $1\"\n");
    let (code, out, err) = r.run(&["build"], &[]);
    assert_eq!((code, &*out), (0, "real-node a\nreal-node b\n"), "{err}");
    assert_eq!(err.matches("is not recorded").count(), 1, "{err}");
}

/// Nothing but what the install wrote was in the folder, so the folder goes too.
#[test]
fn a_remove_takes_the_front_out_again() {
    let r = rig();
    let mut c = TestCommand::new(BIN);
    base_env(&mut c, &r.w);
    let out = c
        .args(["front", "remove", r.shims.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !r.shims.try_exists().unwrap(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// The typed commands of the world that are on record to their end: the run log's path and the exit code.
fn ended(r: &Rig) -> Vec<(PathBuf, i32)> {
    below(&r.w.path("dev-targets/runs"))
        .iter()
        // One that got its name just now is found by the next look.
        .filter_map(|(p, _)| {
            let end = paddock_run::capture::read_end_of(p).ok().flatten()?;
            Some((p.clone(), end.exit))
        })
        .collect()
}

/// The exit codes of the `n` typed commands of the world, once their records are written: that is after the command, and nobody waits for it.
fn ends(r: &Rig, n: usize) -> Vec<i32> {
    wait_until("the records are written", || ended(r).len() >= n);
    ended(r).into_iter().map(|(_, exit)| exit).collect()
}

/// Lets a helper go on that waits for `fifo`, and waits until it has ended.
fn let_go_on(r: &Rig, fifo: &Path) {
    wait_until("the helper goes on", || {
        drop(std::fs::File::options().read(true).write(true).open(fifo));
        leaked_in(r.w.dir.path()).is_empty()
    });
}

/// The command lines of the typed commands of the world, as their records hold them.
fn typed(r: &Rig) -> Vec<String> {
    let runs = r.w.path("dev-targets/runs");
    below(&runs)
        .iter()
        .filter(|(p, _)| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("local-"))
        })
        .filter_map(|(_, text)| paddock_run::launch::read_local(text).command)
        .collect()
}

/// A typed command is on record with its masked line and its exit code, in the run log that `./dev runs` reads.
#[test]
fn a_typed_command_is_recorded_with_a_masked_line_and_no_output() {
    let r = rig();
    let secret = "planted-value-0001";
    // The secret also as an argument that crosses the last character the record keeps.
    let long = format!("{}{secret}", "x".repeat(985));
    let env = [
        ("DEVKIT_RECORD", "1"),
        ("PLANTED_TOKEN", secret),
        ("STAND_EXIT", "3"),
    ];
    let (code, _, err) = r.run(&["publish", secret, &long], &env);
    assert_eq!(code, 3, "{err}");
    assert_eq!(ends(&r, 1), [3]);
    let lines = typed(&r);
    let [line] = &lines[..] else {
        panic!("{lines:?}")
    };
    assert!(
        line.starts_with("cargo publish ") && line.chars().count() <= 1000,
        "{line}"
    );
    let everything = below(&r.w.path("dev-targets"));
    for (path, text) in &everything {
        assert!(!text.contains("planted"), "{}", path.display());
        assert!(
            !text.contains("real-cargo"),
            "no output: {}",
            path.display()
        );
    }
}

/// A question runs as it was typed and leaves no record; the same words without what makes them a question leave one.
#[test]
fn a_command_that_only_asks_leaves_no_record() {
    let r = rig();
    let env = [("DEVKIT_RECORD", "1"), ("STAND_EXIT", "3")];
    let (code, out, _) = r.run(&["metadata", "--no-deps"], &env);
    assert_eq!(code, 3);
    assert!(out.contains("real-cargo"), "{out}");
    // The later one's record is there, so one of the question would be too.
    r.run(&["metadata", "--offline"], &env);
    assert_eq!(ends(&r, 1), [3]);
    wait_until("no helper writes any more", || {
        leaked_in(r.w.dir.path()).is_empty()
    });
    assert_eq!(typed(&r), ["cargo metadata --offline"]);
}

/// Of git only the subcommand is kept.
#[test]
fn of_git_only_the_subcommand_is_recorded() {
    let r = rig();
    exe(&r.w.path("real").join("git"), "#!/bin/sh\nexit 0\n");
    let mut c = TestCommand::new(r.shims.join("git"));
    base_env(&mut c, &r.w);
    c.current_dir(&r.proj)
        .env("PATH", r.path_var())
        .env("DEVKIT_RECORD", "1");
    let out = c
        .args(["-C", ".", "commit", "-m", "not-for-any-record"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(ends(&r, 1), [0]);
    assert_eq!(typed(&r), ["git commit"]);
    for (path, text) in below(&r.w.path("dev-targets")) {
        assert!(!text.contains("not-for-any-record"), "{}", path.display());
    }
}

/// The shim sets no thread number and gives the held marker.
#[test]
fn the_shim_sets_no_thread_number() {
    let r = rig();
    exe(
        &r.w.path("real").join("cargo"),
        "#!/bin/sh\necho \"jobs=${CARGO_BUILD_JOBS-unset} nextest=${NEXTEST_TEST_THREADS-unset} rust=${RUST_TEST_THREADS-unset} held=${DEVKIT_RUN_HELD:+set}\"\n",
    );
    let mut c = r.command(&[], &[("DEVKIT_RECORD", "1")]);
    c.env_remove("CARGO_BUILD_JOBS")
        .env_remove("NEXTEST_TEST_THREADS")
        .env_remove("RUST_TEST_THREADS");
    let out = c.output().expect("run the shim");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("jobs=unset nextest=unset rust=unset held=set"),
        "{text}"
    );
}

/// On a machine that only types its commands, nothing else removes what the front has written.
#[test]
fn a_typed_command_removes_the_logs_that_are_too_old() {
    let r = rig();
    let folder = r.w.path("dev-targets/runs/cargo");
    std::fs::create_dir_all(&folder).unwrap();
    let of = |day: &str| folder.join(format!("{day}T080000.000Z-cargo.log"));
    let (old, young) = (of("20200101"), of("20200102"));
    for log in [&old, &young] {
        std::fs::write(log, "x").unwrap();
    }
    std::fs::File::options()
        .write(true)
        .open(&old)
        .unwrap()
        // clock: data — the age a file is given
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(15 * 86_400))
        .unwrap();
    let flag = r.w.flag();
    let on = [
        ("WAIT_FLAG", flag.to_str().unwrap()),
        ("DEVKIT_RECORD", "1"),
    ];
    let g = r.start(&["build"], &on);
    wait_until("the old log goes, beside the command", || {
        !old.try_exists().unwrap()
    });
    r.w.release();
    let (code, _, err) = Rig::ended(g);
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(young.try_exists().unwrap());
}

/// The copy of the command rules in force in the project of `r`.
fn in_force(r: &Rig, copy: &str) {
    std::fs::create_dir_all(r.proj.join(".git/devkit")).unwrap();
    std::fs::write(r.proj.join(".git/devkit/agent-commands.toml"), copy).unwrap();
}

const NO_CARGO_TEST: &str = "# In force. Written from commit abc of x\n[[rule]]\nid='no-plain-cargo-test'\nkind='built-in'\ninstead='x'\n";

/// Rules that cannot be read: an agent's command runs, is on record all the same, and the log says that nobody judged it.
#[test]
fn a_command_that_no_rule_could_judge_keeps_its_record() {
    let r = rig();
    in_force(&r, "damaged");
    let agent = [("DEVKIT_RECORD", "1"), ("CLAUDE_CODE_CHILD_SESSION", "1")];
    let (code, out, err) = r.run(&["test"], &agent);
    assert_eq!(code, 0, "{err}");
    assert!(
        err.starts_with("run: no command rule judged this `cargo`: ") && err.lines().count() == 1,
        "{err}"
    );
    assert!(out.contains("real-cargo test"), "{out}");
    assert_eq!(ends(&r, 1), [0]);
    wait_until("the log says that no rule judged it", || unjudged(&r) == 1);
}

/// A command that only asks goes past the record, never past the rules.
#[test]
fn a_question_that_a_rule_forbids_is_refused() {
    let r = rig();
    let rule = "# In force. Written from commit abc of x\n[[tool]]\nname='cargo'\ncommands=['cargo']\n[[rule]]\nid='no-metadata'\nkind='arguments'\n\
                tool='cargo'\nstarts=[['metadata']]\nreason='x'\ninstead='x'\n";
    in_force(&r, rule);
    let ask = ["metadata", "--no-deps"];
    let (code, out, err) = r.run(&ask, &[("CLAUDE_CODE_CHILD_SESSION", "1")]);
    assert_eq!(code, 77, "{err}");
    assert!(
        err.contains("no-metadata") && !out.contains("real-cargo"),
        "{out}{err}"
    );
    // The rule is for agents: the same words reach cargo for a person.
    let (code, out, err) = r.run(&ask, &[]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("real-cargo metadata --no-deps"), "{out}");
}

/// How many lines of the troubleshooting log say that no rule judged a typed command.
fn unjudged(r: &Rig) -> usize {
    let logs = below(&r.w.root().join("logs"));
    let said = |text: &str| {
        text.matches("no command rule judged a typed command")
            .count()
    };
    logs.iter().map(|(_, text)| said(text)).sum()
}

/// Nobody waits for the helper, so its line has more time than the short wait of a run: the disk answers only after that.
#[test]
fn a_line_of_the_helper_outlasts_a_slow_disk() {
    let r = rig();
    in_force(&r, "damaged");
    let log = r.w.path("slow");
    let made = paddock_proc::command("mkfifo").arg(&log).status();
    assert!(made.unwrap().success());
    let agent = [
        ("DEVKIT_RUN_LOG_FILE", log.to_str().unwrap()),
        ("CLAUDE_CODE_CHILD_SESSION", "1"),
    ];
    let mut c = r.command(&["test"], &agent);
    // As outside a test: with the long wait of a test nobody sees which one holds.
    c.env_remove("DEVKIT_RUN_DISK_WAIT");
    assert!(c.output().unwrap().status.success());
    let helper_ended = || leaked_in(r.w.dir.path()).is_empty();
    // clock: data — conformance: expiry-under-test — longer than the 2 s that a run waits for its disk: the helper is still there then
    let gave_up = paddock_testkit::wait::poll_until_within(Duration::from_secs(3), helper_ended);
    assert!(!gave_up, "the helper gave up on its line");
    let mut file = std::fs::File::options();
    let file = file.read(true).write(true);
    let mut file = file.custom_flags(libc::O_NONBLOCK).open(&log).unwrap();
    wait_until("the helper has ended", helper_ended);
    let mut said = [0; 4096];
    let n = file.read(&mut said).expect("the helper has written");
    let said = String::from_utf8_lossy(&said[..n]);
    assert!(
        said.contains("no command rule judged a typed command"),
        "{said}"
    );
}

/// With no standard output nobody hears the refusal, so the exit code says it.
#[cfg(unix)]
#[test]
fn a_refusal_with_the_output_closed_is_an_exit_code() {
    let r = rig();
    let mut c = TestCommand::new("sh");
    base_env(&mut c, &r.w);
    c.env("CLAUDE_PROJECT_DIR", &r.proj);
    c.args(["-c", "echo '{}' | \"$0\" hook pre-tool-use >&-"]);
    let out = c.arg(r.shims.join("run")).output().unwrap();
    let said = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(
        said.contains("could not read this call") && said.contains("it is closed"),
        "{said}"
    );
}

/// What an agent's settings start: the rules in force judge the call, wherever its command runs; without them nothing is allowed, and the line
/// that is named puts them back.
#[test]
fn the_hook_obeys_the_rules_in_force_and_refuses_without_them() {
    let r = rig();
    let ask = |tool: &str, command: &str| {
        let mut c = TestCommand::new(r.shims.join("run"));
        base_env(&mut c, &r.w);
        c.env("CLAUDE_PROJECT_DIR", &r.proj).current_dir(r.w.root());
        c.args(["hook", "pre-tool-use"]);
        let call = serde_json::json!({"tool_name": tool, "cwd": "/", "tool_input": {"command": command, "file_path": "/x"}});
        let input = r.w.path("call.json");
        std::fs::write(&input, call.to_string()).unwrap();
        c.stdin(std::fs::File::open(&input).unwrap());
        let out = c.output().unwrap();
        assert_eq!(out.status.code(), Some(0));
        String::from_utf8(out.stdout).unwrap()
    };
    let line = format!(
        "{0}/run' front install '{0}' --rules '{1}'",
        paddock_env::winpath::real(&r.shims).unwrap().display(),
        paddock_env::winpath::real(&r.proj).unwrap().display()
    );
    for (tool, copy) in [("Bash", None), ("Write", None), ("Bash", Some("damaged"))] {
        if let Some(copy) = copy {
            in_force(&r, copy);
        }
        let said = ask(tool, "ls");
        assert!(
            said.contains("\"deny\"") && said.contains(&line),
            "{tool} {copy:?}: {said}"
        );
    }
    in_force(&r, NO_CARGO_TEST);
    assert_eq!(ask("Bash", "ls"), "");
    assert!(ask("Bash", "cargo test").contains("no-plain-cargo-test"));
}

/// What a script starts is judged like a typed command, also inside `run`.
#[test]
fn an_agents_script_is_refused_too() {
    let r = rig();
    in_force(&r, NO_CARGO_TEST);
    exe(&r.proj.join("t.sh"), "#!/bin/sh\ncargo test\n");
    let started = |program: &Path, args: &[&str], agent: &str| {
        let mut c = TestCommand::new(program);
        base_env(&mut c, &r.w);
        c.current_dir(&r.proj)
            .env("PATH", r.path_var())
            .env("CLAUDE_CODE_CHILD_SESSION", agent)
            .args(args);
        let out = c.output().unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code().unwrap(), said.contains("real-cargo test"))
    };
    let script = r.proj.join("t.sh");
    assert_eq!(started(&script, &[], "1"), (77, false));
    assert_eq!(
        started(Path::new(BIN), &["--", "sh", "t.sh"], "1"),
        (77, false)
    );
    assert_eq!(started(&script, &[], ""), (0, true));
}
