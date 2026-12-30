//! The hook's line for `./dev next hook`, through a shell as Claude Code runs it, with a made-up session on every system.
#![allow(clippy::unwrap_used)]

use crate::roadmap_sample::{ok, tide_tables};
use devkit_next::{CheckIn, Quiet};
use paddock_dev::ci_tool::Ran;
#[cfg(not(target_os = "macos"))]
use paddock_dev::ci_tool::ToolCall;
use paddock_dev::next::look::{Ask, Looked};
use paddock_dev::next::session::LINE;
use paddock_dev::next::watch::Settings;
use paddock_run::mask::Secrets;
use paddock_testkit::stand_in::Installed;
use paddock_testkit::wait::wait_until;
use paddock_testkit::{Actions, StandIn, TestChild, TestCommand};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
#[cfg(not(target_os = "macos"))]
use std::{collections::HashMap, time::Duration};

/// It stands in every text of the input, and nothing repeats it.
const SECRET: &str = "seven-bells-and-a-gale";

/// The shell of the hooks; on Windows the one of Git, with its programs.
fn shell() -> TestCommand {
    if cfg!(windows) {
        gits("usr/bin/sh.exe")
    } else {
        TestCommand::new("sh")
    }
}

/// A shell in the folder of Git for Windows.
fn gits(shell: &str) -> TestCommand {
    let out = TestCommand::new("git").arg("--exec-path").output().unwrap();
    let exec = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let git = exec.ancestors().nth(3).unwrap();
    let mut sh = TestCommand::new(git.join(shell));
    sh.path_first(&git.join("usr").join("bin"));
    sh
}

/// A project, and a session of Claude Code that is this test.
struct Rig {
    _dir: tempfile::TempDir,
    at: PathBuf,
    claude: PathBuf,
    /// The program behind it, which keeps its calls.
    list: Option<Installed>,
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
            list: None,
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
        paddock_testkit::exe::write_program(&file, format!("#!/bin/sh\n{body}\n").as_bytes()).unwrap();
    }

    /// Claude Code lists the session as one that works in `folder`.
    fn listed(&mut self, folder: &Path, status: &str) {
        let row = serde_json::json!([{"pid": self.pid, "sessionId": "tide", "kind": "interactive", "cwd": folder, "status": status,
            "name": SECRET}]);
        let bin = self.side("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let list = Actions::new().stdout(&row.to_string());
        let made = StandIn::new(&bin, "claude")
            .records_args()
            .exit(3)
            .when_args(&["agents", "--json"], list);
        self.list = Some(made.install().unwrap());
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
        self.hook_from("", |_| (), input)
    }

    /// The same, when the session did `first` and has these variables.
    fn hook_from(&self, first: &str, env: impl Fn(&mut TestCommand), input: &str) -> TestChild {
        self.hook_in(self::shell(), first, env, input)
    }

    fn hook_in(&self, mut sh: TestCommand, first: &str, env: impl Fn(&mut TestCommand), input: &str) -> TestChild {
        crate::dev_bin::harden(&mut sh).args(["-c", &format!("{first}{LINE}")]);
        env(self.in_session(&mut sh));
        self.heard(&mut sh, input)
    }

    fn heard(&self, command: &mut TestCommand, input: &str) -> TestChild {
        let mut child = command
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

    /// Somebody looked two hours ago, for the first time.
    fn two_hours_later(&self) {
        let file = self.side("state/next/record.json");
        let mut record: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let earlier = |at: &mut serde_json::Value| *at = (at.as_i64().unwrap() - 7_200).into();
        let kept = &mut record["kept"];
        earlier(&mut kept["checkedIn"]);
        earlier(&mut kept["looked"]);
        for note in kept["findings"].as_object_mut().unwrap().values_mut() {
            earlier(&mut note["begun"]);
        }
        std::fs::write(&file, record.to_string()).unwrap();
    }

    /// A first turn ended, somebody looked, and Esc stopped the next one.
    fn looked_once(&self, stop: &str) {
        let first = self.hook(stop);
        wait_until("the first look", || {
            paddock_testkit::path::is_file(self.side("state/next/record.json"))
        });
        self.done(&input("Interrupt", r#", "source": "user""#)).is(0, "");
        said(first).is(0, "");
    }

    fn git(&self, folder: &Path, args: &[&str]) {
        let done = paddock_dev::git_env::git().arg("-C").arg(folder).args(args).status();
        assert!(done.unwrap().success(), "git {args:?}");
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
    rig.two_hours_later();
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
    let kept = kept.map(|p| std::fs::read(p).unwrap_or_default());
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
    let mut session = TestCommand::new(stand_in.install().unwrap().program()).spawn().unwrap();
    rig.pid = session.id();
    rig.listed(&rig.at.clone(), "idle");
    let hook = rig.hook(&input("Stop", ""));
    rig.logged("begins to watch");
    session.kill().unwrap();
    session.wait().unwrap();
    said(hook).is(0, "");
    rig.logged("ends: the session is gone");
}

/// The harness may start the line through a shell of its own, and that one is what it ends. On Windows Git's shells hide the way up from here.
#[cfg(unix)]
#[test]
fn a_watcher_ends_with_the_shell_around_its_own() {
    let rig = Rig::new();
    let first = r#"[ -z "$INNER" ] || { i=$INNER; unset INNER; sh -c "$i"; exit $?; }; "#;
    let inner = |sh: &mut TestCommand| {
        sh.env("INNER", LINE);
    };
    let mut around = rig.hook_from(first, inner, &input("Stop", ""));
    rig.logged("begins to watch");
    around.kill().unwrap();
    rig.logged("ends: the harness ended the hook");
}

/// `bin\bash.exe` of Git for Windows is a program that starts the real shell and waits for it. The harness may take that one.
#[cfg(windows)]
#[test]
fn a_watcher_ends_with_the_starter_of_its_shell() {
    let rig = Rig::new();
    let mut starter = rig.hook_in(gits("bin/bash.exe"), "", |_| (), &input("Stop", ""));
    rig.logged("begins to watch");
    starter.kill().unwrap();
    rig.logged("ends: the harness ended the hook");
}

/// `./dev` may build for minutes first, and the harness may end the hook meanwhile.
#[test]
fn a_watcher_whose_shell_is_gone_before_it_looks_does_not_begin() {
    let rig = Rig::new();
    rig.dev("touch ../building; while ! [ -f ../built ]; do sleep 0.1; done; exec \"$DEV_UNDER_TEST\" \"$@\"");
    let mut shell = rig.hook(&input("Stop", ""));
    wait_until("the build", || paddock_testkit::path::is_file(rig.side("building")));
    shell.kill().unwrap();
    std::fs::write(rig.side("built"), "").unwrap();
    rig.logged("ends: the harness ended the hook");
    assert!(!rig.log().contains("begins to watch") && rig.free(), "{}", rig.log());
}

/// A terminal that a session opened lives on after it. The overview comes all the same, and only `--here` needs the session.
#[test]
fn an_overview_comes_also_when_the_session_is_gone() {
    let mut rig = Rig::new();
    rig.pid = paddock_testkit::process::NOBODY;
    let page = rig.next(&[]);
    let gone = format!(
        "This session is not watched: the process {} of the session has ended",
        paddock_testkit::process::NOBODY
    );
    assert!(page.contains("WATCHER  watches nobody") && page.contains(&gone), "{page}");
    let here = rig.next(&["--here"]);
    assert!(
        here.contains("error: This session is not watched: the process") && !here.contains("WATCHER"),
        "{here}"
    );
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
    rig.git(&main, &["worktree", "add", "-q", "--detach", tree.to_str().unwrap()]);
    std::fs::remove_file(rig.side("state/next/place.json")).unwrap();
    rig.listed(&tree, "idle");
    // The page shows the last line, which says why nobody is watched. A window that isn't meant leaves it there.
    let before = rig.log();
    rig.done(&input("Stop", "")).is(0, "");
    assert!(rig.free() && rig.log() == before, "{}", rig.log());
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

/// A look comes every minute. This one has an entry in building, its checkout and every setting to read.
#[cfg(unix)]
#[test]
fn a_look_asks_git_each_question_once() {
    let rig = Rig::new();
    ok(&rig.at, &["roadmap", "add", "Tables for 2027", "--next"]);
    ok(&rig.at, &["roadmap", "start", "1", "--branch", "tables-2027"]);
    crate::next::silent_for_two_hours(&rig.at, "tables-2027");
    rig.git(&rig.at, &["config", "devkit.hasno", "landing, nightly"]);
    let (bin, asked) = (rig.side("counts"), rig.side("asked.txt"));
    std::fs::create_dir(&bin).unwrap();
    let exec = TestCommand::new("git").arg("--exec-path").output().unwrap();
    let real = format!("{}/git", String::from_utf8_lossy(&exec.stdout).trim());
    let body = format!("#!/bin/sh\necho \"$*\" >> '{}'\nexec '{real}' \"$@\"\n", asked.display());
    paddock_testkit::exe::write_program(bin.join("git"), body.as_bytes()).unwrap();
    let mut dev = crate::dev_bin::command();
    let out = rig.in_session(dev.arg("next")).path_first(&bin).output().unwrap();
    let page = String::from_utf8_lossy(&out.stdout);
    assert!(page.contains("STAND STILL"), "{page} {}", String::from_utf8_lossy(&out.stderr));
    let asked = std::fs::read_to_string(asked).unwrap();
    let mut each: Vec<&str> = asked.lines().collect();
    each.sort_unstable();
    let twice: Vec<_> = each.windows(2).filter(|two| two[0] == two[1]).collect();
    // These 13, measured on 29 December 2026: `--local` is a question of its own, because only git leaves out the files it includes.
    assert!(
        twice.is_empty() && each.len() <= 13,
        "{} questions, twice: {twice:#?}\n{asked}",
        each.len()
    );
}

/// Where the session works now says nothing about the project. `./dev` runs in the project, whose folder may have spaces in its name.
#[test]
fn the_line_goes_to_the_project_first() {
    let rig = Rig::new();
    let project = rig.side("the tide tables");
    std::fs::create_dir(&project).unwrap();
    rig.git(&project, &["init", "-q"]);
    let below = project.join("tables/2027");
    std::fs::create_dir_all(&below).unwrap();
    let here = "#!/bin/sh\ntest \"$(pwd -P)\" = \"$(cd \"$(dirname \"$0\")\" && pwd -P)\" && test -f mark || exit 5\n";
    paddock_testkit::exe::write_program(project.join("dev"), here.as_bytes()).unwrap();
    std::fs::write(project.join("mark"), "").unwrap();
    let other = rig.side("other");
    std::fs::create_dir(&other).unwrap();
    rig.git(&other, &["init", "-q"]);
    let tree = rig.side("tree");
    rig.git(&rig.at, &["worktree", "add", "-q", "--detach", tree.to_str().unwrap()]);
    for folder in [&other, &tree, &project] {
        let from = |sh: &mut TestCommand| {
            sh.current_dir(folder).env("CLAUDE_PROJECT_DIR", &project);
        };
        said(rig.hook_from("", from, "")).is(0, "");
    }
    // A session that began below the top of the project.
    let began_below = |sh: &mut TestCommand| {
        sh.current_dir(&below).env("CLAUDE_PROJECT_DIR", &below);
    };
    said(rig.hook_from("", began_below, "")).is(0, "");
    // Windows keeps a folder that a program is in.
    if !cfg!(windows) {
        let to = |sh: &mut TestCommand| {
            sh.env("CLAUDE_PROJECT_DIR", &project);
        };
        said(rig.hook_from("mkdir gone; cd gone; rmdir ../gone; ", to, "")).is(0, "");
    }
    // It stops no turn, and the next look says it.
    let nowhere = rig.side("nowhere");
    let no_checkout = rig.side("home");
    let rows: [(Option<&Path>, &str, &str); 4] = [
        (None, "'': ", "not a git repository"),
        (Some(Path::new("")), "'': ", "not a git repository"),
        (Some(&nowhere), "nowhere': ", "cd: "),
        (Some(&no_checkout), "home': ", "not a git repository"),
    ];
    for (value, shown, why) in rows {
        let odd = |sh: &mut TestCommand| {
            match value {
                Some(value) => sh.env("CLAUDE_PROJECT_DIR", value),
                None => sh.env_remove("CLAUDE_PROJECT_DIR"),
            };
        };
        said(rig.hook_from("", odd, "")).is(1, "");
        let next = rig.next(&[]);
        assert!(
            next.contains("no project is at CLAUDE_PROJECT_DIR") && next.contains(shown) && next.contains(why),
            "{next}"
        );
    }
    // Git's first line says what is wrong, and advice follows it.
    let refuses = concat!(
        "git() { echo \"fatal: detected dubious ownership in repository at '/tide'\" >&2; ",
        "echo 'To add an exception for this directory, call:' >&2; return 128; }; "
    );
    said(rig.hook_from(refuses, |_| (), "")).is(1, "");
    let next = rig.next(&[]);
    assert!(
        next.contains("': fatal: detected dubious ownership") && !next.contains("To add"),
        "{next}"
    );
}

/// Two windows have one file for the errors. What one of them says stays whole when the hook of the other one begins meanwhile.
#[test]
fn the_hooks_share_the_file_of_the_errors() {
    let rig = Rig::new();
    let file = rig.side("state/next/hook.err");
    let said_so = || std::fs::read_to_string(&file).unwrap_or_default();
    rig.dev(concat!(
        "read -r who; echo \"$who begins\" >&2; ",
        "if [ \"$who\" = one ]; then while [ ! -f go ]; do sleep 0.1; done; fi; echo \"$who ends\" >&2"
    ));
    let one = rig.hook("one\n");
    wait_until("the first words", || said_so() == "one begins\n");
    rig.done("two\n").is(0, "");
    std::fs::write(rig.at.join("go"), "").unwrap();
    said(one).is(0, "");
    assert_eq!(said_so(), "two begins\ntwo ends\none ends\n");
    // Nobody can write there. That stops no turn either.
    let nobody = rig.side("a file");
    std::fs::write(&nobody, "").unwrap();
    let to = |sh: &mut TestCommand| {
        sh.env("PADDOCK_PREPUSH_STATE", &nobody);
    };
    assert_eq!(said(rig.hook_from("", to, "")).code, Some(1));
}

/// The two files may hold what a program printed, and the page hides the secrets in it.
#[test]
fn the_page_hides_a_secret_in_the_last_lines() {
    let rig = Rig::new();
    rig.next(&["--here"]);
    for file in ["state/next/log.txt", "state/next/hook.err", "home/next-hook.err"] {
        let file = rig.side(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, format!("the server refused {SECRET}, sorry\n")).unwrap();
    }
    let mut dev = crate::dev_bin::command();
    let out = rig.in_session(dev.arg("next")).env("TIDE_TOKEN", SECRET).output().unwrap();
    let page = String::from_utf8_lossy(&out.stdout);
    assert_eq!(page.matches("last said: the server refused ").count(), 3, "{page}");
    assert!(!page.contains(SECRET) && page.contains(", sorry"), "{page}");
}

/// Both are noted without the list of the sessions, which can take a while. And what happened before the last end of a turn changes nothing.
#[test]
fn an_esc_and_a_failed_turn_are_noted_at_once() {
    let rig = Rig::new();
    let first = rig.hook(&input("Stop", ""));
    rig.logged("begins to watch");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let earlier = (now - 3_600).to_string();
    let mut dev = crate::dev_bin::command();
    let shell = std::process::id().to_string();
    rig.in_session(dev.args(["next", "hook", "--at", &earlier, "--shell", &shell]));
    let esc = input("Interrupt", r#", "source": "user""#);
    said(rig.heard(&mut dev, &esc)).is(0, "");
    // The watcher would see a pause only at its next look.
    let place = std::fs::read_to_string(rig.side("state/next/place.json")).unwrap();
    let place = devkit_next::Place::parse(&place).unwrap();
    assert!(place.watcher.is_some() && place.paused.is_none(), "{place:?}");
    let runs = rig.next(&[]);
    assert!(runs.contains("WATCHER  runs, for this session since"), "{runs}");
    rig.done(&esc).is(0, "");
    said(first).is(0, "");
    let calls = || rig.list.as_ref().unwrap().calls().unwrap().len();
    let before = calls();
    assert!(before > 0, "the end of a turn asks for the list");
    rig.done(&esc).is(0, "");
    rig.done(&input("StopFailure", r#", "error": "overloaded""#)).is(0, "");
    assert_eq!(calls(), before);
}

/// The check-in is due, and the real answers hold it back: an open question in the list of the sessions, and the clock in the quiet hours.
#[test]
fn an_open_question_and_the_quiet_hours_hold_a_wake_up_back() {
    let mut rig = Rig::new();
    let stop = input("Stop", "");
    let esc = input("Interrupt", r#", "source": "user""#);
    rig.looked_once(&stop);
    rig.two_hours_later();
    rig.listed(&rig.at.clone(), "waiting");
    let held = rig.hook(&stop);
    rig.logged("wakes nobody: a question or a permission is open in the session");
    rig.done(&esc).is(0, "");
    said(held).is(0, "");
    rig.listed(&rig.at.clone(), "idle");
    rig.two_hours_later();
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let around = [1_435, 60]
        .map(|m| (secs / 60 + m) % 1_440)
        .map(|m| format!("{:02}:{:02}", m / 60, m % 60));
    rig.git(&rig.at, &["config", "devkit.quiet", &around.join("-")]);
    let utc = |sh: &mut TestCommand| {
        sh.env("TZ", "UTC");
    };
    let quiet = rig.hook_from("", utc, &stop);
    rig.logged("wakes nobody: these are the quiet hours");
    rig.done(&esc).is(0, "");
    said(quiet).is(0, "");
}

/// Only the watcher knows that no helper is at work. Then an entry stands still for certain, although it isn't silent for long enough yet.
#[test]
fn the_look_knows_the_helpers_of_the_session() {
    let rig = Rig::new();
    rig.git(&rig.at, &["config", "devkit.silence", "3h"]);
    rig.git(&rig.at, &["config", "devkit.checkin", "off"]);
    ok(&rig.at, &["roadmap", "add", "Tables for 2027", "--next"]);
    ok(&rig.at, &["roadmap", "start", "1", "--branch", "tables-2027"]);
    std::fs::create_dir_all(rig.side("run/runs")).unwrap();
    rig.next(&["--here"]);
    let alone = r#"{"hook_event_name": "Stop", "session_id": "tide", "background_tasks": [], "session_crons": []}"#;
    crate::next::silent_for_two_hours(&rig.at, "tables-2027");
    rig.looked_once(alone);
    rig.two_hours_later();
    let woken = rig.done(alone);
    assert_eq!(woken.code, Some(2), "{}: {}", woken.err, rig.log());
    assert!(woken.err.contains("no sign of work on entry 1"), "{}", woken.err);
}

fn asked(last: Settings, watcher: u32) -> Ask {
    let watcher = paddock_proc::ProcessId::of(watcher).unwrap();
    Ask {
        last,
        helpers: Ok(0),
        watcher: (watcher.pid(), watcher.started().as_micros()),
    }
}

/// A setting that can't be read keeps its last value at the next look, and somebody hears of it. In the quiet hours nothing else is asked.
#[test]
fn a_look_goes_on_with_the_last_good_settings() {
    let rig = Rig::new();
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let around = [1_435, 60]
        .map(|m| (secs / 60 + m) % 1_440)
        .map(|m| format!("{:02}:{:02}", m / 60, m % 60))
        .join("-");
    rig.git(&rig.at, &["config", "devkit.quiet", &around]);
    rig.git(&rig.at, &["config", "devkit.checkin", "often"]);
    let every = CheckIn::parse("15m").unwrap();
    let last = Settings {
        every,
        ..Settings::default()
    };
    let mut dev = crate::dev_bin::command();
    rig.in_session(dev.args(["next", "hook", "--look"])).env("TZ", "UTC");
    let ask = serde_json::to_string(&asked(last, std::process::id())).unwrap();
    let done = said(rig.heard(&mut dev, &ask));
    assert_eq!(done.code, Some(0), "{}", done.err);
    let ran = Ok(Ran {
        success: true,
        code: Some(0),
        how: "exit 0".into(),
        gave_up: false,
        stdout: Ok(done.out),
        stderr: String::new(),
    });
    let looked = Looked::of(ran, &Secrets::of_process());
    let settings = looked.settings.unwrap();
    assert_eq!((settings.every, settings.quiet), (every, Quiet::parse(&around).ok()));
    assert!(looked.wrong.starts_with("devkit.checkin keeps its last value"), "{}", looked.wrong);
    assert!(matches!(looked.judged, Ok(None)), "{:?}", looked.judged);
}

/// Nothing of a look stays behind that hangs in one of its programs. Not on macOS: the runner there is a person's own computer, and this ends
/// programs.
#[cfg(not(target_os = "macos"))]
mod a_look_that_hangs {
    use super::*;
    use paddock_dev::next::look::UnderWay;
    use paddock_proc::ProcessId;
    use paddock_testkit_start::recorded::read_pid_file;

    /// A git that says who it is and then does nothing.
    fn hanging(rig: &Rig) -> (PathBuf, PathBuf) {
        let bin = rig.side("hangs");
        std::fs::create_dir(&bin).unwrap();
        let pid = rig.side("git.pid");
        let file = paddock_testkit::stand_in::template_literal(pid.to_str().unwrap());
        let does = Actions::new()
            .writes_atomically(&file, "{pid}\n")
            .sleeps(Duration::from_secs(50))
            .writes(&rig.side("ran out"), "");
        StandIn::new(&bin, "git").answers(does).install().unwrap();
        (bin, pid)
    }

    fn begun(pid: &Path) -> ProcessId {
        read_pid_file(pid, "the git that hangs").expect_running("the git that hangs")
    }

    /// Somebody ended it: it didn't just run out.
    fn gone(rig: &Rig, git: ProcessId) {
        wait_until("the end of the git", || git.has_ended());
        assert!(!paddock_testkit::path::is_file(rig.side("ran out")));
    }

    #[test]
    fn ends_with_its_handle() {
        let rig = Rig::new();
        let (bin, pid) = hanging(&rig);
        let mut dev = crate::dev_bin::command();
        rig.in_session(&mut dev).path_first(&bin);
        let text = |s: &std::ffi::OsStr| s.to_str().unwrap().to_string();
        let mut env: HashMap<String, String> = paddock_dev::process_env::vars().collect();
        env.extend(dev.get_envs().filter_map(|(k, v)| Some((text(k), text(v?)))));
        let call = ToolCall::new(crate::dev_bin::PATH).args(["next", "hook", "--look"]);
        let call = call.pass(env.keys().cloned()).cwd(&rig.at);
        let look = UnderWay::begin(Ok(call), &asked(Settings::default(), std::process::id()), env);
        let git = begun(&pid);
        assert!(look.looked().is_none() && !git.has_ended());
        drop(look);
        gone(&rig, git);
    }

    /// Nobody holds the handle any more.
    #[test]
    fn ends_when_its_watcher_is_killed() {
        let rig = Rig::new();
        let (bin, pid) = hanging(&rig);
        let stand_in = StandIn::new(&rig.side("bin"), "watcher").sleeps(Duration::from_secs(50));
        let mut watcher = TestCommand::new(stand_in.install().unwrap().program()).spawn().unwrap();
        let mut dev = crate::dev_bin::command();
        rig.in_session(dev.args(["next", "hook", "--look"])).path_first(&bin);
        let ask = serde_json::to_string(&asked(Settings::default(), watcher.id())).unwrap();
        let look = rig.heard(&mut dev, &ask);
        let git = begun(&pid);
        watcher.kill().unwrap();
        watcher.wait().unwrap();
        gone(&rig, git);
        // How it ends is nobody's matter any more.
        said(look);
    }
}

/// Another window may have written since, and what it said is nothing about the one that watches.
#[test]
fn the_page_shows_what_the_running_watcher_said_last() {
    let rig = Rig::new();
    let hook = rig.hook(&input("Stop", ""));
    rig.logged("begins to watch");
    let log = rig.side("state/next/log.txt");
    let mut text = std::fs::read_to_string(&log).unwrap();
    text.push_str("2026-12-29T00:00:00Z [1] ends: a newer watcher took over\n");
    std::fs::write(&log, text).unwrap();
    // Nor is a hook that found no project somewhere else.
    std::fs::create_dir_all(rig.side("home")).unwrap();
    std::fs::write(rig.side("home/next-hook.err"), "no project: elsewhere\n").unwrap();
    let page = rig.next(&[]);
    assert!(!page.contains("elsewhere"), "{page}");
    assert!(page.contains("begins to watch") && !page.contains("a newer watcher"), "{page}");
    said(rig.hook(&input("Interrupt", r#", "source": "user""#))).is(0, "");
    said(hook).is(0, "");
    let page = rig.next(&[]);
    assert!(!page.contains("begins to watch"), "{page}");
    // Now nobody is watched, but a hook ran here after that error. The next one is newer.
    assert!(!page.contains("elsewhere"), "{page}");
    std::fs::write(rig.side("home/next-hook.err"), "no project: elsewhere\n").unwrap();
    let page = rig.next(&[]);
    assert!(page.contains("last said: no project: elsewhere"), "{page}");
}

/// The settings may still hold a line from before. Its watcher could not hear the end of its shell.
#[test]
fn a_line_that_does_not_name_its_shell_is_refused_with_the_next_step() {
    let rig = Rig::new();
    let mut dev = crate::dev_bin::command();
    rig.in_session(dev.args(["next", "hook", "--at", "1"]));
    let end = said(rig.heard(&mut dev, &input("Stop", "")));
    assert!(
        end.code == Some(1) && end.err.contains("./dev next settings"),
        "{:?} {}",
        end.code,
        end.err
    );
    assert!(rig.free());
}
