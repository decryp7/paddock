//! The hook's line for `./dev next hook`, through a shell as Claude Code runs it, with a made-up session on every system.
#![allow(clippy::unwrap_used)]

use crate::roadmap_sample::{ok, tide_tables};
use paddock_dev::next::session::LINE;
use paddock_testkit::wait::wait_until;
use paddock_testkit::{Actions, StandIn, TestChild, TestCommand};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

/// It stands in every text of the input, and nothing repeats it.
const SECRET: &str = "seven-bells-and-a-gale";

/// The shell of the hooks; on Windows the one of Git, with its programs.
fn shell() -> TestCommand {
    if !cfg!(windows) {
        return TestCommand::new("sh");
    }
    let out = TestCommand::new("git").arg("--exec-path").output().unwrap();
    let exec = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let bin = exec.ancestors().nth(3).unwrap().join("usr").join("bin");
    let mut sh = TestCommand::new(bin.join("sh.exe"));
    sh.path_first(&bin);
    sh
}

/// A project, and a session of Claude Code that is this test.
struct Rig {
    _dir: tempfile::TempDir,
    at: PathBuf,
    claude: PathBuf,
    pid: u32,
}

/// What the hook says of a turn that ended while a helper worked, and of one that Esc stopped.
fn input(event: &str, more: &str) -> String {
    format!(
        r#"{{"hook_event_name": "{event}", "session_id": "tide", "last_assistant_message": "{SECRET}", "transcript_path": "/{SECRET}",
        "background_tasks": [{{"id": "a", "type": "subagent", "status": "running", "description": "{SECRET}"}}],
        "session_crons": [{{"id": "b", "prompt": "{SECRET}"}}]{more}}}"#
    )
}

impl Rig {
    fn new() -> Rig {
        let (dir, at) = tide_tables();
        ok(&at, &["roadmap", "init"]);
        let hasno = paddock_dev::git_env::git()
            .arg("-C")
            .arg(&at)
            .args(["config", "devkit.hasno", "server, landing"])
            .status();
        assert!(hasno.unwrap().success());
        let mut rig = Rig {
            claude: PathBuf::new(),
            pid: std::process::id(),
            _dir: dir,
            at,
        };
        rig.dev("exec \"$DEV_UNDER_TEST\" \"$@\"");
        rig.listed(&rig.at.clone(), "idle");
        rig
    }

    fn side(&self, name: &str) -> PathBuf {
        self.at.parent().unwrap().join(name)
    }

    /// The project's `dev`.
    fn dev(&self, body: &str) {
        let file = self.at.join("dev");
        std::fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    /// Claude Code lists the session as one that works in `folder`.
    fn listed(&mut self, folder: &Path, status: &str) {
        let row = serde_json::json!([{"pid": self.pid, "sessionId": "tide", "kind": "interactive", "cwd": folder, "status": status,
            "name": SECRET}]);
        let bin = self.side("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let list = Actions::new().stdout(&row.to_string());
        let made = StandIn::new(&bin, "claude").exit(3).when_args(&["agents", "--json"], list);
        made.install().unwrap();
        self.claude = bin.join(if cfg!(windows) { "claude.exe" } else { "claude" });
    }

    fn in_session<'c>(&self, command: &'c mut TestCommand) -> &'c mut TestCommand {
        command
            .current_dir(&self.at)
            .env("PADDOCK_PREPUSH_STATE", self.side("state"))
            .env("DEVKIT_RUN_DIR", self.side("run"))
            .env("PADDOCK_DEV_HOME", self.side("home"))
            .env("DEV_UNDER_TEST", crate::dev_bin::PATH)
            .env("CLAUDE_PROJECT_DIR", &self.at)
            .env("CLAUDE_PID", self.pid.to_string())
            .env("CLAUDE_CODE_SESSION_ID", "tide")
            .env("CLAUDE_CODE_EXECPATH", &self.claude)
    }

    /// The hook has begun and heard `input`.
    fn hook(&self, input: &str) -> TestChild {
        let mut sh = shell();
        crate::dev_bin::harden(&mut sh).args(["-c", LINE]);
        let mut child = self
            .in_session(&mut sh)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A `dev` that ends without reading closes the pipe.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        child
    }

    fn done(&self, input: &str) -> Said {
        said(self.hook(input))
    }

    /// `./dev next` inside the session.
    fn next(&self, args: &[&str]) -> String {
        let mut dev = crate::dev_bin::command();
        let out = self.in_session(dev.arg("next").args(args)).output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.side("state/next/log.txt")).unwrap_or_default()
    }

    fn logged(&self, what: &str) {
        wait_until(what, || self.log().contains(what));
    }

    fn free(&self) -> bool {
        !paddock_testkit::path::is_file(self.side("state/next/place.json"))
    }
}

struct Said {
    code: Option<i32>,
    out: String,
    err: String,
}

fn said(child: TestChild) -> Said {
    let Output { status, stdout, stderr } = child.wait_with_output().unwrap();
    Said {
        code: status.code(),
        out: String::from_utf8(stdout).unwrap(),
        err: String::from_utf8(stderr).unwrap(),
    }
}

impl Said {
    #[track_caller]
    fn is(&self, code: i32, err: &str) {
        assert!(
            self.code == Some(code) && self.out.is_empty() && self.err == err,
            "{:?}: {} | {}",
            self.code,
            self.out,
            self.err
        );
    }
}

/// Only our own code together with our own first words wakes the session; whatever `./dev` says beside them stays out.
#[test]
fn the_line_wakes_only_for_our_own_words() {
    let rig = Rig::new();
    let ours = "From the devkit: a program";
    let rows = [
        (
            format!("echo building >&2; echo '{ours}'; echo 'Reason: x'; exit 93"),
            2,
            format!("{ours}\nReason: x\n"),
        ),
        (format!("echo '{ours}'"), 0, String::new()),
        (format!("echo '{ours}'; exit 2"), 1, String::new()),
        ("echo 'something else'; exit 93".into(), 1, String::new()),
        ("exit 93".into(), 1, String::new()),
        ("echo wrong >&2; exit 75".into(), 1, String::new()),
    ];
    for (body, code, err) in rows {
        rig.dev(&body);
        rig.done("").is(code, &err);
    }
    // The time is taken before `./dev` starts.
    rig.dev("test \"$1 $2 $3\" = 'next hook --at' && test \"$4\" -gt 1798000000 && exit 0; exit 5");
    rig.done("").is(0, "");
}

/// The way of one session: watched, stopped by Esc, watched again, and woken for a check-in that is over.
#[test]
fn a_session_is_watched_until_esc_and_woken_when_something_is_due() {
    let rig = Rig::new();
    let first = rig.hook(&input("Stop", ""));
    let file = rig.side("state/next/record.json");
    wait_until("the first look", || paddock_testkit::path::is_file(&file));
    let runs = rig.next(&[]);
    assert!(runs.contains("WATCHER  runs, for this session since"), "{runs}");
    assert!(runs.contains("own scheduled prompts, which wake it too: 1"), "{runs}");
    rig.done(&input("Interrupt", r#", "source": "user""#)).is(0, "");
    said(first).is(0, "");
    let paused = rig.next(&[]);
    assert!(
        paused.contains("WATCHER  paused since") && paused.contains("last said: "),
        "{paused}: {}",
        rig.log()
    );
    // Two hours ago somebody looked for the first time.
    let mut record: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let before = record["kept"]["checkedIn"].as_i64().unwrap() - 7_200;
    record["kept"]["checkedIn"] = before.into();
    std::fs::write(&file, record.to_string()).unwrap();
    let woken = rig.done(&input("Stop", ""));
    assert_eq!(woken.code, Some(2), "{}: {}", woken.err, rig.log());
    assert!(
        woken.out.is_empty() && woken.err.starts_with("From the devkit: a program, not the user."),
        "{}",
        woken.err
    );
    assert!(woken.err.contains("Reason: check-in, 30 minutes are over."), "{}", woken.err);
    let after = rig.next(&[]);
    assert!(
        after.contains("WATCHER  doesn't run: it woke the session at") && after.contains("last said: "),
        "{after}"
    );
    // Nothing of what the harness told stands anywhere.
    let kept = std::fs::read_dir(rig.side("state/next")).unwrap().map(|e| e.unwrap().path());
    let kept = kept
        .chain([rig.side("home/next-hook.err")])
        .map(|p| std::fs::read(p).unwrap_or_default());
    let all: Vec<u8> = kept.flatten().collect();
    assert!(!String::from_utf8_lossy(&all).contains(SECRET) && !after.contains(SECRET) && !woken.err.contains(SECRET));
}

/// The harness may end only its own shell, and a window can be killed. No watcher stays behind that nobody hears.
#[test]
fn a_watcher_ends_with_its_shell_and_with_its_session() {
    let rig = Rig::new();
    let mut shell = rig.hook(&input("Stop", ""));
    rig.logged("begins to watch");
    shell.kill().unwrap();
    rig.logged("ends: the harness ended the hook");
    let mut rig = Rig::new();
    let stand_in = StandIn::new(&rig.side("bin"), "session").sleeps(std::time::Duration::from_secs(50));
    stand_in.install().unwrap();
    let program = rig.side("bin").join(if cfg!(windows) { "session.exe" } else { "session" });
    let mut session = TestCommand::new(program).spawn().unwrap();
    rig.pid = session.id();
    rig.listed(&rig.at.clone(), "idle");
    let hook = rig.hook(&input("Stop", ""));
    rig.logged("begins to watch");
    session.kill().unwrap();
    session.wait().unwrap();
    said(hook).is(0, "");
    rig.logged("ends: the session is gone");
}

/// A helper's own end, a worktree and a list that fails take no place; an input that can't be read is an error that the next look shows.
#[test]
fn what_is_not_the_sessions_own_turn_takes_no_place() {
    let mut rig = Rig::new();
    rig.done(&input("Stop", r#", "agent_id": "a""#)).is(0, "");
    assert!(rig.free());
    rig.done(&format!("{{ \"{SECRET}\": ")).is(1, "");
    let next = rig.next(&["--here"]);
    assert!(
        next.contains("WATCHER  doesn't run,") && next.contains("last said: ") && !next.contains(SECRET),
        "{next}"
    );
    let main = rig.at.clone();
    let tree = main.parent().unwrap().join("tree");
    let made = paddock_dev::git_env::git()
        .arg("-C")
        .arg(&main)
        .args(["worktree", "add", "-q", "--detach"])
        .arg(&tree)
        .status();
    assert!(made.unwrap().success());
    std::fs::remove_file(rig.side("state/next/place.json")).unwrap();
    rig.listed(&tree, "idle");
    rig.done(&input("Stop", "")).is(0, "");
    assert!(rig.free());
    let no = rig.next(&["--here"]);
    assert!(no.contains("only a window in the main checkout can be watched"), "{no}");
    let quiet = rig.next(&[]);
    assert!(
        rig.free() && quiet.contains("WATCHER  watches nobody") && !quiet.contains("not watched"),
        "{quiet}"
    );
    rig.claude = rig.side("bin/nobody");
    // It asks again each minute, for as long as somebody would hear it.
    let mut shell = rig.hook(&input("Stop", ""));
    rig.logged("gave no list of the sessions");
    assert!(rig.free());
    shell.kill().unwrap();
    rig.logged("ends: the harness ended the hook");
}
