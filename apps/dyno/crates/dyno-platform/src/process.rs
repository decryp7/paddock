//! Child processes: every external program Dyno runs opens no console window and is bounded by a timeout. This is
//! the only module of this crate that creates [`Command`]s (through [`paddock_proc::command`]).
#![cfg_attr(
    not(test),
    deny(clippy::let_underscore_must_use, clippy::let_underscore_future, clippy::let_underscore_untyped)
)]

use crate::running_tools::{AtStop, TOOLS};
use dyno_core::issues::{NoControl, ReadControl};
use dyno_core::ports::PlatformError;
use std::ffi::OsStr;
use std::io::Read;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Most bytes kept from each of a tool's output streams.
pub const MAX_TOOL_OUTPUT: usize = 4 * 1024 * 1024;

/// Windows process creation flag: no console window.
pub use paddock_proc::CREATE_NO_WINDOW;

/// A command for `program` that opens no console window on Windows ([`paddock_proc::command`], the canonical constructor).
pub fn command(program: impl AsRef<OsStr>) -> Command {
    paddock_proc::command(program)
}

type Drain = Option<std::thread::JoinHandle<Vec<u8>>>;

fn drain(stream: Option<impl Read + Send + 'static>) -> Drain {
    stream.map(|out| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut limited = out.take(MAX_TOOL_OUTPUT as u64);
            paddock_proc::cleanup::logged("reading a tool's output", limited.read_to_end(&mut buf));
            // Keep reading (and dropping) so the child never blocks on a full pipe.
            let mut rest = limited.into_inner();
            paddock_proc::cleanup::logged("draining a tool's output", std::io::copy(&mut rest, &mut std::io::sink()));
            buf
        })
    })
}

/// The program's file name, for messages (never its arguments).
fn program_name(cmd: &Command) -> String {
    Path::new(cmd.get_program())
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// How a tool ended and what it printed. The status is known also when a part of the text is missing.
#[derive(Debug)]
pub struct Ran {
    /// How it ended.
    pub status: ExitStatus,
    printed: paddock_proc::Output,
}

impl Ran {
    /// All of its standard output; an error when a part is missing, for a part would be taken for the whole answer.
    pub fn stdout(&self) -> Result<String, PlatformError> {
        whole(self.printed.stdout())
    }

    /// All of its error output, for a tool that answers there.
    pub fn stderr(&self) -> Result<String, PlatformError> {
        whole(self.printed.stderr())
    }

    /// What there is of its error output, for a message.
    pub fn stderr_shown(&self) -> String {
        self.printed.stderr().shown()
    }
}

fn whole(printed: paddock_proc::Printed) -> Result<String, PlatformError> {
    printed.text().map_err(|cut| PlatformError::Failed(cut.to_string()))
}

/// Why a program of the system was ended, for a person; the window adds what to do. Its bare name reads like a mistake ("log did not finish within 120 s.").
fn too_slow(program: &str, limit: Duration) -> PlatformError {
    PlatformError::Timeout(format!(
        "The system's program “{program}” took longer than {} seconds, so Dyno stopped it.",
        limit.as_secs_f32().max(0.1)
    ))
}

/// Dyno reads what a tool says by its words, and on Linux the tools answer in the user's language. `C.UTF-8` rather than `C`, so that
/// names with other letters stay whole; where a system lacks it, the tool falls back to `C`. `LANGUAGE` would go before both.
fn in_english(cmd: &mut Command) {
    if cfg!(target_os = "linux") {
        cmd.env("LC_ALL", "C.UTF-8").env_remove("LANGUAGE");
    }
}

/// Runs `cmd` to completion with stdin closed and stdout/stderr captured (each at most [`MAX_TOOL_OUTPUT`] bytes),
/// ending its whole process tree after `timeout` (`paddock_proc::run_bounded`, the family's one implementation). A non-zero exit
/// is not an error: callers look at [`Ran::status`]. For a program that only reads: when Dyno's agent stops, it is ended.
pub fn run_with_timeout(cmd: Command, timeout: Duration) -> Result<Ran, PlatformError> {
    run_until(cmd, timeout, AtStop::Ended, &NoControl)
}

/// [`run_with_timeout`] for a program that changes something (it installs, opens a folder): when Dyno's agent stops, the
/// stop waits for it.
pub fn run_to_its_end(cmd: Command, timeout: Duration) -> Result<Ran, PlatformError> {
    run_until(cmd, timeout, AtStop::Finishes, &NoControl)
}

/// [`run_to_its_end`] for a program that opens a folder or a page for the user: it and what it starts keep the user's language.
pub fn run_for_the_user(cmd: Command, timeout: Duration) -> Result<Ran, PlatformError> {
    run_as_it_is(cmd, timeout, AtStop::Finishes, &NoControl)
}

/// See [`run_with_timeout`] and [`run_to_its_end`]. It also ends the tool's whole tree at once when `control` is cancelled.
///
/// # Errors
/// As [`run_with_timeout`], and [`PlatformError::Failed`] ("was stopped") after a cancel, whatever the tool had said until then.
pub(crate) fn run_until(mut cmd: Command, timeout: Duration, at_stop: AtStop, control: &dyn ReadControl) -> Result<Ran, PlatformError> {
    in_english(&mut cmd);
    run_as_it_is(cmd, timeout, at_stop, control)
}

fn run_as_it_is(cmd: Command, timeout: Duration, at_stop: AtStop, control: &dyn ReadControl) -> Result<Ran, PlatformError> {
    use paddock_proc::{Limits, Outcome, RunError};
    let program = program_name(&cmd);
    let stopped = || PlatformError::Failed(format!("{program} was stopped."));
    if control.cancelled() {
        return Err(stopped());
    }
    let runs = TOOLS.enter(&program, at_stop)?;
    // The tool is ended by its identity, so a cancel that comes when it is over finds nobody.
    let on_cancel = std::cell::RefCell::new(None);
    let started = |tool: Option<paddock_proc::ProcessId>| {
        runs.started(tool);
        let end = |tool| {
            control.on_cancel(Box::new(move || {
                paddock_proc::kill_tree(tool);
            }))
        };
        on_cancel.replace(tool.map(end));
    };
    let limits = Limits::new(timeout).max_output(MAX_TOOL_OUTPUT);
    let out = paddock_proc::run_bounded_noting(cmd, limits, &started);
    drop(on_cancel);
    if control.cancelled() {
        return Err(stopped());
    }
    let out = out.map_err(|e| match e {
        RunError::NotFound(_) => PlatformError::Unsupported(format!("{program} is not available on this computer.")),
        RunError::PermissionDenied(_) => PlatformError::AccessDenied(format!("Not allowed to run {program}.")),
        RunError::Spawn(_, e) => PlatformError::Failed(format!("Could not run {program}: {e}")),
        RunError::Wait(_, e) => PlatformError::Failed(format!("Waiting for {program} failed: {e}")),
    })?;
    runs.answered()?;
    match out.outcome {
        Outcome::Exited(status) => Ok(Ran { status, printed: out }),
        Outcome::TimedOut | Outcome::OutputCap => Err(too_slow(&program, timeout)),
    }
}

/// The pid of a running tool that Cancel and the timeout may signal, until the tool has been reaped. Both take the lock; so does
/// the reaping, which releases the pid under it: a signal either reaches the live tool or finds nothing.
struct TreeGuard {
    pid: std::sync::Mutex<Option<paddock_proc::ProcessId>>,
    end: fn(paddock_proc::ProcessId),
}

impl TreeGuard {
    fn new(pid: Option<paddock_proc::ProcessId>, end: fn(paddock_proc::ProcessId)) -> Result<TreeGuard, PlatformError> {
        match pid {
            Some(p) if p.pid() != 0 => Ok(TreeGuard {
                pid: std::sync::Mutex::new(Some(p)),
                end,
            }),
            _ => Err(PlatformError::Failed(
                "Dyno could not tell which process it started, so it did not run the tool.".into(),
            )),
        }
    }

    /// Ends the tool's tree if it has not been reaped.
    fn kill(&self) {
        if let Some(p) = *self.pid.lock().unwrap_or_else(std::sync::PoisonError::into_inner) {
            (self.end)(p);
        }
    }

    /// The tool has been reaped: no signal may reach the pid any more (tests; the runner releases it in `reap_when_ended`).
    #[cfg(test)]
    fn reaped(&self) {
        *self.pid.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    /// Reaps the tool if it has ended, under the lock, and releases the pid with it; false while it still runs.
    fn reap_when_ended(&self, tool: &mut paddock_proc::Supervised) -> bool {
        let mut pid = self.pid.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if tool.is_running() {
            return false;
        }
        *pid = None;
        true
    }
}

/// Runs `cmd` with stdout read line by line as it arrives: `on_line` sees every line (the caller counts what it parses, so
/// progress grows while the tool works). The child is killed after `timeout` and at once when `control` is cancelled; the call
/// then returns [`PlatformError::Failed`] ("stopped") and the caller, who knows it cancelled, drops the result. A non-zero exit
/// is an error carrying the start of the error output. Only [`MAX_TOOL_OUTPUT`] bytes of stdout are read.
pub fn run_streaming(cmd: Command, timeout: Duration, control: &dyn ReadControl, on_line: impl FnMut(&str)) -> Result<(), PlatformError> {
    stream(cmd, false, timeout, control, on_line)
}

/// [`run_streaming`] for a heavy read that must not slow the user's work: `cmd` was marked with
/// `paddock_proc::lower_priority` (Windows) and the started tool is lowered here (Unix), with no fork window.
pub fn run_streaming_lowered(
    cmd: Command,
    timeout: Duration,
    control: &dyn ReadControl,
    on_line: impl FnMut(&str),
) -> Result<(), PlatformError> {
    stream(cmd, true, timeout, control, on_line)
}

fn stream(
    mut cmd: Command,
    lowered: bool,
    timeout: Duration,
    control: &dyn ReadControl,
    mut on_line: impl FnMut(&str),
) -> Result<(), PlatformError> {
    use std::io::BufRead;
    let program = program_name(&cmd);
    in_english(&mut cmd);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // Supervised (ER-22): its process group ended as a whole (the orphan guard's group, led by its keeper, when the guard is on;
    // else its own; `kill_tree` of the tool ends either), a kill-on-close job object on Windows, so a tool's helpers end with it
    // and nothing outlives Dyno.
    let runs = TOOLS.enter(&program, AtStop::Ended)?;
    let mut tool = paddock_proc::Supervised::spawn(cmd).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => PlatformError::Unsupported(format!("{program} is not available on this computer.")),
        std::io::ErrorKind::PermissionDenied => PlatformError::AccessDenied(format!("Not allowed to run {program}.")),
        _ => PlatformError::Failed(format!("Could not run {program}: {e}")),
    })?;
    if lowered {
        tool.lower_priority();
    }
    // Never a guess: pid 0 would signal our own process group. A child with no id is ended and reported.
    let guard = match TreeGuard::new(tool.process(), |id| {
        paddock_proc::kill_tree(id);
    }) {
        Ok(g) => std::sync::Arc::new(g),
        Err(e) => {
            tool.kill().logged(&program);
            return Err(e);
        }
    };
    runs.started(tool.process());
    let stdout = tool.take_stdout();
    let err = drain(tool.take_stderr());
    let timed_out = std::sync::Arc::new(AtomicBool::new(false));
    // Cancel ends the tree at once: the read below sees the end of the stream and returns, it does not wait for a line.
    let g = guard.clone();
    let _on_cancel = control.on_cancel(Box::new(move || g.kill()));
    // The timeout is a watcher that ends when the read does.
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let watcher = {
        let (timed_out, guard) = (timed_out.clone(), guard.clone());
        std::thread::spawn(move || {
            if done_rx.recv_timeout(timeout) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                timed_out.store(true, Ordering::SeqCst);
                guard.kill();
            }
        })
    };
    // The lines are read on a thread of their own and handed over here, so Cancel and the timeout never wait for the next line
    // (a helper that keeps the pipe open after the tool was killed cannot hold this call).
    let (lines_tx, lines_rx) = std::sync::mpsc::channel::<String>();
    if let Some(out) = stdout {
        std::thread::spawn(move || {
            let mut lines = std::io::BufReader::new(out.take(MAX_TOOL_OUTPUT as u64));
            let mut line = String::new();
            loop {
                line.clear();
                match lines.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if lines_tx.send(line.trim_end_matches(['\n', '\r']).to_string()).is_err() {
                            break;
                        }
                    }
                }
            }
            // Past the cap the rest is read and dropped so the child never blocks on a full pipe.
            paddock_proc::cleanup::logged(
                "draining a tool's output",
                std::io::copy(&mut lines.into_inner().into_inner(), &mut std::io::sink()),
            );
        });
    } else {
        drop(lines_tx);
    }
    loop {
        match lines_rx.recv_timeout(Duration::from_millis(20)) {
            Ok(line) => on_line(&line),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if control.cancelled() || timed_out.load(Ordering::SeqCst) {
                    break;
                }
            }
        }
    }
    // Reap the tool under the guard's lock: a Cancel or a timeout that comes later finds the pid released and signals nothing (the
    // id may belong to another process by then).
    loop {
        if guard.reap_when_ended(&mut tool) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let status = tool.wait();
    // silent: the watcher has already ended when its receiver is gone (the tool ended or was stopped); the join below judges it
    #[allow(clippy::let_underscore_must_use, clippy::let_underscore_untyped)]
    let _ = done_tx.send(());
    paddock_proc::cleanup::join_warn("the tool watcher", watcher);
    if timed_out.load(Ordering::SeqCst) {
        return Err(too_slow(&program, timeout));
    }
    if control.cancelled() {
        return Err(PlatformError::Failed(format!("{program} was stopped.")));
    }
    runs.answered()?;
    match status {
        Some(s) if s.success() => Ok(()),
        _ => {
            let stderr = err.and_then(|h| h.join().ok()).unwrap_or_default();
            let text = String::from_utf8_lossy(&stderr);
            let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("no message").trim();
            Err(PlatformError::Failed(format!("{program} failed: {}", truncate(first, 200))))
        }
    }
}

/// Runs `cmd` and returns its standard output as text when it exits successfully; otherwise a
/// [`PlatformError::Failed`] with the start of its error output.
pub fn output_text(cmd: Command, timeout: Duration) -> Result<String, PlatformError> {
    let program = program_name(&cmd);
    let out = run_with_timeout(cmd, timeout)?;
    if out.status.success() {
        out.stdout()
    } else {
        let err = out.stderr_shown();
        let first = err.lines().find(|l| !l.trim().is_empty()).unwrap_or("no message").trim();
        Err(PlatformError::Failed(format!("{program} failed: {}", truncate(first, 200))))
    }
}

/// At most `max` characters of `s`.
pub(crate) fn truncate(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    pub(crate) fn shell(script: &str) -> Command {
        if cfg!(windows) {
            let mut c = command("cmd.exe");
            c.args(["/d", "/c", script]);
            c
        } else {
            let mut c = command("/bin/sh");
            c.args(["-c", script]);
            c
        }
    }

    /// For a tool that ends by itself, where time is not what the test is about: longer than nextest lets a test run, so a stalled
    /// machine only makes it slow (CI run 14470: `echo` took over 20 s).
    // The programs below that only a stop ends would run for an hour, also longer than a test may run: without the stop the test is red.
    // clock: data — longer than those programs run
    const NO_LIMIT: Duration = Duration::from_secs(7200);

    #[test]
    fn captures_output_of_a_finished_tool() {
        let out = run_with_timeout(shell("echo hello && echo oops 1>&2"), NO_LIMIT).unwrap();
        assert!(out.status.success());
        assert!(out.stdout().unwrap().contains("hello"));
        assert!(out.stderr().unwrap().contains("oops") && out.stderr_shown().contains("oops"));
        assert!(output_text(shell("echo hi"), NO_LIMIT).unwrap().contains("hi"));
    }

    /// Of a user whose system speaks German.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_tool_that_is_read_answers_in_english_and_one_for_the_user_in_theirs() {
        let german = || {
            let mut cmd = shell(r#"echo "$LC_ALL|$LANGUAGE""#);
            cmd.env("LC_ALL", "de_DE.UTF-8").env("LANGUAGE", "de");
            cmd
        };
        let limit = paddock_testkit::HANG_GUARD;
        let said = |ran: Result<Ran, PlatformError>| ran.unwrap().stdout().unwrap().trim().to_string();
        assert_eq!(said(run_with_timeout(german(), limit)), "C.UTF-8|");
        assert_eq!(said(run_to_its_end(german(), limit)), "C.UTF-8|");
        assert_eq!(said(run_for_the_user(german(), limit)), "de_DE.UTF-8|de");
        let mut lines = Vec::new();
        run_streaming(german(), limit, &NoControl, |line| lines.push(line.to_string())).unwrap();
        run_streaming_lowered(german(), limit, &NoControl, |line| lines.push(line.to_string())).unwrap();
        assert_eq!(lines, ["C.UTF-8|"; 2]);
    }

    /// Who only asks how the tool ended gets its answer; whoever asks for the text learns that a part is missing.
    #[cfg(unix)]
    #[test]
    fn a_text_that_is_cut_is_an_error_and_the_status_stays_known() {
        let much = |to: &str| run_with_timeout(shell(&format!("head -c 5000000 /dev/zero {to}")), NO_LIMIT).unwrap();
        let (out, err) = (much(""), much("1>&2"));
        assert!(out.status.success() && err.status.success());
        assert!(matches!(out.stdout(), Err(PlatformError::Failed(m)) if m.contains("sh printed more than")));
        assert!(matches!(err.stderr(), Err(PlatformError::Failed(m)) if m.contains("error output")));
        assert_eq!((out.stderr().unwrap(), err.stdout().unwrap()), (String::new(), String::new()));
        assert!(err.stderr_shown().contains("not all of it"));
        let why = output_text(shell("head -c 5000000 /dev/zero"), NO_LIMIT);
        assert!(matches!(&why, Err(PlatformError::Failed(_))));
    }

    #[test]
    fn a_failing_tool_reports_its_error_output() {
        let err = output_text(shell("echo bad thing 1>&2 && exit 3"), NO_LIMIT).unwrap_err();
        assert!(matches!(&err, PlatformError::Failed(m) if m.contains("bad thing")), "{err:?}");
    }

    #[test]
    fn stops_a_tool_that_hangs() {
        // It ends long after nextest has stopped the test, so an answer at all says that it was stopped.
        let hang = if cfg!(windows) {
            "ping -n 3601 127.0.0.1 >nul"
        } else {
            "sleep 3600"
        };
        // clock: expires — a tool that does not end
        let err = run_with_timeout(shell(hang), Duration::from_millis(300)).unwrap_err();
        assert!(
            matches!(&err, PlatformError::Timeout(why) if why.contains("took longer than 0.3 seconds, so Dyno stopped it.")),
            "{err:?}"
        );
    }

    #[test]
    fn a_missing_program_is_unsupported_and_names_no_arguments() {
        let mut cmd = command("dyno-no-such-program");
        cmd.args(["--token", "SECRET"]);
        let err = run_with_timeout(cmd, NO_LIMIT).unwrap_err();
        assert!(matches!(&err, PlatformError::Unsupported(m) if !m.contains("SECRET")), "{err:?}");
        assert_eq!(truncate("abcdef", 3), "abc");
    }

    /// A control a test cancels by hand; it runs the registered stop once, at once, like a job's cancel token.
    #[derive(Default)]
    struct Hand {
        cancelled: AtomicBool,
        stop: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
        parsed: std::sync::atomic::AtomicU64,
    }

    // Only the Unix-only cancel tests call it.
    #[cfg_attr(windows, allow(dead_code))]
    impl Hand {
        fn cancel(&self) {
            self.cancelled.store(true, Ordering::SeqCst);
            if let Some(f) = self.stop.lock().unwrap().as_ref() {
                f();
            }
        }
    }

    impl ReadControl for Hand {
        fn cancelled(&self) -> bool {
            self.cancelled.load(Ordering::SeqCst)
        }
        fn parsed(&self, n: u64) {
            self.parsed.store(n, Ordering::SeqCst);
        }
        fn on_cancel(&self, stop: Box<dyn Fn() + Send + Sync>) -> Box<dyn Send> {
            *self.stop.lock().unwrap() = Some(stop);
            Box::new(())
        }
    }

    #[test]
    fn a_streamed_tool_hands_over_its_lines_as_they_arrive() {
        let hand = Hand::default();
        let mut seen = Vec::new();
        run_streaming(shell("echo one && echo two"), NO_LIMIT, &hand, |l| seen.push(l.trim().to_string())).unwrap();
        assert_eq!(seen, ["one", "two"]);
        let err = run_streaming(shell("echo bad thing 1>&2 && exit 3"), NO_LIMIT, &hand, |_| {}).unwrap_err();
        assert!(matches!(&err, PlatformError::Failed(m) if m.contains("bad thing")), "{err:?}");
    }

    #[cfg(unix)]
    #[test]
    fn cancel_kills_a_streamed_tool_that_is_silent() {
        let hand = std::sync::Arc::new(Hand::default());
        let h = hand.clone();
        let (says, first) = std::sync::mpsc::channel();
        let canceller = std::thread::spawn(move || {
            first.recv().unwrap();
            h.cancel();
        });
        let mut lines = 0;
        // It ends long after nextest has stopped the test, so an answer at all says that Cancel did not wait for it.
        let err = run_streaming(shell("echo first && sleep 3600"), NO_LIMIT, hand.as_ref(), |_| {
            lines += 1;
            says.send(()).unwrap();
        })
        .unwrap_err();
        canceller.join().unwrap();
        assert_eq!(lines, 1, "the line that arrived before the cancel was handed over");
        assert!(matches!(&err, PlatformError::Failed(m) if m.contains("stopped")), "{err:?}");
    }

    /// Its helper keeps the output open: only the end of the whole tree ends the run.
    #[cfg(unix)]
    #[test]
    fn a_cancel_ends_a_tool_that_is_run_to_its_end() {
        let hand = std::sync::Arc::new(Hand::default());
        let h = hand.clone();
        let canceller = std::thread::spawn(move || {
            paddock_testkit::wait_until("the program to run", || h.stop.lock().unwrap().is_some());
            h.cancel();
        });
        let end = |r: Result<Ran, PlatformError>| r.map(|_| ()).unwrap_err().to_string();
        let said = end(run_until(
            // It ends long after nextest has stopped the test, so an answer at all says that it was stopped.
            shell("sleep 3600 & wait"),
            NO_LIMIT,
            AtStop::Ended,
            hand.as_ref(),
        ));
        canceller.join().unwrap();
        assert!(said.contains("was stopped"), "{said}");
        // The hand is empty again, so a program that starts shows itself.
        *hand.stop.lock().unwrap() = None;
        let said = end(run_until(shell("exit 0"), NO_LIMIT, AtStop::Ended, hand.as_ref()));
        assert!(said.contains("was stopped"), "{said}");
        assert!(hand.stop.lock().unwrap().is_none(), "a cancelled read starts nothing");
    }

    #[cfg(unix)]
    #[test]
    fn a_streamed_tool_that_hangs_is_stopped_at_its_timeout() {
        // It ends long after nextest has stopped the test, so an answer at all says that it was stopped.
        // clock: expires — a tool that does not end
        let err = run_streaming(shell("sleep 3600"), Duration::from_millis(300), &Hand::default(), |_| {}).unwrap_err();
        assert!(matches!(err, PlatformError::Timeout(_)), "{err:?}");
    }

    #[cfg(unix)]
    #[test]
    fn cancel_ends_the_whole_tree_of_a_streamed_tool_not_just_its_first_process() {
        // The tool says the pid of its helper as its first line; Cancel comes when that line has been handed over.
        let hand = Hand::default();
        let mut helper: Option<paddock_proc::ProcessId> = None;
        let err = run_streaming(shell("sleep 3600 & echo $!; wait"), NO_LIMIT, &hand, |line| {
            // Read while the helper lives: the identity (pid and start time), never the bare pid (rule 53).
            // conformance: recorded-pid — read in the line callback while the tool still `wait`s on its helper
            helper = line.trim().parse().ok().and_then(paddock_proc::ProcessId::of);
            hand.cancel();
        })
        .unwrap_err();
        assert!(matches!(&err, PlatformError::Failed(m) if m.contains("stopped")), "{err:?}");
        let helper = helper.expect("the first line was the pid of a running helper");
        paddock_testkit::wait_until("the tool's helper to end after Cancel", || helper.has_ended());
    }

    static KILLED: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
    fn record(id: paddock_proc::ProcessId) {
        KILLED.lock().unwrap().push(id.pid());
    }
    fn id(pid: u32) -> Option<paddock_proc::ProcessId> {
        Some(paddock_proc::ProcessId::new(pid, paddock_proc::StartTime::from_micros(1)))
    }

    #[test]
    fn a_missing_or_zero_pid_is_an_error_never_a_signal_to_our_own_process_group() {
        assert!(matches!(TreeGuard::new(None, record), Err(PlatformError::Failed(_))));
        assert!(
            matches!(TreeGuard::new(id(0), record), Err(PlatformError::Failed(_))),
            "pid 0 is every process of our own group"
        );
        assert!(TreeGuard::new(id(4242), record).is_ok());
    }

    #[test]
    fn a_cancel_after_the_tool_was_reaped_signals_nothing_because_the_pid_may_belong_to_someone_else_by_then() {
        let before = KILLED.lock().unwrap().len();
        let guard = TreeGuard::new(id(777_001), record).unwrap();
        guard.kill();
        assert_eq!(
            KILLED.lock().unwrap()[before..],
            [777_001],
            "while the tool lives, Cancel reaches it"
        );
        guard.reaped();
        guard.kill();
        guard.kill();
        assert_eq!(
            KILLED.lock().unwrap().len(),
            before + 1,
            "after it was reaped, nothing is signalled"
        );
    }
}
