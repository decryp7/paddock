//! Running a program to completion within its limits, its output going to a file or inherited (CI-in-Rust WP-1). Kept apart
//! from `run.rs` on purpose: this module creates files, and `run.rs` is code the elevated Pitwall service reaches, which must
//! hold no filesystem access (Pitwall's `the_elevated_registration_touches_no_folder_the_user_controls`).

use crate::identity::ProcessId;
use crate::run::{self, Limits, Outcome, PIPE_GRACE, RunError, SILENT, program_name};
use crate::run_watch::{RunClock, RunWatch, Why, real_time};
use crate::tree::kill_tree;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Where the output of a [`run_waited`] run goes: no pipe is read, so a program that leaves a daemon behind (which would hold
/// a pipe open for its whole life) or a long one whose output a person watches can still be bounded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sink {
    /// This process's own standard output and error (a CI step's log shows every line as it comes).
    Inherit,
    /// Both streams into this file, created or truncated (the caller reads it afterwards).
    File(std::path::PathBuf),
}

/// How a waited run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waited {
    /// How the program ended.
    pub outcome: Outcome,
    /// It was ended because the caller asked for that ([`Outcome::TimedOut`]).
    pub cancelled: bool,
    /// See [`crate::Output::not_known`].
    pub not_known: Option<String>,
}

/// Runs `cmd` to completion within `limits` (its time, hang and spin; there is no output to cap), its output going to `sink`, standard input
/// closed. The child leads its own process group (Unix); at a limit its whole tree is ended by identity (ADR 0033) and the outcome is
/// [`Outcome::TimedOut`]. A process the program leaves behind after it exited on its own (a server it started) is not touched. `Err` only
/// when it could not be started or waited for.
pub fn run_waited(cmd: Command, limits: Limits, sink: Sink) -> Result<Waited, RunError> {
    run_waited_noting(cmd, limits, sink, &AtomicBool::new(false), &|_| {})
}

/// [`run_waited`] that also ends the tree, by identity, when `cancel` is set (a person's Ctrl+C, a total time budget of the caller; the flag
/// is looked at every 100 ms), and that tells `note` who the program is as soon as it has started: its identity (pid and start time, `None`
/// when the start time could not be read), taken before the child can be reaped. A watcher of the run reads the tree's CPU time through it and
/// ends the tree through [`crate::kill_tree`], never by a bare pid (rule 53).
pub fn run_waited_noting(
    cmd: Command,
    limits: Limits,
    sink: Sink,
    cancel: &AtomicBool,
    note: &dyn Fn(Option<ProcessId>),
) -> Result<Waited, RunError> {
    run_waited_inner(cmd, limits, sink, cancel, note, &Seams::default())
}

/// What a test sets in place of the machine; the production values are the defaults.
struct Seams {
    time: RunClock,
    /// How the stall check looks at the tree.
    look: fn(ProcessId) -> Option<crate::Progress>,
}

impl Default for Seams {
    fn default() -> Self {
        Self {
            time: real_time,
            look: crate::tree_progress,
        }
    }
}

fn run_waited_inner(
    mut cmd: Command,
    limits: Limits,
    sink: Sink,
    cancel: &AtomicBool,
    note: &dyn Fn(Option<ProcessId>),
    seams: &Seams,
) -> Result<Waited, RunError> {
    let name = program_name(&cmd);
    cmd.stdin(Stdio::null());
    let mut written = None;
    if let Sink::File(path) = &sink {
        let spawn = |e| RunError::Spawn(name.clone(), e);
        let file = std::fs::File::create(path).map_err(spawn)?;
        let copy = file.try_clone().map_err(spawn)?;
        written = Some(file.try_clone().map_err(spawn)?);
        cmd.stdout(file).stderr(copy);
    }
    crate::sys::own_group(&mut cmd);
    let mut child = crate::command::spawn_retrying(&mut cmd).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => RunError::NotFound(name.clone()),
        std::io::ErrorKind::PermissionDenied => RunError::PermissionDenied(name.clone()),
        _ => RunError::Spawn(name.clone(), e),
    })?;
    // Taken before the waiter can reap the child, so a limit ends this tree and never a successor of its pid.
    let root = ProcessId::of(child.id());
    note(root);
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        paddock_env::nobody_waits(tx.send(child.wait()));
    });
    let started = Instant::now();
    let mut watch = limits
        .stall
        .map(|stall| RunWatch::new(stall, limits.spin, SILENT));
    let mut looked = Duration::ZERO;
    // What an inherited output gets can't be counted. The program needs processor time for it, and that is seen: it is
    // alive. But one that only prints there, and reads and writes no file, is silent for this look, and ends after 60 minutes.
    let bytes = || match written.as_ref().map(std::fs::File::metadata) {
        Some(Ok(file)) => file.len(),
        // The tree is looked at then, as for an inherited output
        Some(Err(_)) | None => 0,
    };
    let status = loop {
        let left = limits.timeout.saturating_sub((seams.time)(started, &bytes));
        let cancelled = cancel.load(Ordering::SeqCst);
        // clock: matter — a time that the caller gave (C201 asks it for the reason, where it reads the caller); or the next look, which ends nothing
        let lost = match rx.recv_timeout(left.min(Duration::from_millis(100))) {
            Ok(status) => break status,
            // The waiter sends its word before it ends, so this is never seen. Without it nobody would hear of the program's end.
            Err(RecvTimeoutError::Disconnected) => true,
            Err(RecvTimeoutError::Timeout) => false,
        };
        let now = (seams.time)(started, &bytes);
        let why = if cancelled || lost || left.is_zero() {
            Some(Why::Limit)
        } else {
            let watch = watch
                .as_mut()
                .filter(|w| now.saturating_sub(looked) >= w.sample_interval());
            watch.and_then(|watch| {
                looked = now;
                watch.look(now, false, bytes(), || root.and_then(seams.look))
            })
        };
        let Some(why) = why else { continue };
        let not_known = run::log_end(&name, why);
        if let Some(r) = root {
            kill_tree(r);
        }
        #[expect(
            clippy::let_underscore_must_use,
            clippy::let_underscore_untyped,
            reason = "the tree is ended and its exit comes at once; whatever this wait says, the answer is that the run timed out"
        )]
        // clock: matter — the tree is ended, and the answer no longer depends on it
        let _ = rx.recv_timeout(PIPE_GRACE);
        log::warn!(Tool = name.as_str(), Ms = u64::try_from(now.as_millis()).unwrap_or(u64::MAX); "tool.run timed out");
        return Ok(Waited {
            outcome: Outcome::TimedOut,
            cancelled,
            not_known: match root {
                Some(_) => not_known,
                None => Some(run::NOT_ENDED.to_string()),
            },
        });
    };
    let status = status.map_err(|e| RunError::Wait(name.clone(), e))?;
    log::debug!(Tool = name.as_str(), Ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX), Exit = status.code().unwrap_or(-1); "tool.run");
    Ok(Waited {
        outcome: Outcome::Exited(status),
        cancelled: false,
        not_known: None,
    })
}

#[cfg(all(test, unix))]
mod waited_tests {
    use super::*;
    use crate::command;
    use crate::testchild::{Mode, child};

    fn within(secs: u64) -> Limits {
        Limits::new(Duration::from_secs(secs))
    }

    /// Without a time limit: one that does nothing is ended.
    #[test]
    fn a_waited_run_without_a_time_limit_ends_when_nothing_moves() {
        let dir = tempfile::tempdir().unwrap();
        let file = || Sink::File(dir.path().join("out.txt"));
        let quiet = Limits::new(Duration::MAX).stall(Duration::from_secs(1));
        let mut sleeps = child(Mode::Sleep);
        sleeps.env(crate::testchild::LIVES, "50");
        let ran = run_waited(sleeps, quiet, file()).unwrap();
        assert_eq!((ran.outcome, ran.cancelled), (Outcome::TimedOut, false));
        assert_eq!(ran.not_known, None, "it was seen to do nothing");
    }

    /// One that writes goes on until its limit, however long the watch would let a silent one. What is in the file is the only sign of life, and
    /// the clock goes on only when more has come: on a slow machine the test takes longer and says the same (roadmap 1908).
    #[test]
    fn a_waited_run_goes_on_while_its_program_writes() {
        static CLOCK: crate::testclock::PrintClock = crate::testclock::PrintClock::new();
        let seams = Seams {
            time: |_, printed| CLOCK.now(printed()),
            look: |_| Some(crate::Progress::from(7)),
        };
        let dir = tempfile::tempdir().unwrap();
        let mut prints = child(Mode::Sleep);
        prints.env(crate::testchild::PRINTS, "1");
        let limit = Duration::from_secs(3);
        let ran = run_waited_inner(
            prints,
            Limits::new(limit).stall(Duration::from_secs(1)),
            Sink::File(dir.path().join("out.txt")),
            &AtomicBool::new(false),
            &|_| {},
            &seams,
        )
        .unwrap();
        assert_eq!(ran.outcome, Outcome::TimedOut);
        assert!(
            CLOCK.stands_at() >= limit,
            "it was ended although it wrote, at {:?}",
            CLOCK.stands_at()
        );
    }

    /// The identity of the process whose pid the script wrote to `pid_file`, read as soon as the file holds a complete line,
    /// or `None` when that process has ended (or its pid was handed on: a holder that started after the file was written).
    /// `None` is final, never "not yet": the wait is for the file only. (`paddock_testkit_start::recorded` does this for every
    /// other crate; this crate's tests cannot use it, it depends on this crate.)
    fn grandchild_of(pid_file: &std::path::Path) -> Option<ProcessId> {
        let pid = paddock_testkit::wait_for("the grandchild's pid file", || {
            std::fs::read_to_string(pid_file)
                .ok()
                .and_then(|t| t.strip_suffix('\n')?.trim().parse::<u32>().ok())
        });
        let written = std::fs::metadata(pid_file)
            .and_then(|m| m.modified())
            .expect("the pid file's modification time");
        let ms = written
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        ProcessId::of_recorded(pid, ms)
    }

    #[test]
    fn a_waited_run_reports_its_exit_and_writes_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("out.txt");
        let mut cmd = command("sh");
        cmd.args(["-c", "echo out; echo err >&2; exit 3"]);
        let outcome = run_waited(cmd, within(30), Sink::File(file.clone()))
            .unwrap()
            .outcome;
        assert!(matches!(outcome, Outcome::Exited(s) if s.code() == Some(3)));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "out\nerr\n");
        let mut ok = command("true");
        ok.arg("x");
        assert!(
            matches!(run_waited(ok, within(30), Sink::Inherit).unwrap().outcome, Outcome::Exited(s) if s.success())
        );
        let missing = run_waited(
            command("/nonexistent/dir/paddock-no-such-program"),
            within(1),
            Sink::Inherit,
        );
        assert!(matches!(missing, Err(RunError::NotFound(_))), "{missing:?}");
    }

    /// The run tells its watcher who the program is as soon as it starts: the identity a watcher reads CPU time from and ends the tree
    /// through (rule 53). A run that is not noted by anyone behaves as before.
    #[test]
    fn a_noting_run_tells_the_identity_of_its_program_while_it_runs() {
        let noted = std::sync::Mutex::new(None);
        let mut cmd = command("sh");
        cmd.args(["-c", "exit 0"]);
        let note = |id: Option<ProcessId>| *noted.lock().unwrap() = id;
        let ran = run_waited_noting(
            cmd,
            within(30),
            Sink::Inherit,
            &AtomicBool::new(false),
            &note,
        )
        .unwrap();
        assert!(matches!(ran.outcome, Outcome::Exited(s) if s.success()) && !ran.cancelled);
        assert!(
            noted.lock().unwrap().is_some(),
            "the identity was handed to the note"
        );
    }

    #[test]
    fn a_cancel_flag_ends_the_whole_tree_long_before_the_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("grandchild.pid");
        let mut cmd = command("sh");
        cmd.arg("-c").arg(format!(
            "sleep 60 & echo $! > '{}'; wait",
            pid_file.display()
        ));
        let cancel = AtomicBool::new(false);
        let (outcome, cancelled, grandchild) = std::thread::scope(|s| {
            let run = s.spawn(|| {
                run_waited_noting(cmd, within(600), Sink::Inherit, &cancel, &|_| {}).unwrap()
            });
            paddock_testkit::wait_until_within(
                "the grandchild's pid",
                paddock_testkit::HANG_GUARD,
                || {
                    std::fs::read_to_string(&pid_file)
                        .is_ok_and(|t| t.trim().parse::<u32>().is_ok())
                },
            );
            // Held while it lives: the identity (pid and start time), never the bare pid (rule 53).
            let grandchild =
                grandchild_of(&pid_file).expect("the grandchild runs until the cancel");
            cancel.store(true, Ordering::SeqCst);
            let ran = run.join().unwrap();
            (ran.outcome, ran.cancelled, grandchild)
        });
        // The 600 s timeout cannot have elapsed: only the flag ends this run.
        assert_eq!((outcome, cancelled), (Outcome::TimedOut, true));
        paddock_testkit::wait_until_within(
            "the grandchild to be gone",
            paddock_testkit::HANG_GUARD,
            || grandchild.has_ended(),
        );
    }

    #[test]
    fn a_timeout_ends_the_whole_tree_grandchildren_included() {
        timeout_ends_the_grandchild(false);
    }

    /// The same, with the test's look at the grandchild's pid file only after the run has returned: the grandchild is gone, and its complete
    /// pid file names it.
    #[test]
    fn a_grandchild_first_seen_after_the_timeout_counts_as_ended() {
        timeout_ends_the_grandchild(true);
    }

    fn timeout_ends_the_grandchild(look_late: bool) {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("grandchild.pid");
        let mut cmd = command("sh");
        cmd.arg("-c").arg(format!(
            "sleep 8; sleep 60 & echo $! > '{}'; wait",
            pid_file.display()
        ));
        // The time begins when the shell has said who its helper is, so a slow start can't use it up (roadmap 1908).
        let seen = std::sync::Mutex::new(None);
        let note = |_| {
            *seen.lock().unwrap() =
                Some(grandchild_of(&pid_file).expect("it runs until the timeout"));
        };
        let ran = run_waited_noting(
            cmd,
            // clock: expires — a shell and its helper that go on for a minute; the helper has been told of before the time begins
            Limits::new(Duration::from_millis(300)),
            Sink::Inherit,
            &AtomicBool::new(false),
            &note,
        )
        .unwrap();
        assert_eq!(ran.outcome, Outcome::TimedOut);
        let grandchild = if look_late {
            grandchild_of(&pid_file)
        } else {
            *seen.lock().unwrap()
        };
        // Ended processes are reaped by init: wait for that condition, bounded.
        paddock_testkit::wait_until_within(
            "the grandchild to be gone after the timeout",
            paddock_testkit::HANG_GUARD,
            || grandchild.is_none_or(ProcessId::has_ended),
        );
    }
}
