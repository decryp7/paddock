//! The shim through the real binary: `run` called as `cargo` finds a stand-in tool further along PATH, runs it with
//! the same arguments, streams and exit code, and records the run (user decision 77). Unix only: the links are symlinks and the
//! stand-in tools are shell scripts.
#![cfg(unix)]

use crate::procutil::*;
use paddock_testkit::TestCommand;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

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

fn exe(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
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

#[test]
fn the_shim_is_among_the_running_steps_and_hands_the_tool_the_held_marker() {
    let r = rig();
    let flag = r.w.flag();
    let mut g = r.start(&["build"], &[("WAIT_FLAG", flag.to_str().unwrap())]);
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
    assert_eq!(r.w.running(), 0);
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
    for (name, value) in [("DEVKIT_RUN_HELD", &marker), ("THROTTLE_HELD", &before)] {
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
        assert_eq!(typed(&r).len(), n + 1, "{stale} is no step that runs");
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
    for tool in ["cargo", "npx", "node", "git"] {
        assert!(
            std::fs::symlink_metadata(dir.join(tool))
                .unwrap()
                .file_type()
                .is_symlink(),
            "{tool}"
        );
    }
    let mut c = TestCommand::new(BIN);
    base_env(&mut c, &w);
    let again = c
        .args(["front", "install", dir.to_str().unwrap()])
        .output()
        .expect("run");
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
    let own_settings = r.shims.join(paddock_run::front::settings::FILE);
    let build = |env: &[(&str, &str)]| {
        let (code, out, err) = r.run(&["build"], env);
        assert_eq!(code, 7, "{env:?}: {err}");
        assert!(out.contains("real-cargo build"), "{env:?}: {out}");
        assert_eq!(err, "", "who reads the errors finds only the command's");
    };
    let on = [("DEVKIT_RECORD", "1"), ("STAND_EXIT", "7")];
    let log = [on[0], on[1], ("DEVKIT_RUN_LOG_FILE", log.to_str().unwrap())];
    build(&log);
    let settings = std::fs::read(&own_settings).unwrap();
    std::fs::remove_file(&own_settings).unwrap();
    never_answers(&own_settings);
    build(&on);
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
            .env("PATH", r.path_var())
            .env("DEVKIT_RECORD", "1")
            .env("STAND_EXIT", "7")
            .args(["-c", &format!("{before}exec cargo build")]);
        let done = c.output().unwrap();
        let out = String::from_utf8_lossy(&done.stdout);
        assert_eq!(done.status.code(), Some(7), "{out}");
        assert!(out.contains("real-cargo build"), "{out}");
        let files = crate::capture::below(&r.w.path("dev-targets/runs"));
        files.iter().any(|(_, text)| text.contains("\"run-end\""))
    };
    assert!(!build("trap '' XFSZ; ulimit -f 0; "), "the disk was full");
    // The control: the same call is on record when the disk takes it.
    assert!(build(""));
}

/// Told to stop, the tool gets the signal and its time to clean up, as under `run`.
#[test]
fn a_stopped_front_passes_the_signal_on_and_the_tool_cleans_up() {
    let r = rig();
    let cleaned = r.w.path("cleaned");
    exe(
        &r.w.path("real/cargo"),
        "#!/bin/sh\ntrap 'echo done > \"$CLEANED\"; exit 0' TERM\necho ready\nwhile [ -d \"${CLEANED%/*}\" ]; do sleep 0.05; done\n",
    );
    let mut g = r.start(&["build"], &[("CLEANED", cleaned.to_str().unwrap())]);
    let mut ready = [0u8; 6];
    let out = g.child.stdout.as_mut().unwrap();
    out.read_exact(&mut ready).unwrap();
    assert!(paddock_proc::ask(
        paddock_proc::ProcessId::of(g.pid()).unwrap()
    ));
    assert_eq!(g.finish().code(), Some(143));
    assert!(cleaned.exists(), "it was ended before it could clean up");
}

/// A front that is killed takes the tool with it, as `run` does: nobody waits for that tool any more.
#[test]
fn a_front_that_is_killed_leaves_no_tool_behind() {
    if paddock_proc::effective_uid() == 0 {
        paddock_testkit::not_measured!(
            "the guard of a step's programs does not run as root",
            "run this test as another user"
        );
    }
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

/// At a terminal a Ctrl-C reaches the tool directly, and what it means is the tool's to say: an editor under `git commit` goes on. A person
/// there is told when the command is not on record (its log folder is a file here).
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
    // `script` gives the command a terminal of its own and leaves with its exit code. On Linux it starts a shell for it: the shell becomes the
    // command (`exec`), or it would hear the Ctrl-C too and end by it.
    let cargo = r.shims.join("cargo");
    let mut c = TestCommand::new("script");
    base_env(&mut c, &r.w);
    if cfg!(target_os = "linux") {
        c.arg("-qec")
            .arg(format!("exec '{}'", cargo.display()))
            .arg("/dev/null");
    } else {
        c.args(["-q", "/dev/null"]).arg(&cargo);
    }
    let shown = r.w.path("shown");
    let taken = r.w.path("taken");
    std::fs::write(&taken, "").unwrap();
    c.current_dir(&r.proj)
        .env("PATH", r.path_var())
        .env("WAIT_FLAG", r.w.flag())
        .env("DEVKIT_RECORD", "1")
        .env("DEVKIT_RUN_LOGS", &taken)
        .stdin(Stdio::piped())
        .stdout(std::fs::File::create(&shown).unwrap())
        .stderr(Stdio::null());
    let mut g = Guard {
        child: Held::start(c),
        label: "cargo at a terminal".into(),
    };
    let shows = |what: &str| std::fs::read_to_string(&shown).is_ok_and(|text| text.contains(what));
    wait_until("the tool runs", || shows("at a terminal"));
    let mut keys = g.child.stdin.take().unwrap();
    keys.write_all(b"\x03").unwrap();
    wait_until("the tool hears the key", || shows("heard"));
    r.w.release();
    let said = || std::fs::read_to_string(&shown).unwrap_or_default();
    assert_eq!(g.finish().code(), Some(5), "its own exit code: {}", said());
    assert!(shows(
        "front: `cargo` ran as usual, but it is not on record"
    ));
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
    let (code, _, err) = r.run(&["build"], &env);
    assert_eq!(code, 3, "{err}");
    r.w.release();
    wait_until("the helper goes on", || after.exists());
}

/// A front that cannot record (here: its log folder is a file) still runs the tool.
#[test]
fn a_front_that_cannot_record_runs_the_real_tool() {
    let r = rig();
    let taken = r.w.path("taken");
    std::fs::write(&taken, "").unwrap();
    let (code, out, err) = r.run(&["build"], &[("DEVKIT_RUN_LOGS", taken.to_str().unwrap())]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("real-cargo build"), "{out} {err}");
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
        !r.shims.exists(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// The command lines of the typed commands of the world, as their records hold them.
fn typed(r: &Rig) -> Vec<String> {
    let runs = r.w.path("dev-targets/runs");
    crate::capture::below(&runs)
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
    let lines = typed(&r);
    let [line] = &lines[..] else {
        panic!("{lines:?}")
    };
    assert!(
        line.starts_with("cargo publish ") && line.chars().count() <= 1000,
        "{line}"
    );
    let everything = crate::capture::below(&r.w.path("dev-targets"));
    for (path, text) in &everything {
        assert!(!text.contains("planted"), "{}", path.display());
        assert!(
            !text.contains("real-cargo"),
            "no output: {}",
            path.display()
        );
    }
    let runs = r.w.path("dev-targets/runs");
    let of_cargo = |p: &Path| p.starts_with(runs.join("cargo"));
    let ends: Vec<_> = everything
        .iter()
        .filter(|(p, _)| of_cargo(p))
        .filter_map(|(p, _)| paddock_run::capture::read_end_of(p))
        .collect();
    assert_eq!(ends.iter().map(|e| e.exit).collect::<Vec<_>>(), [3]);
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
    assert_eq!(typed(&r), ["git commit"]);
    for (path, text) in crate::capture::below(&r.w.path("dev-targets")) {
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
    let mut c = r.command(&[], &[]);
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
    wait_until("the old log goes, beside the command", || !old.exists());
    r.w.release();
    let (code, _, err) = Rig::ended(g);
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(young.exists());
}
