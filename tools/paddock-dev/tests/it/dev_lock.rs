//! `under_lock` of `./dev`: one run at a time on the whole machine (roadmap 1778). The tests run the text of `dev` itself, on every system.
//!
//! On Windows each CI job may start its programs from its own copy of Git, and Git's Unix layer keeps a lock in a list of its own copy: two
//! jobs held one lock at once and built one tool twice. So there each test runs with the holder and the waiter in different copies.
//!
//! No clock decides here: a waiter that says nothing has ended or got the lock, and both are read from its pipes.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_testkit::{TestChild, TestCommand};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// The lock's own part of `dev`: perl's text and the function that starts it.
fn lock_text() -> String {
    let dev = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dev");
    let text = std::fs::read_to_string(dev).unwrap().replace("\r\n", "\n");
    let from = text.find("\nunder_lock_pl='").expect("perl's text in dev") + 1;
    let rest = &text[from..];
    let function = rest.find("\nunder_lock() {").expect("the function in dev") + 1;
    let end = function + rest[function..].find('\n').unwrap();
    rest[..end].to_string()
}

/// The folders whose programs the holder and the waiter use: this system's own twice, on Windows two copies of Git.
#[cfg(not(windows))]
fn two_sides() -> Option<[Option<PathBuf>; 2]> {
    Some([None, None])
}

/// The Git this job runs with (the runner's private copy) and the installed one it was copied from. `None`: this Git is no copy, so there is
/// no second one to look at.
#[cfg(windows)]
fn two_sides() -> Option<[Option<PathBuf>; 2]> {
    let out = TestCommand::new("git").arg("--exec-path").output().unwrap();
    let exec = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let copy = exec.ancestors().nth(3).unwrap().to_path_buf();
    let owner = copy.join(paddock_dev::ci_isolation::git_copies::OWNER_FILE);
    if !owner.try_exists().unwrap() {
        return None;
    }
    let owner = std::fs::read_to_string(owner).unwrap();
    let installed = owner
        .lines()
        .find_map(|l| l.strip_prefix("installed="))
        .expect("the copy names the installed Git");
    Some([copy, PathBuf::from(installed)].map(|git| Some(git.join("usr").join("bin"))))
}

macro_rules! sides {
    () => {
        match two_sides() {
            Some(sides) => sides,
            None => paddock_testkit::not_measured!("this Git is no private copy, so there is no second copy that could overlook its lock"),
        }
    };
}

/// The longest wait, as `dev` gives it: no clock of a test decides.
const MOST: &str = "3600";

struct Lock {
    dir: tempfile::TempDir,
}

impl Lock {
    fn new() -> Lock {
        Lock::of(&lock_text())
    }

    fn of(text: &str) -> Lock {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("lock.sh"), format!("{text}\nunder_lock \"$@\"\n")).unwrap();
        Lock { dir }
    }

    fn file(&self) -> PathBuf {
        self.dir.path().join("the.lock")
    }

    /// Runs the shell text `under` under the lock, with the programs of `side`. In it `$DONE` names a file that the holder makes last.
    fn run(&self, side: &Option<PathBuf>, most: &str, under: &str) -> TestChild {
        let mut c = match side {
            Some(bin) => {
                let mut c = TestCommand::new(bin.join("sh.exe"));
                c.path_first(bin);
                c
            }
            None => TestCommand::new("sh"),
        };
        c.arg(self.dir.path().join("lock.sh"))
            .arg(self.file())
            .args([most, "building it", "sh", "-c", under])
            .env("DONE", self.dir.path().join("done"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c.spawn().unwrap()
    }

    /// A run that has the lock and keeps it until it is told to go on.
    fn holder(&self, side: &Option<PathBuf>, then: &str) -> TestChild {
        let mut holder = self.run(side, MOST, &format!("echo in; read -r go; {then}"));
        let mut line = String::new();
        BufReader::new(holder.stdout.as_mut().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "in", "the first run gets the lock");
        holder
    }
}

/// Reads until the run says one of `texts`; what it said instead when it ended.
fn says_one_of<'a>(run: &mut TestChild, texts: &[&'a str]) -> Result<&'a str, String> {
    let mut err = BufReader::new(run.stderr.as_mut().unwrap());
    let mut said = String::new();
    while err.read_line(&mut said).unwrap() > 0 {
        if let Some(text) = texts.iter().find(|t| said.contains(**t)) {
            return Ok(text);
        }
    }
    Err(said)
}

fn says_that_it_waits(waiter: &mut TestChild) -> Result<(), String> {
    says_one_of(waiter, &["another run is building it on this host; waiting for it"]).map(|_| ())
}

/// What the run printed, and its exit code.
fn end(mut run: TestChild) -> (Option<i32>, String, String) {
    drop(run.stdin.take());
    let (mut out, mut err) = (String::new(), String::new());
    run.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    run.stderr.take().unwrap().read_to_string(&mut err).unwrap();
    (run.wait().unwrap().code(), out.trim().to_string(), err)
}

#[test]
fn a_second_run_waits_until_the_first_one_is_done_and_the_exit_code_is_the_commands() {
    let sides = sides!();
    for (held_by, asked_by) in [(0, 1), (1, 0), (0, 0)] {
        let lock = Lock::new();
        let mut holder = lock.holder(&sides[held_by], "echo x >\"$DONE\"; exit 7");
        let mut waiter = lock.run(&sides[asked_by], MOST, "[ -e \"$DONE\" ] && echo after || echo beside");
        if let Err(said) = says_that_it_waits(&mut waiter) {
            panic!("two runs had the lock at once (holder {held_by}, asked by {asked_by}): {said}");
        }
        holder.stdin.take().unwrap().write_all(b"go\n").unwrap();
        assert_eq!(end(holder).0, Some(7));
        let (code, out, err) = end(waiter);
        assert_eq!((code, out.as_str()), (Some(0), "after"), "{err}");
        assert!(err.contains("dev: waited ") && err.contains(" s for the other run."), "{err}");
    }
}

/// Two jobs that install one toolchain take turns, on Windows from two copies of Git. The stand-in rustup says when it starts, goes on when
/// it is told to, and writes down when it finds another one at work. The stand-in `uname` makes every system take Windows' way.
#[test]
fn two_installs_of_one_toolchain_take_turns() {
    let sides = sides!();
    for (first, second) in [(0, 1), (1, 0), (0, 0)] {
        let dir = tempfile::tempdir().unwrap();
        let shims = dir.path().join("shims");
        std::fs::create_dir(&shims).unwrap();
        // The last file of an install is what makes a toolchain a finished one.
        let rustup = "#!/bin/sh\ncase \"$1 $2\" in\n  \"show home\") echo \"$RUSTUP_HOME\"; exit ;;\n  \"show \") echo \"Default host: h\"; exit ;;\n\
                      \x20 \"toolchain install\") ;;\n  *) exit 0 ;;\nesac\n\
                      mkdir \"$WORK/busy\" || echo beside >>\"$WORK/log\"\necho started >&2\n\
                      until [ -e \"$WORK/go\" ]; do sleep 0.1; done\n\
                      mkdir -p \"$RUSTUP_HOME/toolchains/1.90.0-h/lib/rustlib\"\n: >\"$RUSTUP_HOME/toolchains/1.90.0-h/lib/rustlib/multirust-channel-manifest.toml\"\n\
                      echo installed >>\"$WORK/log\"\nrmdir \"$WORK/busy\"\n";
        for (name, text) in [
            ("uname", "#!/bin/sh\necho MINGW64_NT-10.0\n"),
            ("rustup", rustup),
            ("rustc", "#!/bin/sh\nexit 0\n"),
            ("cargo", "#!/bin/sh\nexit 0\n"),
        ] {
            paddock_testkit::exe::write_program(shims.join(name), text).unwrap();
        }
        let install = |side: &Option<PathBuf>| {
            let mut c = match side {
                Some(bin) => {
                    let mut c = TestCommand::new(bin.join("sh.exe"));
                    c.path_first(bin);
                    c
                }
                None => TestCommand::new("sh"),
            };
            c.path_first(&shims)
                .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dev"))
                .args(["--install-toolchain", "1.90.0"])
                .current_dir(dir.path())
                .env("RUSTUP_HOME", dir.path().join("rustup"))
                .env("WORK", dir.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            c.spawn().unwrap()
        };
        let mut one = install(&sides[first]);
        assert_eq!(says_one_of(&mut one, &["started"]), Ok("started"));
        let mut two = install(&sides[second]);
        let waits = "another run is installing the toolchain 1.90.0 on this host; waiting for it";
        let said = says_one_of(&mut two, &[waits, "started"]);
        std::fs::write(dir.path().join("go"), "").unwrap();
        assert_eq!(said, Ok(waits), "started in {first}, then in {second}");
        for run in [one, two] {
            let (code, _, err) = end(run);
            assert_eq!(code, Some(0), "{err}");
        }
        assert_eq!(std::fs::read_to_string(dir.path().join("log")).unwrap(), "installed\ninstalled\n");
    }
}

/// A stand-in rustup whose pinned toolchain was never finished, in a folder with a blank. Its compiler writes down which toolchain it was asked for.
struct HalfMade {
    dir: tempfile::TempDir,
    pin: String,
}

impl HalfMade {
    /// Rustup keeps its toolchains in `place` when no RUSTUP_HOME is set.
    fn new(place: &str) -> HalfMade {
        let pin = std::fs::read_to_string(repo().join("rust-toolchain.toml")).unwrap();
        let pin = pin
            .lines()
            .find_map(|l| l.strip_prefix("channel = "))
            .unwrap()
            .trim_matches('"')
            .to_string();
        let dir = tempfile::Builder::new().prefix("a blank ").tempdir().unwrap();
        let shims = dir.path().join("shims");
        std::fs::create_dir(&shims).unwrap();
        let rustup = format!(
            "#!/bin/sh\nhome=${{RUSTUP_HOME:-$WORK/{place}}}\ncase \"$1 $2\" in\n  \"show home\") echo \"$home\" ;;\n  \"show \") echo \"Default host: h\" ;;\n  \
             \"toolchain install\")\n    mkdir -p \"$home/toolchains/{pin}-h/lib/rustlib\"\n    : >\"$home/toolchains/{pin}-h/{LAST_FILE}\" ;;\nesac\n"
        );
        let rustc = "#!/bin/sh\necho \"${RUSTUP_TOOLCHAIN:-by the file}\" >>\"$WORK/asked\"\nprintf '%s\\n' 'rustc 1.0.0' 'host: h' 'release: 1.0.0'\n";
        for (name, text) in [
            ("rustup", &*rustup),
            ("rustc", rustc),
            ("cargo", "#!/bin/sh\nexit 0\n"),
            ("rustfmt", "#!/bin/sh\nexit 0\n"),
        ] {
            paddock_testkit::exe::write_program(shims.join(name), text).unwrap();
        }
        let made = HalfMade { dir, pin };
        std::fs::create_dir_all(made.theirs(place).join("bin")).unwrap();
        made
    }

    fn theirs(&self, place: &str) -> PathBuf {
        self.dir.path().join(place).join("toolchains").join(format!("{}-h", self.pin))
    }

    fn dev(&self, named: &Path, args: &[&str], home: Option<&str>) -> (Option<i32>, String, String) {
        let mut c = TestCommand::new("sh");
        c.path_first(&self.dir.path().join("shims"))
            .arg(named)
            .args(args)
            .current_dir(repo())
            .env("WORK", self.dir.path())
            .env("HOME", self.dir.path().join("home"))
            .env("USERPROFILE", self.dir.path().join("profile"));
        for v in [
            "RUSTUP_HOME",
            "RUSTUP_TOOLCHAIN",
            "RUSTC",
            "CARGO_BUILD_RUSTC",
            "GITHUB_ENV",
            "PADDOCK_TOOLCHAIN_FAILED",
        ] {
            c.env_remove(v);
        }
        if let Some(home) = home {
            c.env("RUSTUP_HOME", self.dir.path().join(home));
        }
        let out = c.output().unwrap();
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (out.status.code(), text(&out.stdout), text(&out.stderr))
    }
}

const LAST_FILE: &str = "lib/rustlib/multirust-channel-manifest.toml";

fn repo() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap()
}

/// A half-made pinned toolchain is gone around on every system, also when `dev` is started by a path as `dev.cmd` gives it: on Windows with `\`
/// before the last name. The cases themselves are in `wrapper.rs`, on Unix.
#[test]
fn a_half_made_toolchain_is_gone_around_however_dev_is_named() {
    for named in [repo().join("dev"), PathBuf::from(format!("{}/dev", repo().display()))] {
        let made = HalfMade::new("rustup");
        let (code, said, err) = made.dev(&named, &["--install-toolchain", &made.pin], Some("rustup"));
        assert_eq!(code, Some(0), "{}: {err}", named.display());
        let ours = said.trim().replace('\\', "/");
        assert!(
            ours.ends_with(&format!("/rustup/.paddock-own/toolchains/{}-h", made.pin)),
            "[{said}] {err}"
        );
        assert!(Path::new(said.trim()).join(LAST_FILE).try_exists().unwrap(), "{said}");
        assert_eq!(
            std::fs::read_dir(made.theirs("rustup")).unwrap().count(),
            1,
            "theirs is left as it is"
        );
    }
}

/// Without RUSTUP_HOME, `dev` looks where rustup really keeps its toolchains, and HOME is not always the place: a half-made one there is not used
/// without a word, neither in the run that installs ours nor in the next one.
#[test]
fn a_half_made_toolchain_is_found_where_rustup_keeps_it() {
    for place in ["profile/.rustup", "else where"] {
        let made = HalfMade::new(place);
        // On Windows rustup takes the profile, also where another rustup's finished one stands below HOME.
        if cfg!(windows) && place.starts_with("profile") {
            let other = made.theirs("home/.rustup").join(LAST_FILE);
            std::fs::create_dir_all(other.parent().unwrap()).unwrap();
            std::fs::write(other, "").unwrap();
        }
        for run in ["the first run", "the next run"] {
            let asked = made.dir.path().join("asked");
            std::fs::write(&asked, "").unwrap();
            let (code, _, err) = made.dev(&repo().join("dev"), &["--ensure-toolchain"], None);
            assert_eq!(code, Some(0), "{place}, {run}: {err}");
            let warned = err
                .lines()
                .filter(|l| l.starts_with("::warning::./dev uses a toolchain of its own"))
                .count();
            assert_eq!(warned, 1, "{place}, {run}: {err}");
            let asked = std::fs::read_to_string(asked).unwrap().replace('\\', "/");
            let last = asked.lines().last().unwrap();
            assert!(
                last.ends_with(&format!("/{place}/.paddock-own/toolchains/{}-h", made.pin)),
                "{place}, {run}: {asked}"
            );
        }
    }
}

/// The holder ends without a word, and what it had started goes on: the lock is free at once, for the other copy of Git too.
#[test]
fn a_holder_that_was_killed_leaves_no_lock_behind() {
    let sides = sides!();
    let lock = Lock::new();
    // The parent of the command is the perl that holds the lock, a program of this test; 1 would mean that it is gone already.
    let mut holder = lock.holder(&sides[0], "[ \"$PPID\" -gt 1 ] && kill -9 \"$PPID\"; read -r go; echo x >\"$DONE\"");
    let mut waiter = lock.run(&sides[1], MOST, "[ -e \"$DONE\" ] && echo after || echo while-it-goes-on");
    says_that_it_waits(&mut waiter).unwrap();
    let mut told = holder.stdin.take().unwrap();
    told.write_all(b"go\n").unwrap();
    let (code, out, err) = end(waiter);
    assert_eq!((code, out.as_str()), (Some(0), "while-it-goes-on"), "{err}");
    drop(told);
    assert_ne!(end(holder).0, Some(0), "its perl was killed");
}

#[test]
fn a_wait_has_an_end_and_says_so() {
    let sides = sides!();
    let lock = Lock::new();
    let holder = lock.holder(&sides[0], "true");
    let (code, out, err) = end(lock.run(&sides[1], "0", "echo in"));
    assert_eq!((code, out.as_str()), (Some(75), ""), "{err}");
    assert!(err.contains("::error::./dev waited 0 s for the lock"), "{err}");
    assert_eq!(end(holder).0, Some(0));
}

/// Without a number the wait goes on until the holder is done, and says each minute who that is (here with each look).
#[test]
fn a_wait_without_a_number_says_who_it_waits_for_until_the_holder_is_done() {
    let sides = sides!();
    let minute = ">= 60) {";
    assert_eq!(lock_text().matches(minute).count(), 1);
    let lock = Lock::of(&lock_text().replace(minute, ">= 0) {"));
    let mut holder = lock.holder(&sides[0], "echo x >\"$DONE\"");
    let mut waiter = lock.run(&sides[1], "", "[ -e \"$DONE\" ] && echo after || echo beside");
    let still = "dev: still waiting for the run that is building it, 0 min so far. Process ";
    assert_eq!(says_one_of(&mut waiter, &[still, "::error::"]), Ok(still));
    holder.stdin.take().unwrap().write_all(b"go\n").unwrap();
    assert_eq!(end(holder).0, Some(0));
    let (code, out, err) = end(waiter);
    assert_eq!((code, out.as_str()), (Some(0), "after"), "{err}");
}

/// The message after a wait that was too long names the process that holds the lock now, with the number that the system's own tools know (Windows: not the one inside
/// Git's Unix layer). A record of an earlier run is never read as this one's: a missing one, and one that cannot be written, is "not known".
#[test]
fn the_message_after_the_wait_names_the_holder() {
    let sides = sides!();
    let lock = Lock::new();
    let after = |lock: &Lock| end(lock.run(&sides[1], "0", "echo in")).2;
    let record = lock.dir.path().join("the.lock.holder");
    std::fs::write(&record, "1\n").unwrap();
    assert_eq!(end(lock.run(&sides[0], MOST, "true")).0, Some(0));
    assert!(
        !record.try_exists().unwrap(),
        "a run takes its record away, and one that a killed run left"
    );
    // An old record that cannot be written over is no answer either: it goes first.
    std::fs::write(&record, "1\n").unwrap();
    let mut old = std::fs::metadata(&record).unwrap().permissions();
    old.set_readonly(true);
    std::fs::set_permissions(&record, old).unwrap();
    let mut holder = lock.run(
        &sides[0],
        MOST,
        "cat /proc/$PPID/winpid 2>/dev/null || echo $PPID; read -r go; true",
    );
    let mut id = String::new();
    BufReader::new(holder.stdout.as_mut().unwrap()).read_line(&mut id).unwrap();
    let err = after(&lock);
    assert!(err.contains(&format!(". Process {} holds it. Next step:", id.trim())), "{err}");
    std::fs::remove_file(&record).unwrap();
    let err = after(&lock);
    assert!(
        err.contains("Which process holds it is not known") && err.contains("Next step:"),
        "{err}"
    );
    assert_eq!(end(holder).0, Some(0));
    std::fs::create_dir(&record).unwrap();
    let holder = lock.holder(&sides[0], "true");
    let err = after(&lock);
    assert!(err.contains("Which process holds it is not known"), "{err}");
    let (code, _, err) = end(holder);
    assert_eq!(code, Some(0), "it had the lock all the same");
    assert!(err.contains("cannot say who holds the lock"), "{err}");
}

/// "Another run holds it" is the only answer that is waited out. A lock that cannot be asked for is not a free one.
#[test]
fn a_lock_that_cannot_be_asked_for_ends_the_run_and_the_command_does_not_run() {
    let sides = sides!();
    let lock = Lock::new();
    std::fs::create_dir(lock.file()).unwrap();
    let (code, out, err) = end(lock.run(&sides[0], MOST, "echo in"));
    assert_eq!(out, "", "{err}");
    assert_ne!(code, Some(0));
    assert!(
        err.contains("::error::./dev cannot open the lock") && err.contains("Next step:"),
        "{err}"
    );
}

/// An answer that is neither "yes" nor "another run holds it": here to a question that the system doesn't know. It is not waited out.
#[test]
fn another_error_than_held_ends_the_run_at_once() {
    let sides = sides!();
    let text = lock_text();
    assert_eq!(text.matches("LOCK_EX | LOCK_NB").count(), 1);
    let (code, out, err) = end(Lock::of(&text.replace("LOCK_EX | LOCK_NB", "LOCK_NB")).run(&sides[0], "0", "echo in"));
    assert_eq!(out, "", "{err}");
    assert!(![Some(0), Some(75)].contains(&code), "{code:?} {err}");
    assert!(err.contains("::error::./dev cannot take the lock"), "{err}");
}

/// The same when Git's Unix layer refuses to make it a lock of the whole machine: a call that it does not know, in place of the real one.
#[cfg(windows)]
#[test]
fn a_lock_that_cannot_be_the_machines_ends_the_run() {
    let sides = sides!();
    let text = lock_text();
    assert_eq!(text.matches("0x99").count(), 1);
    let (code, out, err) = end(Lock::of(&text.replace("0x99", "0x7777")).run(&sides[0], MOST, "echo in"));
    assert_eq!(out, "", "{err}");
    assert_ne!(code, Some(0));
    assert!(err.contains("a lock for the whole machine"), "{err}");
}
