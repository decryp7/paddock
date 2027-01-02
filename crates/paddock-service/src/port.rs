//! The ports: everything that touches the OS goes through one of these, so tests never touch the real launchd, Login
//! Items, systemd, registry or services (rule 7). The real adapters are [`crate::system::RealSystem`] and the native
//! glue in `native.rs`; tests use [`crate::testing`], which records every command and file write.

use paddock_proc::RunState;
use std::path::Path;
use std::time::Duration;

/// What a helper program printed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Output {
    /// The exit code (`None` when it was ended by a signal).
    pub code: Option<i32>,
    /// Standard output (lossy UTF-8, bounded).
    pub stdout: String,
    /// Standard error (lossy UTF-8, bounded).
    pub stderr: String,
}

impl Output {
    /// Exit code 0.
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    /// An output with only an exit code (tests).
    pub fn code(code: i32) -> Output {
        Output {
            code: Some(code),
            ..Output::default()
        }
    }

    /// Exit code 0 with `stdout` (tests).
    pub fn ok(stdout: &str) -> Output {
        Output {
            code: Some(0),
            stdout: stdout.to_string(),
            stderr: String::new(),
        }
    }

    /// Standard error or, when it is empty, standard output: the tool's own words, first line.
    pub fn reason(&self) -> String {
        let text = if self.stderr.trim().is_empty() {
            &self.stdout
        } else {
            &self.stderr
        };
        let line = text.lines().map(str::trim).find(|l| !l.is_empty());
        match (line, self.code) {
            (Some(l), _) => l.to_string(),
            (None, Some(c)) => format!("it exited with code {c}"),
            (None, None) => "it was stopped".to_string(),
        }
    }
}

/// Why a helper program gave no output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// It could not be started (missing, not executable).
    NotStarted(String),
    /// It did not finish in time and its tree was ended.
    TimedOut(String),
    /// It ran and has no answer to give: a signal ended it, or it lost the service manager while that worked, or only a part of its text
    /// could be read. What it was asked to do may be
    /// done.
    NoReply(String),
}

impl RunError {
    /// Whether the program ran, so that its work may be done although it gave no answer.
    pub fn was_started(&self) -> bool {
        match self {
            RunError::NotStarted(_) => false,
            RunError::TimedOut(_) | RunError::NoReply(_) => true,
        }
    }
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::NotStarted(why) => write!(f, "could not be started: {why}"),
            RunError::TimedOut(what) => write!(f, "{what} did not finish in time and was stopped"),
            RunError::NoReply(why) => write!(f, "gave no answer: {why}"),
        }
    }
}

impl std::error::Error for RunError {}

/// What a program said when it ended, or that it said nothing about its work. Every [`System`] hands its outputs through here, the fake of
/// the tests too, so no caller can take a killed program for one that refused.
///
/// # Errors
/// [`RunError::NoReply`]: a signal ended it (no exit code), or its connection to the service manager ended before the reply: `sc` exits 1726
/// (`RPC_S_CALL_FAILED`), and `systemctl` exits 1 with these words, for which it has no number.
pub fn heard(program: &str, out: Output) -> Result<Output, RunError> {
    const LOST: [&str; 5] = [
        "Connection timed out",
        "Method call timed out",
        "Connection reset by peer",
        "Remote peer disconnected",
        "disconnected from message bus without replying",
    ];
    let lost = match out.code {
        None => return Err(RunError::NoReply(format!("a signal ended {program}"))),
        Some(0) => false,
        Some(code) if program == crate::paths::SC => code == crate::parse::sc_exit::CALL_FAILED,
        Some(_) if program == crate::paths::SYSTEMCTL => {
            LOST.iter().any(|words| out.stderr.contains(words))
        }
        Some(_) => false,
    };
    if lost {
        return Err(RunError::NoReply(format!("{program}: {}", out.reason())));
    }
    Ok(out)
}

/// Helper programs, files of the OS's registrations and waiting.
pub trait System: Send {
    /// Runs `program args…` to completion with a timeout and bounded output.
    fn run(&mut self, program: &str, args: &[&str]) -> Result<Output, RunError>;
    /// Starts `program args…` detached (no console window), without waiting (a `Run` entry's agent after registering).
    fn spawn(&mut self, program: &Path, args: &[String]) -> Result<(), String>;
    /// The process that holds `pid` now, by identity (pid and start time, rule 53); `None` when there is none. This and
    /// [`presence`](Self::presence) have no default: a stand-in answers for its own processes, never for those of the machine that runs
    /// the test (ER-14).
    fn process(&mut self, pid: u32) -> Option<paddock_proc::ProcessId>;
    /// Whether `process` still runs, by identity. `Unknown` when the process table or the holder's start time cannot be read.
    fn presence(&mut self, process: paddock_proc::ProcessId) -> paddock_proc::Presence;
    /// Reads a small text file (a plist, a unit).
    fn read(&mut self, path: &Path) -> std::io::Result<String>;
    /// Writes a file atomically, creating its folder.
    fn write(&mut self, path: &Path, text: &str) -> std::io::Result<()>;
    /// [`write`](Self::write) for a file only its owner may read or change (0600 on Unix): a job definition launchd loads.
    /// The default writes like `write` (a fake keeps its files in memory).
    fn write_private(&mut self, path: &Path, text: &str) -> std::io::Result<()> {
        self.write(path, text)
    }
    /// Removes a file; a missing file is `NotFound`.
    fn remove(&mut self, path: &Path) -> std::io::Result<()>;
    /// Whether `path` is a non-empty file (a build placeholder is empty). `None`: that is not known, and the log says why.
    fn is_program(&mut self, path: &Path) -> Option<bool>;
    /// Waits (the fake only advances its clock).
    fn pause(&mut self, how_long: Duration);
    /// The CPU time the process `pid` (and its children) used so far, `None` when the OS did not say or there is no such
    /// process. For judging a start that is taking long; `pid` was just read from the OS's own report. Not known by default.
    fn cpu_time(&mut self, _pid: u32) -> Option<Duration> {
        None
    }
    /// Whether the process `pid` is stopped by the OS or another app ([`RunState::Stopped`]), read by process identity.
    /// [`RunState::Unknown`] when the OS does not say (the default).
    fn run_state(&mut self, _pid: u32) -> RunState {
        RunState::Unknown
    }
}

/// `SMAppService.status`, without the Objective-C type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppServiceStatus {
    /// Registered and allowed.
    Enabled,
    /// Not registered (never installed, removed, or switched off).
    NotRegistered,
    /// Registered, but the user has to allow it in Login Items (or switched it off there).
    RequiresApproval,
    /// Background Task Management has no record of the agent: the app never registered it (the normal state of a fresh
    /// install on macOS 13 to 26), or it is not where it can be registered from. Only `register` tells the two apart.
    NotFound,
}

/// Why registering failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegisterError {
    /// macOS needs the user's approval in Login Items. Retrying cannot help.
    NeedsApproval,
    /// Administrator rights are needed. Retrying cannot help.
    NeedsElevation,
    /// The user declined the OS's prompt. Retrying cannot help.
    Declined,
    /// It cannot be registered from here (the app outside /Applications, no systemd user manager). Retrying cannot help.
    Unavailable(String),
    /// The tool or the OS ANSWERED that it did not do it; the text is its words. Worth another try. A command that gave no answer is
    /// [`RegisterError::NoAnswer`], never this: an installer takes back a new service that was refused.
    Refused(String),
    /// The first step did not go through, so this registration wrote and made nothing: what is there, if anything, is as it was before or
    /// somebody else's. It carries why.
    NothingWritten(Box<RegisterError>),
    /// A command gave no answer (it did not finish in time or could not be started), so what the OS holds now is not known. Worth another try;
    /// nothing is removed because of it.
    NoAnswer(String),
    /// A new service was not what was written, or nobody could check it, so it was deleted before its first start. Worth another try.
    TakenBack {
        /// What was wrong with it.
        why: String,
        /// Why it could not be deleted; `None`: nothing of it is left.
        left: Option<String>,
    },
    /// Somebody else registered it between our look and our step, so it isn't ours: nothing of it was changed, and nobody takes it back. The
    /// text says what was found.
    MadeByAnother(String),
    /// The elevated step did not end: it still ran at the backstop ceiling, or the wait on it broke. It was not stopped and
    /// may still finish, so it is neither a failure nor worth another try now (another try would ask the user again).
    StillRunning(String),
    /// The write reported success, but reading the registration back shows something else (ADR 0054 section 1.1). It
    /// carries what the OS holds; it is never `Ok`.
    NotAsWritten(crate::backend::Inspection),
}

impl RegisterError {
    /// Whether another attempt can help.
    pub fn retryable(&self) -> bool {
        match self {
            RegisterError::NothingWritten(why) => why.retryable(),
            RegisterError::Refused(_)
            | RegisterError::NoAnswer(_)
            | RegisterError::TakenBack { .. }
            | RegisterError::MadeByAnother(_)
            | RegisterError::NotAsWritten(_) => true,
            RegisterError::NeedsApproval
            | RegisterError::NeedsElevation
            | RegisterError::Declined
            | RegisterError::Unavailable(_)
            | RegisterError::StillRunning(_) => false,
        }
    }
}

impl std::fmt::Display for RegisterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RegisterError::NeedsApproval => f.write_str("macOS needs approval in Login Items"),
            RegisterError::NeedsElevation => f.write_str("administrator rights are needed"),
            RegisterError::Declined => f.write_str("the permission prompt was declined"),
            RegisterError::NothingWritten(why) => why.fmt(f),
            RegisterError::Unavailable(why)
            | RegisterError::Refused(why)
            | RegisterError::NoAnswer(why)
            | RegisterError::StillRunning(why) => f.write_str(why),
            RegisterError::TakenBack { why, left: None } => write!(
                f,
                "{why}; it was deleted, and it was not started. Install it again"
            ),
            RegisterError::TakenBack {
                why,
                left: Some(left),
            } => write!(
                f,
                "{why}; it could not be deleted ({left}), and it was not started. Install it again"
            ),
            RegisterError::MadeByAnother(what) => write!(
                f,
                "Another install was faster: {what}. It stays as it is. Look whether it runs before you try again"
            ),
            RegisterError::NotAsWritten(look) => write!(
                f,
                "the registration was written, but reading it back shows registration {:?}, job {:?}{}",
                look.registration,
                look.job,
                if look.definition_current == Some(false) {
                    ", and another definition is in force"
                } else {
                    ""
                }
            ),
        }
    }
}

/// `SMAppService` for one bundled plist (macOS 13+).
pub trait AppService: Send {
    /// The registration's status.
    fn status(&mut self) -> AppServiceStatus;
    /// Registers the launch agent from the bundle.
    fn register(&mut self) -> Result<(), RegisterError>;
    /// Unregisters it.
    fn unregister(&mut self) -> Result<(), String>;
    /// Opens System Settings > General > Login Items (the user switches the item; the app never does).
    fn open_login_items(&mut self);
}

/// How the wait for an elevated program ended, as the adapter observed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElevatedEnd {
    /// The program exited with this code.
    Exited(u32),
    /// It still ran when the backstop ceiling came; it was not stopped.
    StillRunning(Duration),
    /// The wait itself failed (Windows error code): nothing is known about the program.
    WaitFailed(u32),
}

/// What one slice of waiting for an elevated program saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slice {
    /// The program exited with this code.
    Exited(u32),
    /// It still runs.
    Running,
    /// The wait itself failed (Windows error code).
    Failed(u32),
}

/// Waits for an elevated program in slices of `slice`, up to `ceiling`: `wait(slice)` waits one slice and says what it saw,
/// `working(waited)` is called after each slice in which the program still ran (the log's "still working"). A failed wait
/// ends at once with its error, never spun on. The adapter supplies the OS calls; this is the logic.
pub fn wait_in_slices(
    ceiling: Duration,
    slice: Duration,
    wait: &mut dyn FnMut(Duration) -> Slice,
    working: &mut dyn FnMut(Duration),
) -> ElevatedEnd {
    let slice = slice.min(ceiling).max(Duration::from_millis(1));
    let mut waited = Duration::ZERO;
    loop {
        let seen = wait(slice);
        waited += slice;
        match seen {
            Slice::Exited(code) => return ElevatedEnd::Exited(code),
            Slice::Failed(code) => return ElevatedEnd::WaitFailed(code),
            Slice::Running if waited >= ceiling => return ElevatedEnd::StillRunning(waited),
            Slice::Running => working(waited),
        }
    }
}

/// What an elevated run's end means for the caller: the exit code, or, for a program still running at the ceiling or a
/// wait that broke, an error that says so (ER-19: a run that has not ended is not a failed one, and its caller must not
/// report it failed). The words are the app's own neutral ones; each caller adds its own next step.
pub fn elevated_result(program: &Path, end: ElevatedEnd) -> Result<i32, RegisterError> {
    match end {
        ElevatedEnd::Exited(code) => Ok(i32::try_from(code).unwrap_or(1)),
        ElevatedEnd::WaitFailed(code) => Err(RegisterError::StillRunning(format!(
            "waiting for {} failed (Windows error {code})",
            program.display()
        ))),
        ElevatedEnd::StillRunning(waited) => Err(RegisterError::StillRunning(format!(
            "{} was still running after {} minutes",
            program.display(),
            waited.as_secs() / 60
        ))),
    }
}

/// Runs a program with the OS's own elevation prompt (Windows UAC) and waits for it.
pub trait Elevator: Send {
    /// Runs `program args…` elevated and waits for it to end, up to `ceiling` (a backstop, not a judge: a program that is
    /// still running then is reported as such by [`elevated_result`], never as failed; the adapter says it is still working
    /// in the log while it waits). `Ok(exit code)`, or [`RegisterError::Declined`] when the user said no.
    fn run_elevated(
        &mut self,
        program: &Path,
        args: &[&str],
        ceiling: Duration,
    ) -> Result<i32, RegisterError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_lost_its_work_out_of_sight_has_not_refused() {
        let said = |code, stderr: &str| Output {
            code,
            stdout: String::new(),
            stderr: stderr.into(),
        };
        for (program, code, stderr, heard_it) in [
            ("systemctl", Some(0), "Connection timed out", true),
            ("systemctl", Some(1), "Access denied", true),
            (
                "systemctl",
                Some(1),
                "Failed to enable unit: Connection timed out",
                false,
            ),
            (
                "systemctl",
                Some(1),
                "Failed to reload daemon: Message recipient disconnected from message bus without replying",
                false,
            ),
            ("sc", Some(1726), "", false),
            ("sc", Some(1727), "", true),
            ("sc", Some(1053), "", true),
            ("/bin/launchctl", Some(1726), "Connection timed out", true),
            ("systemctl", None, "", false),
            ("sc", None, "", false),
            ("/bin/launchctl", None, "", false),
        ] {
            let got = heard(program, said(code, stderr));
            assert_eq!(got.is_ok(), heard_it, "{program} {code:?} {stderr}");
            assert!(got.is_ok() || matches!(got, Err(RunError::NoReply(_))));
        }
        assert!(!RunError::NotStarted("x".into()).was_started());
    }

    #[test]
    fn an_elevated_program_still_running_is_not_reported_failed() {
        let p = Path::new("C:\\app\\server.exe");
        assert_eq!(elevated_result(p, ElevatedEnd::Exited(0)), Ok(0));
        assert_eq!(elevated_result(p, ElevatedEnd::Exited(5)), Ok(5));
        assert_eq!(elevated_result(p, ElevatedEnd::Exited(u32::MAX)), Ok(1));
        let why = elevated_result(p, ElevatedEnd::StillRunning(Duration::from_secs(900)))
            .unwrap_err()
            .to_string();
        assert!(
            // What was seen only: the caller's words say it was not stopped and may still finish, once.
            why.contains("still running after 15 minutes")
                && !why.contains("may still finish")
                && !why.contains("failed"),
            "{why}"
        );
    }

    #[test]
    fn the_wait_in_slices_ends_on_exit_failure_or_the_ceiling_and_never_spins_on_a_failure() {
        let run = |seen: Vec<Slice>| {
            let mut seen = seen.into_iter();
            let mut waits = 0u32;
            let mut notes = Vec::new();
            let end = wait_in_slices(
                Duration::from_secs(90),
                Duration::from_secs(30),
                &mut |s| {
                    waits += 1;
                    assert_eq!(s, Duration::from_secs(30));
                    seen.next().unwrap_or(Slice::Running)
                },
                &mut |w| notes.push(w.as_secs()),
            );
            (end, waits, notes)
        };
        assert_eq!(
            run(vec![Slice::Exited(0)]),
            (ElevatedEnd::Exited(0), 1, vec![])
        );
        assert_eq!(
            run(vec![Slice::Running, Slice::Exited(3)]),
            (ElevatedEnd::Exited(3), 2, vec![30])
        );
        // A failed wait (WAIT_FAILED) ends the loop at once with its error code.
        assert_eq!(
            run(vec![Slice::Running, Slice::Failed(6)]),
            (ElevatedEnd::WaitFailed(6), 2, vec![30])
        );
        // Running to the ceiling: three slices, still working said after the first two.
        assert_eq!(
            run(vec![]),
            (
                ElevatedEnd::StillRunning(Duration::from_secs(90)),
                3,
                vec![30, 60]
            )
        );
        // A ceiling shorter than a slice is one short slice.
        let mut waited = Vec::new();
        let mut notes = Vec::new();
        let end = wait_in_slices(
            Duration::from_secs(5),
            Duration::from_secs(30),
            &mut |s| {
                waited.push(s);
                Slice::Running
            },
            &mut |w| notes.push(w),
        );
        assert_eq!(
            (end, waited),
            (
                ElevatedEnd::StillRunning(Duration::from_secs(5)),
                vec![Duration::from_secs(5)]
            )
        );
        assert!(notes.is_empty());
        let why = elevated_result(Path::new("C:\\s.exe"), ElevatedEnd::WaitFailed(6))
            .unwrap_err()
            .to_string();
        assert!(
            why.contains("Windows error 6")
                && !why.contains("Repair")
                && !why.contains("Services window"),
            "{why}"
        );
    }

    #[test]
    fn outputs_give_the_tools_own_words() {
        let mut o = Output::code(3);
        assert!(!o.success());
        assert_eq!(o.reason(), "it exited with code 3");
        o.stdout = "\n out line \n".into();
        assert_eq!(o.reason(), "out line");
        o.stderr = "err line\nmore".into();
        assert_eq!(o.reason(), "err line");
        assert_eq!(Output::default().reason(), "it was stopped");
        assert!(Output::ok("x").success());
        assert!(
            RunError::NotStarted("gone".into())
                .to_string()
                .contains("gone")
        );
        assert!(
            RunError::TimedOut("launchctl".into())
                .to_string()
                .contains("in time")
        );
    }

    #[test]
    fn a_system_that_cannot_read_cpu_times_or_run_states_does_not_know_them() {
        struct Bare;
        impl System for Bare {
            fn run(&mut self, _: &str, _: &[&str]) -> Result<Output, RunError> {
                Ok(Output::default())
            }
            fn spawn(&mut self, _: &Path, _: &[String]) -> Result<(), String> {
                Ok(())
            }
            fn process(&mut self, _: u32) -> Option<paddock_proc::ProcessId> {
                None
            }
            fn presence(&mut self, _: paddock_proc::ProcessId) -> paddock_proc::Presence {
                paddock_proc::Presence::Gone
            }
            fn read(&mut self, _: &Path) -> std::io::Result<String> {
                Ok(String::new())
            }
            fn write(&mut self, _: &Path, _: &str) -> std::io::Result<()> {
                Ok(())
            }
            fn remove(&mut self, _: &Path) -> std::io::Result<()> {
                Ok(())
            }
            fn is_program(&mut self, _: &Path) -> Option<bool> {
                Some(false)
            }
            fn pause(&mut self, _: Duration) {}
        }
        assert_eq!(Bare.cpu_time(std::process::id()), None);
        assert_eq!(Bare.run_state(std::process::id()), RunState::Unknown);
    }

    #[test]
    fn only_other_register_errors_are_retried() {
        let nothing_written = |why| RegisterError::NothingWritten(Box::new(why));
        let busy = nothing_written(RegisterError::Refused("busy".into()));
        assert!(RegisterError::Refused("busy".into()).retryable() && busy.retryable());
        assert_eq!(busy.to_string(), "busy");
        for e in [
            RegisterError::NeedsApproval,
            RegisterError::NeedsElevation,
            nothing_written(RegisterError::NeedsElevation),
            RegisterError::Declined,
            RegisterError::Unavailable("x".into()),
            // A run that has not ended is not tried again: that would ask the user a second time.
            RegisterError::StillRunning("x".into()),
        ] {
            assert!(!e.retryable());
            assert!(!e.to_string().is_empty());
        }
        assert_eq!(RegisterError::Refused("busy".into()).to_string(), "busy");
    }
}
