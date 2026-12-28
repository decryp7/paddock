//! The front of a typed command on every system, with a stand-in tool that is a real program. What only Unix has (it becomes the tool) is in
//! `shim`; how Windows treats a Ctrl-C at a console is here.

use crate::procutil::*;
use paddock_testkit::TestCommand;
use paddock_testkit::stand_in::{Actions, Installed, StandIn};
use std::path::PathBuf;
use std::process::Stdio;

/// `run front install`ed in a world with one stand-in `cargo`.
struct Front {
    w: World,
    cargo: PathBuf,
    real: Option<Installed>,
}

fn front(cargo: Option<Actions>) -> Front {
    let w = World::new();
    let (shims, real) = (w.path("shims"), w.path("real"));
    std::fs::create_dir_all(&real).unwrap();
    let real = cargo.map(|does| {
        let tool = StandIn::new(&real, "cargo").answers(does).records_args();
        tool.install().unwrap()
    });
    let (code, _, err) = run_out(&w, &["front", "install", shims.to_str().unwrap()], &[]);
    assert_eq!(code, 0, "{err}");
    let cargo = shims.join(format!("cargo{}", std::env::consts::EXE_SUFFIX));
    Front { w, cargo, real }
}

impl Front {
    fn command(&self, args: &[&str]) -> TestCommand {
        let mut c = TestCommand::new(&self.cargo);
        base_env(&mut c, &self.w);
        let path = [self.w.path("shims"), self.w.path("real")];
        c.env("PATH", std::env::join_paths(path).unwrap())
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        c
    }

    fn start(&self, args: &[&str], record: &str) -> Guard {
        let mut c = self.command(args);
        c.env("DEVKIT_RECORD", record);
        Guard {
            child: Held::start(c),
            label: "the front".into(),
        }
    }
}

#[test]
fn the_real_tool_gets_the_words_and_its_exit_code_comes_back() {
    let f = front(Some(Actions::new().exit(7)));
    let words = ["build", "x y", ""];
    assert_eq!(f.start(&words, "0").finish().code(), Some(7));
    assert_eq!(f.real.unwrap().calls().unwrap(), [words]);
}

/// The front costs a typed git more than it is worth (docs/benchmarks.md), so it is there for who asks for it.
#[test]
fn git_gets_a_front_only_by_its_name() {
    let f = front(None);
    let git = f
        .cargo
        .with_file_name(format!("git{}", std::env::consts::EXE_SUFFIX));
    assert!(f.cargo.try_exists().unwrap() && !git.try_exists().unwrap());
    let dir = f.w.path("shims");
    let (code, _, err) = run_out(
        &f.w,
        &["front", "install", dir.to_str().unwrap(), "git"],
        &[],
    );
    assert_eq!(code, 0, "{err}");
    assert!(git.try_exists().unwrap());
}

/// The rules of the folder a command is typed in, as a repository has them in force.
fn rules_in(f: &Front, copy: &str) -> PathBuf {
    let dir = f.w.path("proj");
    std::fs::create_dir_all(dir.join(".git/devkit")).unwrap();
    std::fs::write(dir.join(".git/devkit/agent-commands.toml"), copy).unwrap();
    dir
}

const RULES: &str = "# In force. Written from commit abc of x\n[[rule]]\nid='no-plain-cargo-test'\nkind='built-in'\ninstead='Use the runner.'\n";
const AGENT: (&str, &str) = ("CLAUDE_CODE_CHILD_SESSION", "1");

/// Exit code and standard error of `cargo args` in `dir` with `env`.
fn typed(f: &Front, dir: &std::path::Path, args: &[&str], env: &[(&str, &str)]) -> (i32, String) {
    let mut c = f.command(args);
    c.current_dir(dir)
        .env("DEVKIT_RECORD", "0")
        .stderr(Stdio::piped());
    for (k, v) in env {
        c.env(k, v);
    }
    let out = c.output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The troubleshooting log of the world, empty while there is none.
fn own_log(f: &Front) -> String {
    let logs = below(&f.w.root().join("logs"));
    logs.into_iter().map(|(_, text)| text).collect()
}

#[test]
fn an_agent_is_refused_before_the_real_tool_starts_and_a_person_is_not() {
    let f = front(Some(Actions::new().exit(7)));
    let dir = rules_in(&f, RULES);
    for more in [
        &[][..],
        &[("DEVKIT_FRONT", "off")],
        &[("DEVKIT_RECORD", "1")],
    ] {
        let (code, err) = typed(&f, &dir, &["test"], &[&[AGENT], more].concat());
        assert_eq!(code, 77, "{err}");
        assert!(
            err.contains("`no-plain-cargo-test`") && err.contains("Use the runner."),
            "{err}"
        );
        assert!(
            err.contains("`cargo` did not start") && err.contains("normal terminal"),
            "{err}"
        );
    }
    assert!(f.real.as_ref().unwrap().calls().unwrap().is_empty());
    let log = own_log(&f);
    assert!(
        log.contains("no-plain-cargo-test") && log.contains("run.rules"),
        "{log}"
    );

    let judged = ("DEVKIT_RULES_JUDGED", "1");
    assert_eq!(typed(&f, &dir, &["test"], &[]).0, 7, "a person");
    assert_eq!(
        typed(&f, &dir, &["test"], &[AGENT, judged]).0,
        7,
        "judged before"
    );
    assert_eq!(
        typed(&f, &dir, &["build"], &[AGENT]).0,
        7,
        "nothing forbids it"
    );
    let elsewhere = f.w.path("shims");
    assert_eq!(
        typed(&f, &elsewhere, &["test"], &[AGENT]).0,
        7,
        "no repository"
    );
    assert_eq!(f.real.unwrap().calls().unwrap().len(), 4);
}

/// The switch file is about the record: there, or impossible to look at, it lets no forbidden command through.
#[test]
fn a_switch_file_in_any_state_stops_no_refusal() {
    let f = front(Some(Actions::new().exit(7)));
    let dir = rules_in(&f, RULES);
    let refused = |state: &str| {
        for record in ["0", "1"] {
            let env = [AGENT, ("DEVKIT_RECORD", record)];
            let (code, err) = typed(&f, &dir, &["test"], &env);
            assert_eq!(code, 77, "{state}: {err}");
            assert!(err.contains("`no-plain-cargo-test`"), "{state}: {err}");
        }
    };
    let file = dir.join(".devkit-front-off");
    std::fs::write(&file, "").unwrap();
    refused("there");
    #[cfg(unix)]
    {
        // A link to itself: nobody can follow it, root neither.
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&file, &file).unwrap();
        let why = file.metadata().unwrap_err();
        assert_ne!(why.kind(), std::io::ErrorKind::NotFound, "{why}");
        refused("not known");
    }
    assert!(f.real.unwrap().calls().unwrap().is_empty());
}

/// The hook of an agent refuses here; the front lets a command run that it cannot judge, and says so to the agent and in the log. Nobody else is
/// told: a person is not judged.
#[test]
fn rules_that_cannot_be_read_stop_no_typed_command() {
    let f = front(Some(Actions::new().exit(7)));
    let dir = rules_in(&f, "damaged");
    assert_eq!(typed(&f, &dir, &["test"], &[]), (7, String::new()));
    let (code, err) = typed(&f, &dir, &["test"], &[AGENT]);
    assert_eq!(code, 7, "{err}");
    assert!(
        err.starts_with("run: no command rule judged this `cargo`: ")
            && err.contains("`run rules status`")
            && err.lines().count() == 1,
        "{err}"
    );
    let logged = || own_log(&f).contains("no command rule judged");
    if cfg!(windows) {
        // Nothing of the front is left that could still write it.
        assert!(logged(), "{err}");
    } else {
        // A helper writes it beside the command, and can outlive it.
        wait_until("the log says that nobody judged it", logged);
    }
}

/// A line that the troubleshooting log refuses is said where the front still has the screen, with the system's reason. On macOS and Linux it is
/// the tool's by the time a helper finds out about an unjudged command.
#[test]
fn a_line_that_the_log_refuses_is_said() {
    let f = front(Some(Actions::new().exit(7)));
    // A folder stands where the log should be.
    let log = f.w.path("log-folder");
    std::fs::create_dir_all(&log).unwrap();
    let why = std::fs::OpenOptions::new().append(true).open(&log);
    let why = why.unwrap_err().to_string();
    let no_log = ("DEVKIT_RUN_LOG_FILE", log.to_str().unwrap());
    let lost = |env: &[(&str, &str)], rules: &str| {
        let (code, err) = typed(&f, &rules_in(&f, rules), &["test"], env);
        let lines = err.lines().filter(|l| l.starts_with("front: "));
        let lost: Vec<String> = lines.map(String::from).collect();
        for line in &lost {
            assert!(
                line.contains("the troubleshooting log may lack a line: ") && line.contains(&why),
                "{err}"
            );
        }
        (code, lost.concat())
    };
    let (code, said) = lost(&[AGENT, no_log], RULES);
    assert_eq!(code, 77);
    assert!(
        said.contains("a command rule refused this `cargo`"),
        "{said}"
    );
    let (code, said) = lost(&[AGENT, no_log], "damaged");
    assert_eq!(code, 7);
    let about = "no command rule judged this `cargo`";
    assert_eq!(said.contains(about), cfg!(windows), "{said}");
    // On record it would be too, in a folder where a file stands.
    let runs = f.w.path("no-folder");
    std::fs::write(&runs, "").unwrap();
    let recorded = [
        AGENT,
        no_log,
        ("DEVKIT_RECORD", "1"),
        ("DEVKIT_RUN_LOGS", runs.to_str().unwrap()),
    ];
    let (code, said) = lost(&recorded, "damaged");
    assert_eq!(code, 7);
    for about in [
        about,
        "the record of this `cargo` is missing or lacks its end (no run log: ",
    ] {
        assert_eq!(said.contains(about), cfg!(windows), "{about}: {said}");
    }
    // The controls: a log that takes the line, and a command about which there is none.
    assert_eq!(lost(&[AGENT], RULES), (77, String::new()));
    assert_eq!(lost(&[no_log], RULES), (7, String::new()));
}

/// Whoever read the errors can be gone. What the front then does is what it would have done: it refuses, runs the tool, or says by its
/// exit code that there is none.
#[test]
fn with_nobody_to_read_its_errors_the_front_does_the_same() {
    let f = front(Some(Actions::new().exit(7)));
    let unheard = |f: &Front, copy: &str| {
        let (reader, errors) = std::io::pipe().unwrap();
        drop(reader);
        let mut c = f.command(&["test"]);
        c.current_dir(rules_in(f, copy))
            .env("DEVKIT_RECORD", "0")
            .env(AGENT.0, AGENT.1)
            .stderr(errors);
        c.status().unwrap().code()
    };
    assert_eq!(unheard(&f, RULES), Some(77), "a rule refuses it");
    assert!(f.real.as_ref().unwrap().calls().unwrap().is_empty());
    assert_eq!(unheard(&f, "damaged"), Some(7), "no rule judged it");
    let none = front(None);
    assert_eq!(unheard(&none, ""), Some(127), "there is no real tool");
}

/// Program and rules belong together: without the rules asked for, nothing is changed.
#[test]
fn rules_that_cannot_be_read_leave_the_names_as_they_were_too() {
    let w = World::new();
    let (dir, nowhere) = (w.path("shims"), w.path("no-checkout"));
    std::fs::create_dir_all(&nowhere).unwrap();
    let (dir_word, nowhere) = (dir.to_str().unwrap(), nowhere.to_str().unwrap());
    let (code, _, err) = run_out(&w, &["front", "install", dir_word, "--rules", nowhere], &[]);
    assert_ne!(code, 0);
    assert!(
        err.contains("not installed") && err.contains("no git checkout"),
        "{err}"
    );
    assert!(!dir.try_exists().unwrap());
}

/// Without names, an install renews what is there.
#[test]
fn an_install_without_names_keeps_to_those_that_are_there() {
    let w = World::new();
    let dir = w.path("shims");
    let there = |name: &str| {
        dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
            .try_exists()
            .unwrap()
    };
    let install = |names: &[&str]| {
        let args = [&["front", "install", dir.to_str().unwrap()], names].concat();
        assert_eq!(run_out(&w, &args, &[]).0, 0);
    };
    install(&["git"]);
    install(&[]);
    assert!(there("git") && there("run") && !there("cargo"));
}

#[test]
fn no_real_tool_is_127() {
    let f = front(None);
    assert_eq!(f.start(&["build"], "0").finish().code(), Some(127));
}

/// This program as the stand-in tool or as another part of a test, by what [`PART`] says.
const PART: &str = "FRONT_TEST_PART";
const ME: &[&str] = &["front::a_part_of_another_test", "--exact", "--nocapture"];
/// What a part ends with when its test is gone.
const LEFT_ALONE: i32 = 9;

impl Front {
    /// The front with this program as its tool.
    fn with_me() -> Front {
        let f = front(None);
        let tool = f.w.path("real").join(f.cargo.file_name().unwrap());
        std::fs::copy(std::env::current_exe().unwrap(), tool).unwrap();
        f
    }
}

/// Not a test of its own.
#[test]
fn a_part_of_another_test() {
    let part = std::env::var(PART).unwrap_or_default();
    if !part.is_empty() {
        // The test holds the other end of its input: that closes however the test ends.
        std::thread::spawn(|| {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            std::process::exit(LEFT_ALONE)
        });
    }
    let code = match part.as_str() {
        "waits" => {
            let go = PathBuf::from(std::env::var_os("GO").unwrap());
            wait_until("the test lets it go", || go.try_exists().unwrap());
            3
        }
        #[cfg(windows)]
        "console" => windows::console(),
        #[cfg(windows)]
        "hears" => windows::hears(),
        _ => return,
    };
    std::process::exit(code);
}

/// Nothing of these tests outlives a test that is stopped.
#[test]
fn a_part_ends_when_its_test_is_gone() {
    let f = Front::with_me();
    let mut c = f.command(ME);
    c.env(PART, "waits")
        .env("GO", f.w.flag())
        .stdin(Stdio::piped());
    let mut g = Guard {
        child: Held::start(c),
        label: "the front".into(),
    };
    drop(g.child.stdin.take());
    assert_eq!(g.finish().code(), Some(LEFT_ALONE));
}

/// The record begins beside a command that runs, and the command's exit code is its own.
#[test]
fn a_command_that_runs_is_on_record() {
    let f = Front::with_me();
    let mut c = f.command(ME);
    c.env("DEVKIT_RECORD", "1")
        .env(PART, "waits")
        .stdin(Stdio::piped())
        .env("GO", f.w.flag());
    let mut g = Guard {
        child: Held::start(c),
        label: "the front".into(),
    };
    // Its log is there; Windows lets nobody read it while it is written.
    let runs = f.w.path("dev-targets/runs/cargo");
    wait_until("its record begins", || {
        std::fs::read_dir(&runs).is_ok_and(|mut logs| logs.next().is_some())
    });
    f.w.release();
    assert_eq!(g.finish().code(), Some(3));
    if cfg!(windows) {
        // The front was the last that could write it. On Unix a helper does it later (`shim`).
        let ends = below(&runs).into_iter().filter_map(|(log, _)| {
            let end = paddock_run::capture::read_end_of(&log).unwrap();
            end.map(|end| end.exit)
        });
        assert_eq!(ends.collect::<Vec<_>>(), [3]);
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::System::Console::{
        CTRL_C_EVENT, GenerateConsoleCtrlEvent, SetConsoleCtrlHandler,
    };

    /// What the tool ends with when it heard the Ctrl-C.
    const HEARD: i32 = 5;

    /// A tool that means something of its own by a Ctrl-C, as an editor does.
    pub fn hears() -> i32 {
        static CTRL_C: AtomicBool = AtomicBool::new(false);
        ctrlc::set_handler(|| CTRL_C.store(true, Ordering::SeqCst)).unwrap();
        std::fs::write(std::env::var("READY").unwrap(), "").unwrap();
        wait_until("the key", || CTRL_C.load(Ordering::SeqCst));
        HEARD
    }

    /// A console with the front in it, where somebody presses Ctrl-C.
    #[allow(unsafe_code)]
    pub fn console() -> i32 {
        // SAFETY: takes no pointer. A parent may have told this process and what it starts to ignore the key.
        unsafe { SetConsoleCtrlHandler(None, 0) };
        ctrlc::set_handler(|| {}).unwrap();
        let ready = PathBuf::from(std::env::var_os("READY").unwrap());
        let mut front = paddock_env::command::attached_command(std::env::var_os("FRONT").unwrap())
            .args(ME)
            .env(PART, "hears")
            .spawn()
            .unwrap();
        wait_until("the tool runs", || ready.try_exists().unwrap());
        // SAFETY: takes no pointer; 0 names every program of this console, which is this test's own.
        assert_ne!(unsafe { GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) }, 0);
        front.wait().unwrap().code().unwrap()
    }

    /// The key goes to every program of the console. The front does not end by it, nor before the tool, whose own answer comes back.
    #[test]
    fn a_ctrl_c_at_a_console_is_left_to_the_tool() {
        for record in ["0", "1"] {
            let f = Front::with_me();
            let me = std::env::current_exe().unwrap();
            // Started without a window, a program has a console of its own that nobody sees.
            let mut c = TestCommand::new(&me);
            base_env(&mut c, &f.w);
            let path = [f.w.path("shims"), f.w.path("real")];
            c.args(ME)
                .env(PART, "console")
                .stdin(Stdio::piped())
                .env("DEVKIT_RECORD", record)
                .env("FRONT", &f.cargo)
                .env("READY", f.w.path("ready"))
                .env("PATH", std::env::join_paths(path).unwrap())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let mut g = Guard {
                child: Held::start(c),
                label: "a console".into(),
            };
            assert_eq!(g.finish().code(), Some(HEARD), "record = {record}");
        }
    }
}
