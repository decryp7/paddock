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
    assert!(f.cargo.exists() && !git.exists());
    let dir = f.w.path("shims");
    let (code, _, err) = run_out(
        &f.w,
        &["front", "install", dir.to_str().unwrap(), "git"],
        &[],
    );
    assert_eq!(code, 0, "{err}");
    assert!(git.exists());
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

/// The troubleshooting log of the world.
fn own_log(f: &Front) -> String {
    let files = std::fs::read_dir(f.w.root().join("logs")).unwrap();
    let text =
        |file: std::io::Result<std::fs::DirEntry>| std::fs::read_to_string(file.unwrap().path());
    files.map(|file| text(file).unwrap()).collect()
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

/// The hook of an agent refuses here; the front lets a command run that it cannot judge, and says so in the log.
#[test]
fn rules_that_cannot_be_read_stop_no_typed_command() {
    let f = front(Some(Actions::new().exit(7)));
    let dir = rules_in(&f, "damaged");
    assert_eq!(typed(&f, &dir, &["test"], &[AGENT]), (7, String::new()));
    let log = own_log(&f);
    assert!(log.contains("no command rule judged"), "{log}");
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
        err.contains("nothing was installed") && err.contains("no git checkout"),
        "{err}"
    );
    assert!(!dir.exists());
}

/// Without names, an install renews what is there.
#[test]
fn an_install_without_names_keeps_to_those_that_are_there() {
    let w = World::new();
    let dir = w.path("shims");
    let there = |name: &str| {
        dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
            .exists()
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
            wait_until("the test lets it go", || go.exists());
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
        wait_until("the tool runs", || ready.exists());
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

/// Measurement only: what the command rules cost each call, with a release build.
#[test]
fn measure_what_the_rules_cost_a_call() {
    use std::io::Write as _;
    use std::time::Instant;
    let w = World::new();
    let run = PathBuf::from(BIN);
    let (shims, real, proj) = (w.path("shims"), w.path("real"), w.path("proj"));
    std::fs::create_dir_all(&real).unwrap();
    std::fs::create_dir_all(proj.join(".git/devkit")).unwrap();
    let rules = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.agent-commands.toml"
    ))
    .unwrap();
    std::fs::write(
        proj.join(".git/devkit/agent-commands.toml"),
        format!("# In force. Written from commit abc of x\n{rules}"),
    )
    .unwrap();
    std::fs::write(proj.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let _tool = StandIn::new(&real, "cargo")
        .answers(Actions::new())
        .install()
        .unwrap();
    let mut c = TestCommand::new(&run);
    base_env(&mut c, &w);
    assert!(
        c.args(["front", "install", shims.to_str().unwrap()])
            .status()
            .unwrap()
            .success()
    );
    let exe = |dir: &std::path::Path, name: &str| {
        dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
    };
    let long = format!(
        "cd {} && {}git -C /x status && for i in 1 2 3; do echo \"$i\" | sed s/1/2/; done",
        proj.display(),
        "FOO=bar grep -rn 'x y' src | sort -u && ".repeat(40)
    );
    let call = |cmd: &str| {
        serde_json::json!({"tool_name": "Bash", "cwd": proj, "tool_input": {"command": cmd}})
            .to_string()
    };
    // name, program, words, agent, standard input, exit code
    type Way<'a> = (&'a str, PathBuf, Vec<&'a str>, bool, String, i32);
    let ways: Vec<Way> = vec![
        (
            "the tool itself",
            exe(&real, "cargo"),
            vec!["build"],
            false,
            String::new(),
            0,
        ),
        (
            "the tool itself again",
            exe(&real, "cargo"),
            vec!["build"],
            false,
            String::new(),
            0,
        ),
        (
            "front, a person",
            exe(&shims, "cargo"),
            vec!["build"],
            false,
            String::new(),
            0,
        ),
        (
            "front, an agent, allowed",
            exe(&shims, "cargo"),
            vec!["build"],
            true,
            String::new(),
            0,
        ),
        (
            "front, an agent, refused",
            exe(&shims, "cargo"),
            vec!["test"],
            true,
            String::new(),
            77,
        ),
        (
            "run --version",
            exe(&shims, "run"),
            vec!["--version"],
            false,
            String::new(),
            0,
        ),
        (
            "hook, short line",
            exe(&shims, "run"),
            vec!["hook", "pre-tool-use"],
            true,
            call("git status"),
            0,
        ),
        (
            "hook, line of 2 KB",
            exe(&shims, "run"),
            vec!["hook", "pre-tool-use"],
            true,
            call(&long),
            0,
        ),
        (
            "hook, refused",
            exe(&shims, "run"),
            vec!["hook", "pre-tool-use"],
            true,
            call("git push --force"),
            0,
        ),
    ];
    let mut took = vec![Vec::new(); ways.len()];
    let mut order = 7usize;
    for _ in 0..150 * ways.len() {
        // A simple walk through the ways in changing order.
        order = (order * 1103515245 + 12345) % (1 << 31);
        let k = (order >> 8) % ways.len();
        let (_, program, words, agent, input, code) = &ways[k];
        let mut c = TestCommand::new(program);
        base_env(&mut c, &w);
        c.env("PATH", std::env::join_paths([&shims, &real]).unwrap())
            .env("DEVKIT_RECORD", "0")
            .env("CLAUDE_PROJECT_DIR", &proj);
        if *agent {
            c.env(AGENT.0, AGENT.1);
        }
        c.args(words)
            .current_dir(&proj)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // clock: data — measured and printed; no verdict hangs on it
        let start = Instant::now();
        let mut child = c.spawn().unwrap();
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let ended = child.wait().unwrap();
        // clock: data — measured and printed; no verdict hangs on it
        took[k].push(start.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(ended.code(), Some(*code), "{}", ways[k].0);
    }
    let mut out = String::new();
    for (way, t) in ways.iter().zip(&mut took) {
        t.sort_by(f64::total_cmp);
        out += &format!(
            "{}: n {} median {:.1} fastest {:.1} ms\n",
            way.0,
            t.len(),
            t[t.len() / 2],
            t[0]
        );
    }
    panic!("measured\n{out}");
}
