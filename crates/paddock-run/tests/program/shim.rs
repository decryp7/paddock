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
    r#"if [ -n "$STAND_SLEEP" ]; then exec sleep "$STAND_SLEEP"; fi
exit "${STAND_EXIT:-0}"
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

    fn run_log(&self) -> String {
        let dir = self.w.path("dev-targets/runs/front");
        let mut all = String::new();
        for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            all.push_str(&std::fs::read_to_string(f.path()).unwrap_or_default());
        }
        all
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
        held.ends_with(&format!(":{}", g.pid())),
        "DEVKIT_RUN_HELD names the shim's pid: {o}"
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
    let marker = format!("run-1:{}", hold.pid());
    let (code, o, err) = r.run(&["check"], &[("DEVKIT_RUN_HELD", &marker)]);
    assert_eq!(code, 0, "{err}");
    assert!(o.contains("real-cargo check"), "{o}");
    assert!(
        o.contains(&format!("held={marker}")),
        "the marker passes through unchanged: {o}"
    );
    assert_eq!(r.run_log(), "", "a nested run is part of its holder's run");
    r.w.release();
}

#[test]
fn each_run_is_one_line_in_the_run_log_without_its_arguments() {
    let r = rig();
    let (code, _, err) = r.run(
        &["publish", "--token", "SECRET-VALUE"],
        &[("STAND_EXIT", "3")],
    );
    assert_eq!(code, 3, "{err}");
    let log = r.run_log();
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(
        log.contains(" front tool=cargo project=proj start="),
        "{log}"
    );
    assert!(
        log.contains("exit=3") && log.contains("duration_ms="),
        "{log}"
    );
    assert!(
        !log.contains("SECRET") && !log.contains("publish"),
        "the command line is not recorded (ER-27): {log}"
    );
}

#[test]
fn a_stalled_tool_is_reported_and_logged_and_not_ended_by_default() {
    let r = rig();
    let (code, _, err) = r.run(
        &["slow"],
        &[("DEVKIT_FRONT_STALL", "1"), ("STAND_SLEEP", "4")],
    );
    assert_eq!(code, 0, "observe-by-default never ends the tool: {err}");
    assert!(
        err.contains("may be stuck") && err.contains("not ending it"),
        "{err}"
    );
    let log = r.run_log();
    assert!(
        log.contains("front-stall tool=cargo project=proj") && log.contains("ends=false"),
        "{log}"
    );
    assert!(log.contains("exit=0"), "{log}");
}

#[test]
fn a_stalled_tool_is_ended_only_when_the_action_says_so() {
    let r = rig();
    let (code, _, err) = r.run(
        &["slow"],
        &[
            ("DEVKIT_FRONT_STALL", "1"),
            ("DEVKIT_FRONT_STALL_ACTION", "end"),
            ("STAND_SLEEP", "60"),
        ],
    );
    assert_eq!(code, 81, "{err}");
    assert!(r.run_log().contains("ends=true"), "{}", r.run_log());
}

#[test]
fn a_project_marker_or_the_switch_runs_the_tool_with_no_record() {
    let r = rig();
    let (code, o, err) = r.run(&["a"], &[("DEVKIT_FRONT", "off")]);
    assert_eq!((code, o.contains("held=none")), (0, true), "{err}\n{o}");
    // The marker in the project folder.
    std::fs::write(r.proj.join(".devkit-front-off"), "").unwrap();
    let (code, _, err) = r.run(&["b"], &[]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(r.run_log(), "");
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
    let mut c = r.command(&["build"], &[]);
    c.env_remove("DEVKIT_RUN_LOGS").env_remove("DEVKIT_RUN_DIR");
    let out = c.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        r.run_log().contains(" front tool=cargo "),
        "{}",
        r.run_log()
    );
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

/// A typed command is on record with its masked line while it runs and afterwards, in the run log that `./dev runs` reads.
#[test]
fn a_typed_command_is_recorded_with_a_masked_line_and_no_output() {
    let r = rig();
    let secret = "planted-value-0001";
    // The secret also as an argument that crosses the last character the record keeps.
    let long = format!("{}{secret}", "x".repeat(985));
    let env = [("DEVKIT_RECORD", "1"), ("PLANTED_TOKEN", secret)];
    let (code, _, err) = r.run(&["publish", secret, &long], &env);
    assert_eq!(code, 0, "{err}");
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
    assert!(
        everything
            .iter()
            .any(|(p, t)| p.starts_with(runs.join("cargo")) && t.contains("\"run-end\"")),
        "{everything:?}"
    );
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

// ER-33: the control of the stall test above. The same rig sees the opposite, so its green result means something.
#[test]
fn control_with_the_detector_off_the_same_quiet_tool_is_not_reported() {
    let r = rig();
    let (code, _, err) = r.run(
        &["slow"],
        &[("DEVKIT_FRONT_STALL", "0"), ("STAND_SLEEP", "4")],
    );
    assert_eq!(code, 0, "{err}");
    assert!(!err.contains("may be stuck"), "{err}");
    assert!(!r.run_log().contains("front-stall"), "{}", r.run_log());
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
