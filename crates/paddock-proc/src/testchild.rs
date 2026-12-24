//! Tiny child processes for the tests: the test binary itself, re-executed with a mode in the environment, so the
//! same helpers work on every OS and nothing outside the test run is started. Every mode ends by itself after
//! [`LIFETIME`] if a failing test never reaps it, so a broken run cannot leave processes behind.

use std::io::Write;
use std::process::Command;
use std::time::Duration;

const MODE: &str = "PADDOCK_PROC_MODE";
/// A file a child creates when it has done its first work, the test's signal that it runs: [`Mode::Endless`] after its first block is in
/// the pipe, [`Mode::Tree`] and [`Mode::Leave`] after the line that names the grandchild's pid is. A [`Mode::Sleep`] child (the
/// grandchild too, it inherits the variable) writes `<file>.lived` when [`LIFETIME`] runs out: a test sees that nothing ended it.
const READY_FILE: &str = "PADDOCK_PROC_READY_FILE";
/// How many links a [`Mode::Chain`] still starts.
pub const LEFT: &str = "PADDOCK_PROC_LEFT";
/// A child never outlives this, whatever the test did.
const LIFETIME: Duration = Duration::from_secs(120);
/// Prefix of the lines a child prints (libtest prints its own banner on the same stream).
const PREFIX: &str = "CHILD:";

/// A shell that pauses itself and ends with 3 once it goes on: when the file `$GO` is there, or after 40 s.
#[cfg(unix)]
pub const PAUSES: &str = r#"(i=0; while [ ! -e "$GO" ] && [ $i -lt 400 ]; do sleep 0.1; i=$((i+1)); done; kill -CONT $$) &
kill -STOP $$
exit 3"#;

/// What the re-executed binary does.
#[derive(Clone, Copy)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // some modes are driven by Unix- or macOS-only tests
pub enum Mode {
    /// Wait for [`LIFETIME`].
    Sleep,
    /// Start a sleeping grandchild that shares the stdout pipe, print its pid, sleep. With the ready file set ([`with_ready_file`]) it
    /// creates it after printing the pid.
    Tree,
    /// Start a sleeping grandchild that shares the pipes, print its pid and exit at once. With the ready file set ([`with_ready_file`])
    /// it creates it after printing the pid, just before it exits.
    Leave,
    /// Write to stdout forever. With `PADDOCK_PROC_READY_FILE` set ([`endless_with_ready_file`]) it first writes one block, then creates
    /// that file.
    Endless,
    /// Add one byte to the ready file, start the next link with one less left (`PADDOCK_PROC_LEFT`), and end.
    Chain,
    /// Print the environment.
    PrintEnv,
    /// Print a line, then exit with code 3.
    Exit3,
    /// Write `CHILD:complaint` to stderr and exit with code 1 at once, reading nothing (a `git cat-file` outside a repository).
    Complain,
    /// Ignore SIGTERM, print `ready`, sleep (Unix).
    IgnoreTerm,
    /// Print `ready`, sleep; exits cleanly on SIGTERM (the default action).
    Polite,
    /// A request-and-answer server: for each line read on stdin print `CHILD:len <n>`, then the line's `n` bytes and a newline;
    /// the line `quiet` gets no answer, `exit` ends it, and the end of stdin ends it.
    Answer,
    /// Stop the programs named in `PADDOCK_STOP_IMAGES` in the folder `PADDOCK_STOP_DIR` with `installed::stop_all_here`,
    /// print the exit code, then `alive` and sleep (Windows): the stopper must survive its own folder being cleared.
    #[cfg(windows)]
    StopSelf,
    /// Touch [`FREED_BYTES`] of fresh pages, give them back the way mimalloc does (`MADV_FREE_REUSABLE`, they stay
    /// resident until the kernel needs them), print `ready`, sleep (macOS).
    Freed,
}

/// How much the [`Mode::Freed`] child touches and frees.
#[cfg(target_os = "macos")]
pub const FREED_BYTES: usize = 512 << 20;

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Sleep => "sleep",
            Mode::Tree => "tree",
            Mode::Leave => "leave",
            Mode::Endless => "endless",
            Mode::Chain => "chain",
            Mode::PrintEnv => "print_env",
            Mode::Exit3 => "exit3",
            Mode::Complain => "complain",
            Mode::IgnoreTerm => "ignore_term",
            Mode::Polite => "polite",
            Mode::Answer => "answer",
            #[cfg(windows)]
            Mode::StopSelf => "stop_self",
            Mode::Freed => "freed",
        }
    }
}

/// A command that re-executes this test binary in `mode`.
pub fn child(mode: Mode) -> Command {
    child_of(
        &std::env::current_exe().expect("the test binary has a path"),
        mode,
    )
}

/// A command that runs `exe` (a copy of this test binary, for tests that need a program in a folder of their own) in `mode`.
pub fn child_of(exe: &std::path::Path, mode: Mode) -> Command {
    let mut c = crate::command(exe);
    c.args([
        "--exact",
        "testchild::helper_main",
        "--nocapture",
        "--test-threads=1",
    ]);
    c.env(MODE, mode.name());
    c
}

/// An [`Mode::Endless`] child that creates `ready` once its first block (smaller than any pipe buffer, so it needs no reader) is in the
/// pipe. A test gates the run's start on that file (`run_bounded_noting`'s callback returns before the run's timer starts), so a
/// timeout cannot pass while a slow start (Windows loads this whole test binary, antivirus scans it) still keeps the child from
/// writing: the timeout then ends a child that has written, whatever the load.
pub fn endless_with_ready_file(ready: &std::path::Path) -> Command {
    with_ready_file(Mode::Endless, ready)
}

/// A child of `mode` that creates `ready` once it has done its first work: [`Mode::Endless`] its first block, [`Mode::Tree`] and
/// [`Mode::Leave`] the line that names the grandchild's pid (already in the pipe, which needs no reader). A sleeper that lives out its
/// [`LIFETIME`] (nothing ended it) writes `<ready>.lived`: see [`lived_marker`].
pub fn with_ready_file(mode: Mode, ready: &std::path::Path) -> Command {
    let mut c = child(mode);
    c.env(READY_FILE, ready);
    c
}

/// Ends steps whose programs each start the next one and end, `rounds` times, and sees that nobody goes on once that is done. `chain`
/// starts one: a step of so many links that each add one byte to the file and hold its piped output, which closes when nobody is left.
/// Gives how many chains were ended on their way: one that got to its own end before its step was ended shows nothing.
pub fn chains_end_whole(
    rounds: usize,
    mut chain: impl FnMut(u32, &std::path::Path) -> crate::Supervised,
) -> usize {
    const LINKS: u32 = 900;
    // In a container nobody else may reap the links, and they fill the process table.
    crate::own::become_child_subreaper();
    let dir = tempfile::tempdir().unwrap();
    let mut start = |name: &str| {
        let file = dir.path().join(name);
        let mut step = chain(LINKS, &file);
        let mut output = step.take_stdout().unwrap();
        // Read all the time: a link of a full pipe would wait.
        let closed = std::thread::spawn(move || std::io::copy(&mut output, &mut std::io::sink()));
        let links = move || std::fs::metadata(&file).map_or(0, |m| m.len());
        (step, closed, links)
    };
    let mut cut = 0;
    for round in 0..rounds {
        let (mut step, closed, links) = start(&round.to_string());
        paddock_testkit::wait_for("the chain to run", || (links() > 1).then_some(()));
        let group = step.group_leader().unwrap().pid();
        step.kill();
        let then = links();
        closed.join().unwrap().unwrap();
        reap_group(group);
        let last = links();
        // One that wrote while it was ended.
        assert!(
            last <= then + 1,
            "round {round}: {} links after the step was ended",
            last - then
        );
        cut += usize::from(last < u64::from(LINKS));
    }
    // Positive control: a chain that nobody ends gets to its last link.
    let (mut step, closed, links) = start("control");
    paddock_testkit::wait_for("the last link", || {
        (links() == u64::from(LINKS)).then_some(())
    });
    let group = step.group_leader().unwrap().pid();
    step.kill();
    closed.join().unwrap().unwrap();
    reap_group(group);
    cut
}

/// Linux: collects the ended orphans of the group `group`, which are this process's since it became their reaper.
fn reap_group(group: u32) {
    #[cfg(target_os = "linux")]
    for id in crate::sys::group_pids(group).unwrap() {
        if let Some(id) = crate::ProcessId::of(id) {
            crate::own::reap_zombie(id);
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _: u32 = group;
}

/// The payload of the lines a child printed.
pub fn lines(text: &str) -> Vec<&str> {
    // libtest starts the first line with "test name ... ", so the prefix is searched for, not required at the start.
    text.lines()
        .filter_map(|l| l.find(PREFIX).map(|i| &l[i + PREFIX.len()..]))
        .collect()
}

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{PREFIX}{line}");
    let _ = out.flush();
}

fn sleep_out() {
    std::thread::sleep(LIFETIME);
    // Nothing ended it in time: say so, for a test that asserts its limit really ended the tree.
    if let Some(ready) = std::env::var_os(READY_FILE) {
        let _ = std::fs::write(lived_marker(std::path::Path::new(&ready)), b"lived");
    }
}

/// The file a sleeper writes when it outlived [`LIFETIME`], for the ready file `ready` of its test.
pub fn lived_marker(ready: &std::path::Path) -> std::path::PathBuf {
    let mut name = ready.as_os_str().to_owned();
    name.push(".lived");
    name.into()
}

#[test]
fn helper_main() {
    let Ok(mode) = std::env::var(MODE) else {
        return;
    };
    match mode.as_str() {
        "sleep" => sleep_out(),
        "tree" | "leave" => {
            let mut g = child(Mode::Sleep);
            let Ok(grandchild) = g.spawn() else { return };
            say(&format!("pid {}", grandchild.id()));
            // The test's signal that the pid line is in the pipe (a slow start, a loaded runner, comes before it, never after).
            if let Some(ready) = std::env::var_os(READY_FILE) {
                let _ = std::fs::write(ready, b"ready");
            }
            if mode == "tree" {
                sleep_out();
            }
        }
        "endless" => {
            let mut out = std::io::stdout().lock();
            let block = [b'x'; 4096];
            let first = std::env::var_os(READY_FILE).map(|ready| (ready, &block[..2048]));
            if let Some((ready, first)) = first {
                // silent: a reader that is gone ends the loop below; the test then reports a missing ready file
                let _ = out
                    .write_all(first)
                    .and_then(|()| out.flush())
                    .map(|()| std::fs::write(ready, b"ready"));
            }
            while out.write_all(&block).is_ok() {}
        }
        "chain" => {
            let left = std::env::var(LEFT)
                .ok()
                .and_then(|n| n.parse::<u32>().ok())
                .unwrap_or(0);
            if let Some(ready) = std::env::var_os(READY_FILE) {
                let mut file = std::fs::File::options();
                file.append(true).create(true);
                // silent: the test counts the links
                let _ = file.open(ready).and_then(|mut f| f.write_all(b"."));
            }
            if left > 0 {
                let _ = child(Mode::Chain).env(LEFT, (left - 1).to_string()).spawn();
            }
        }
        "print_env" => {
            for (k, v) in paddock_env::vars() {
                say(&format!("{k}={v}"));
            }
        }
        "exit3" => {
            say("bye");
            std::process::exit(3);
        }
        "complain" => {
            eprintln!("CHILD:complaint");
            std::process::exit(1);
        }
        "ignore_term" => {
            #[cfg(unix)]
            crate::sys::ignore_sigterm();
            say("ready");
            sleep_out();
        }
        #[cfg(target_os = "macos")]
        "freed" => {
            crate::sys::touch_and_free(FREED_BYTES);
            say("ready");
            sleep_out();
        }
        #[cfg(windows)]
        "stop_self" => {
            let dir = std::env::var("PADDOCK_STOP_DIR").unwrap_or_default();
            let images: Vec<String> = std::env::var("PADDOCK_STOP_IMAGES")
                .unwrap_or_default()
                .split(',')
                .map(str::to_owned)
                .collect();
            let report = crate::installed::stop_all_here(
                std::path::Path::new(&dir),
                &images,
                &crate::installed::Bounds::default(),
            );
            say(&format!(
                "exit {} actions {}",
                report.exit_code(),
                report.actions.len()
            ));
            say("alive");
            sleep_out();
        }
        "polite" => {
            say("ready");
            sleep_out();
        }
        "answer" => {
            use std::io::BufRead;
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                match line.as_str() {
                    "quiet" => continue,
                    "exit" => break,
                    _ => {}
                }
                let mut out = std::io::stdout().lock();
                let _ = write!(out, "{PREFIX}len {}\n{line}\n", line.len());
                let _ = out.flush();
            }
        }
        _ => {}
    }
}

/// Whether `pid` ends within a few seconds. A shared pipe reaches EOF when the last holder closes its files, which happens a
/// moment before the process shows as a zombie, so a check made right after EOF has to wait for that state (a deadline, not a sleep).
///
/// A bare pid on purpose (rule 53, C128's class, reviewed on fix/test-pid-reader): it only observes, never acts, and the callers
/// read the pid after the code under test ended the process, when no identity can be taken any more. A pid handed on within the
/// bound reads as "not gone", a false failure and never an action on another process; macOS and Linux hand out pids in sequence,
/// so that needs the whole pid space to wrap within the hang guard.
pub(crate) fn is_gone(pid: u32) -> bool {
    let end_at = std::time::Instant::now() + paddock_testkit::HANG_GUARD;
    // conformance: pid-liveness — a test of the raw-pid answer itself or of a child this test owns
    while crate::presence(pid) != crate::Presence::Gone {
        if std::time::Instant::now() >= end_at {
            return false;
        }
        std::thread::yield_now();
    }
    true
}
