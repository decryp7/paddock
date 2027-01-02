//! The run log (`<dev-targets>/runs/<agent>/...log`) and the hang detector (`--stall`) of the real binary with real processes.
//! The commands are testkit stand-ins (no shell scripts); every wait is bounded by the shared HANG_GUARD.
#![cfg(unix)]

use crate::procutil::*;
use paddock_proc::ProcessId;
use paddock_run::exit;
use paddock_run::programs::{Event, Line};
use paddock_testkit::{Actions, StandIn, TestCommand};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The longest a stand-in naps (under the kit's cap): long past the stall limit, so only the hang detector ends it; a stand-in that
/// ended by itself would exit 0, which the tests tell from the detector's code.
const NAP: Duration = Duration::from_secs(110);

fn dev_targets(w: &World) -> PathBuf {
    w.path("dev-targets")
}

fn env(w: &World) -> Vec<(String, String)> {
    vec![(
        "DEVKIT_RUN_LOGS".into(),
        dev_targets(w).join("runs").to_string_lossy().into_owned(),
    )]
}

fn run_logs(w: &World, agent: &str) -> Vec<PathBuf> {
    paddock_testkit::path::files_below(dev_targets(w).join("runs").join(agent)).unwrap()
}

fn bin(w: &World) -> PathBuf {
    let d = w.path("bin");
    std::fs::create_dir_all(&d).expect("bin folder");
    d
}

fn run_with(w: &World, args: &[&str]) -> Guard {
    let e = env(w);
    let e: Vec<(&str, &str)> = e.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    run_env(w, args, &e)
}

fn finish(mut g: Guard) -> (i32, String) {
    let st = g.finish();
    let mut e = String::new();
    if let Some(mut s) = g.child.stderr.take() {
        use std::io::Read;
        let _ = s.read_to_string(&mut e);
    }
    (st.code().unwrap_or(-1), e)
}

/// The identity of the process that wrote `file`, read while it runs.
fn running_from(file: &Path) -> ProcessId {
    paddock_testkit_start::recorded::read_pid_file(file, "the stand-in")
        .running()
        .expect("the stand-in runs")
}

#[test]
fn the_commands_output_lands_in_the_run_log_and_the_path_and_a_summary_are_printed() {
    let w = World::new();
    let talker = StandIn::new(&bin(&w), "talker")
        .stdout("out-line-1")
        .stderr("err-line-2")
        .exit(3)
        .install()
        .expect("stand-in");
    let prog = talker.program().to_string_lossy().into_owned();
    let (code, e) = finish(run_with(&w, &["impl:RT/1", "--", &prog, "build"]));
    assert_eq!(code, 3, "{e}");
    let logs = run_logs(&w, "impl-RT-1");
    assert_eq!(
        logs.len(),
        1,
        "one log in the agent's folder: {logs:?}\n{e}"
    );
    let name = logs[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        paddock_run::capture::is_run_log(&name) && name.ends_with("-talker.log"),
        "{name}"
    );
    let text = std::fs::read_to_string(&logs[0]).unwrap();
    assert!(
        text.contains("out-line-1") && text.contains("err-line-2"),
        "{text}"
    );
    assert!(
        e.contains(&format!("run log {}", logs[0].display())),
        "the path is printed: {e}"
    );
    let summary = e
        .lines()
        .find(|l| l.contains("summary:"))
        .unwrap_or_else(|| panic!("a summary line: {e}"));
    assert!(
        summary.contains("exit 3") && summary.contains("ran") && !summary.contains("hung"),
        "{summary}"
    );
    assert!(
        text.contains("summary:"),
        "the log ends with the summary: {text}"
    );
    // The live output still reaches the caller.
    assert!(e.contains("err-line-2"), "{e}");
}

/// The process of the command, from the record that the run itself wrote: the command need not have got as far as saying it.
fn recorded_command(w: &World) -> ProcessId {
    let (_, text) = below(&w.path(""))
        .into_iter()
        .find(|(p, _)| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.starts_with("programs-")
        })
        .expect("the run's record");
    text.lines()
        .find_map(|l| {
            match Line::parse(l.as_bytes())
                .expect("a line of the record")
                .event
            {
                Event::StepStart(s, ..) => Some(s.process),
                _ => None,
            }
        })
        .unwrap_or_else(|| panic!("the record names the command: {text}"))
}

/// That the programs below it are ended too is a test of the launcher (`a_step_without_a_sign_of_life_is_ended_with_the_program_below_it`),
/// which waits until they are there.
#[test]
fn a_silent_idle_command_is_ended_as_hung_and_a_namesake_is_left_alone() {
    let w = World::new();
    let top = StandIn::new(&bin(&w), "napper")
        // clock: expires — a stand-in that writes nothing until it is ended
        .answers(Actions::new().sleeps(NAP))
        .install()
        .expect("stand-in");
    // A process of the same name that `run` did not start (rule 53: never by name).
    let other_pid = w.path("other.pid");
    std::fs::create_dir_all(w.path("elsewhere")).unwrap();
    let other = StandIn::new(&w.path("elsewhere"), "napper")
        .answers(
            Actions::new()
                .writes_atomically(&other_pid.to_string_lossy(), "{pid}\n")
                // clock: expires — a stand-in that writes nothing until it is ended
                .sleeps(NAP),
        )
        .install()
        .expect("stand-in");
    let mut namesake = Guard {
        child: Held::start(paddock_testkit::TestCommand::new(other.program())),
        label: "namesake".into(),
    };
    let namesake_id = running_from(&other_pid);

    let prog = top.program().to_string_lossy().into_owned();
    let mut e = env(&w);
    e.extend([
        ("CI".into(), UNSET.into()),
        ("DEVKIT_RECORD".into(), "1".into()),
    ]);
    let e: Vec<(&str, &str)> = e.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let args = ["--stall", "1", "--run-max", "60", "H", "--", &prog];
    let (code, e) = finish(run_env(&w, &args, &e));
    assert_eq!(code, exit::HUNG, "{e}");
    assert!(e.contains("hung: no output, CPU or I/O for 1 s"), "{e}");
    let summary = e
        .lines()
        .find(|l| l.contains("summary:"))
        .unwrap_or_else(|| panic!("a summary line: {e}"));
    assert!(
        summary.contains("exit 81") && summary.contains("hung"),
        "{summary}"
    );
    let command = recorded_command(&w);
    wait_until("the hung command to end", || command.has_ended());
    assert!(
        namesake.child.ended().is_none() && namesake_id.confirmed_running(),
        "a process of the same name that `run` did not start is never touched"
    );
    namesake.child.kill();
}

/// That one at work is never called still is a test of the launcher (`a_step_that_only_computes_is_not_still`).
#[test]
fn a_command_at_its_run_limit_is_not_called_hung() {
    let w = World::new();
    let spinner = StandIn::new(&bin(&w), "spinner")
        .answers(Actions::new().sleeps(Duration::from_secs(4)).burns_cpu())
        .install()
        .expect("stand-in");
    let prog = spinner.program().to_string_lossy().into_owned();
    let (code, e) = finish(run_with(&w, &["--run-max", "1", "S", "--", &prog]));
    assert_eq!(code, exit::RUN_LIMIT, "{e}");
    assert!(!e.contains("hung:"), "{e}");
}

/// A variable whose name says that its value is a secret, put together so that no file holds one.
fn secret() -> (String, String) {
    (
        ["DEPLOY", "TOKEN"].join("_"),
        ["value", "of", "the", "test"].join("-"),
    )
}

/// A value that no variable holds, in every form a program may take it (`{}` stands for it), alone and as a run inside another one: it is in
/// no file, in no file's name and in nothing that `run` says.
#[test]
fn a_secret_argument_is_nowhere_in_whatever_form_it_is_given() {
    let value = ["Quiet", "Harbour", "72"].concat();
    let forms: &[&[&str]] = &[
        &["{}"],
        &["login", "-u", "bob", "-p", "{}"],
        &["--password={}"],
        &["--token", "{}"],
        &["-H", "Authorization: Bearer {}"],
        &["NAME={}"],
        &["https://bob:{}@host/x?key={}"],
        &["-c", "export X={}; go"],
    ];
    for form in forms {
        let words: Vec<String> = form.iter().map(|f| f.replace("{}", &value)).collect();
        for nested in [false, true] {
            let w = World::new();
            let tool = StandIn::new(&bin(&w), "deploy")
                .exit(3)
                .install()
                .expect("stand-in");
            let tool = tool.program().to_string_lossy().into_owned();
            let mut args = vec!["a", "--"];
            if nested {
                args.extend([BIN, "b", "--"]);
            }
            args.push(&tool);
            args.extend(words.iter().map(String::as_str));
            let e = env(&w);
            let mut e: Vec<(&str, &str)> =
                e.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            e.extend([("CI", UNSET), ("DEVKIT_RECORD", "1")]);
            let (code, _, err) = run_out(&w, &args, &e);
            assert_eq!(code, 3, "{err}");
            let files = below(&w.path(""));
            let name = |p: &Path| p.file_name().unwrap().to_string_lossy().into_owned();
            for what in ["local-", "programs-", ".log", "run."] {
                assert!(
                    files.iter().any(|(p, _)| name(p).contains(what)),
                    "no {what}: {files:?}"
                );
            }
            assert!(!err.contains(&value), "{form:?}: {err}");
            for (path, text) in files.iter().filter(|(p, _)| !p.starts_with(bin(&w))) {
                let clean = !path.to_string_lossy().contains(&value) && !text.contains(&value);
                assert!(clean, "{form:?}: {}: {text}", path.display());
            }
        }
    }
}

/// Runs a stand-in that says the secret, with the secret and a telling word on its command line.
fn say_secret(w: &World, more: &[&str], set: &[(&str, &str)]) -> (String, Vec<(PathBuf, String)>) {
    let (name, value) = secret();
    let talker = StandIn::new(&bin(w), "talker")
        .stdout(&format!("the value is {value}!"))
        .install()
        .expect("stand-in");
    let prog = talker.program().to_string_lossy().into_owned();
    let mut args = vec!["--no-gate"];
    args.extend(more);
    args.extend(["a", "--", &prog, "telling-word", &value]);
    let mut e = env(w);
    e.push((name, value.clone()));
    e.extend(set.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let e: Vec<(&str, &str)> = e.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let (code, out, err) = run_out(w, &args, &e);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains(&value),
        "the caller sees what the command wrote: {out}"
    );
    let mut files = below(&w.path(""));
    files.retain(|(p, _)| !p.starts_with(bin(w)));
    (err, files)
}

#[test]
fn a_run_leaves_its_record_and_no_secret_on_the_disk() {
    let w = World::new();
    let value = secret().1;
    let purpose = format!("try {value} again");
    let (err, files) = say_secret(
        &w,
        &[],
        &[
            ("CI", UNSET),
            ("DEVKIT_RECORD", "1"),
            ("DEVKIT_PURPOSE", &purpose),
            ("DEVKIT_REPEATS", "run-1"),
        ],
    );
    for (path, text) in &files {
        assert!(!text.contains(&value), "{}: {text}", path.display());
    }
    let of = |what: &str| -> Vec<&String> {
        let named = |p: &Path| p.file_name().unwrap().to_string_lossy().starts_with(what);
        files
            .iter()
            .filter(|(p, _)| named(p))
            .map(|(_, t)| t)
            .collect()
    };
    let (local, programs) = (of("local-"), of("programs-"));
    assert_eq!((local.len(), programs.len()), (1, 1), "{files:?}\n{err}");
    let folder = std::env::current_dir().unwrap();
    let folder = serde_json::Value::from(folder.to_string_lossy().into_owned());
    assert!(
        local[0].contains(&format!("\"Folder\":{folder}")),
        "{}",
        local[0]
    );
    assert!(
        programs[0].contains("\"Purpose\":\"try ") && programs[0].contains("\"Repeats\":\"run-1\""),
        "{}",
        programs[0]
    );
    assert!(
        local[0].contains("talker *** ***"),
        "nobody knows this program: {}",
        local[0]
    );
    assert!(
        !files.iter().any(|(_, text)| text.contains("telling-word")),
        "{files:?}"
    );
    assert!(programs[0].contains("talker"), "{}", programs[0]);
}

#[test]
fn in_ci_and_unless_the_machine_says_so_there_is_no_local_record() {
    for set in [
        ("CI", "true"),
        ("DEVKIT_RECORD", "0"),
        ("DEVKIT_RECORD", UNSET),
    ] {
        let w = World::new();
        let (_, files) = say_secret(&w, &[], &[set]);
        let names: Vec<&PathBuf> = files
            .iter()
            .map(|f| &f.0)
            .filter(|p| p.extension().is_some_and(|e| e == "clef"))
            .collect();
        assert_eq!(names, Vec::<&PathBuf>::new(), "{set:?}");
    }
}

#[test]
fn without_a_copy_the_log_says_so_and_holds_none() {
    let w = World::new();
    let (_, files) = say_secret(&w, &["--no-copy"], &[]);
    let logs: Vec<&String> = files
        .iter()
        .filter(|(p, _)| {
            p.starts_with(dev_targets(&w)) && p.extension().is_some_and(|e| e == "log")
        })
        .map(|f| &f.1)
        .collect();
    assert_eq!(logs.len(), 1);
    assert!(!logs[0].contains("the value is"), "{}", logs[0]);
    assert!(logs[0].contains("--no-copy"), "{}", logs[0]);
}

/// A run cleans the old days of the troubleshooting log beside its command, and only them.
#[test]
fn a_run_removes_the_old_days_of_the_troubleshooting_log() {
    let w = World::new();
    let logs = w.root().join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    let (old, new, other) = (
        logs.join("run.2020-01-01.log"),
        logs.join("run.2020-01-02.log"),
        logs.join("notes.txt"),
    );
    // clock: data — the age a file is given
    let long_ago = std::time::SystemTime::now() - Duration::from_secs(15 * 86_400);
    for (file, is_old) in [(&old, true), (&new, false), (&other, true)] {
        let f = std::fs::File::create(file).unwrap();
        if is_old {
            f.set_modified(long_ago).unwrap();
        }
    }
    let (flag, out) = (w.flag(), w.path("out"));
    let hold = run_with(
        &w,
        &hold_args("H", flag.to_str().unwrap(), out.to_str().unwrap()),
    );
    wait_until("the clean-up says that it is done", || {
        below(&logs)
            .iter()
            .any(|(_, text)| text.contains("old run logs removed"))
    });
    assert!(!old.try_exists().unwrap(), "the old day is gone");
    w.release();
    assert_eq!(finish(hold).0, 0);
    assert!(new.try_exists().unwrap() && other.try_exists().unwrap());
}

/// A secret that is not Unicode, which no reader of the environment as text sees, is hidden in the log all the same.
#[test]
fn a_known_value_that_is_not_unicode_is_in_no_log() {
    use std::os::unix::ffi::OsStringExt;
    let w = World::new();
    let start = ["quiet", "Harbour", "72"].concat();
    let odd = std::ffi::OsString::from_vec([start.as_bytes(), b"\xff\xfe9"].concat());
    let mut c = TestCommand::new(BIN);
    base_env(&mut c, &w);
    c.envs(env(&w)).env("NAS_PASSWORD", &odd).args([
        "ag",
        "--",
        "sh",
        "-c",
        "echo \"it is $NAS_PASSWORD!\"",
    ]);
    let out = c.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let [log] = &run_logs(&w, "ag")[..] else {
        panic!("one log")
    };
    let log = w.read(log);
    assert!(log.contains("it is ***!"), "{log}");
    assert!(!log.contains(&start), "{log}");
}
