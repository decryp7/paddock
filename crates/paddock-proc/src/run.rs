//! Running a program to completion with a timeout and an output cap. On a timeout, or when the output reaches the cap
//! and the caller asked to stop there, the whole process tree is ended and reaped, so no helper is left behind.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]

use crate::identity::ProcessId;
use crate::run_watch::{RunWatch, Why};
use crate::tree::kill_tree;
use std::io::Read;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Most bytes kept of each output stream unless [`Limits::max_output`] says otherwise.
pub const DEFAULT_MAX_OUTPUT: usize = 4 * 1024 * 1024;
/// No output, no CPU and no bytes read or written in the whole process tree for this long is a hang (user decision 699).
pub use paddock_env::patience::STALL;
/// This much processor time with no new output and no bytes read or written is a program that spins (user decision 707). It is not the time
/// that passes: a slow machine gives a healthy program little of it. The same for every outside program and step; nothing sets a shorter one.
/// Tests have nextest's 15 minutes of wall time instead.
pub const SPIN: Duration = Duration::from_secs(15 * 60);
/// No output and no byte read or written for this long ends a watched run, whatever processor time it uses. A program that asks a silent server
/// again and again needs so little of it that a spin would show after days.
pub(crate) const SILENT: Duration = Duration::from_secs(60 * 60);
/// How long to wait for the pipes to close after the tree was ended (a helper that left the tree may still hold them).
pub(crate) const PIPE_GRACE: Duration = Duration::from_secs(2);

/// How far a run may go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The run is ended after this long ([`Duration::MAX`] in [`Limits::hang_guarded`]: no wall clock). A program file
    /// that is still busy is tried again for this long too, and for [`STALL`] at most.
    pub timeout: Duration,
    /// End the run when the tree wrote no output, used no CPU and read or wrote no bytes for this long ([`crate::hang`]). The same time ends a
    /// run whose program nobody could look at ([`Output::not_known`]), and, after the program's own end, one whose output another program
    /// goes on holding ([`Printed::text`] says so). An hour without output and without a byte read or written ends it in any case.
    pub stall: Option<Duration>,
    /// With [`Limits::stall`]: end the run when the tree used this much processor time and wrote no output and read or wrote no bytes.
    pub spin: Option<Duration>,
    /// Most bytes kept of each of stdout and stderr; the rest is read and dropped so the child never blocks on a full
    /// pipe.
    pub max_output: usize,
    /// End the tree as soon as a stream reaches `max_output` (an endless writer) instead of dropping the rest.
    pub stop_on_cap: bool,
    /// Lower the child's priority right after the start (Unix; Windows needs [`crate::lower_priority`] on the command).
    pub lowered: bool,
}

impl Limits {
    /// A timeout with the default output cap, dropping what exceeds it.
    pub fn new(timeout: Duration) -> Limits {
        Limits {
            timeout,
            max_output: DEFAULT_MAX_OUTPUT,
            stop_on_cap: false,
            lowered: false,
            stall: None,
            spin: None,
        }
    }

    /// The limits of an outside program (npm, git, a compiler) whose run time nobody can know (user decisions 693, 699 and 707): no
    /// wall clock; it is ended when nothing in its tree moves for [`STALL`], or when it spins for [`SPIN`]. A slow machine never ends it.
    /// Every run has an end all the same ([`Limits::stall`]), unless it goes on printing or reading and writing.
    pub fn hang_guarded() -> Limits {
        // clock: matter — the longest time there is, so it ends nothing
        let mut l = Limits::new(Duration::MAX).stall(STALL);
        l.spin = Some(SPIN);
        l
    }

    /// With a stall check: the run is also ended when nothing moved for `quiet` (see [`Limits::stall`]).
    pub fn stall(mut self, quiet: Duration) -> Limits {
        self.stall = Some(quiet);
        self
    }

    /// With another output cap.
    pub fn max_output(mut self, bytes: usize) -> Limits {
        self.max_output = bytes;
        self
    }

    /// Lower the child's priority after it started, from here through the held child (no fork window).
    pub fn lowered(mut self) -> Limits {
        self.lowered = true;
        self
    }

    /// End the run when the cap is reached.
    pub fn stop_on_cap(mut self) -> Limits {
        self.stop_on_cap = true;
        self
    }
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The program exited on its own (any status).
    Exited(ExitStatus),
    /// It did not finish within [`Limits::timeout`] or [`Limits::stall`] and its tree was ended. [`Output::not_known`] says whether it is
    /// known that it had stopped.
    TimedOut,
    /// It wrote more than [`Limits::max_output`] and [`Limits::stop_on_cap`] ended its tree.
    OutputCap,
}

#[cfg(any(test, feature = "test-support"))]
impl Outcome {
    /// It ended by itself with this exit code, for tests.
    pub fn fake_exit(code: u8) -> Outcome {
        #[cfg(unix)]
        let status = std::os::unix::process::ExitStatusExt::from_raw(i32::from(code) << 8);
        #[cfg(windows)]
        let status = std::os::windows::process::ExitStatusExt::from_raw(u32::from(code));
        Outcome::Exited(status)
    }
}

/// What a run produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// How it ended.
    pub outcome: Outcome,
    // Private: only `Printed` gives what was printed, because it knows whether a part is missing.
    /// Standard output, at most [`Limits::max_output`] bytes.
    stdout: Vec<u8>,
    /// Standard error, at most [`Limits::max_output`] bytes.
    stderr: Vec<u8>,
    /// Why a part of the standard output is missing.
    stdout_cut: Option<Cut>,
    /// Why a part of the error output is missing.
    stderr_cut: Option<Cut>,
    /// See [`Output::not_known`].
    not_known: Option<String>,
}

/// A program's text that is not known to be whole. Whoever decides on such a text would decide on something that is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cut {
    program: String,
    stream: &'static str,
    missing: Missing,
}

/// What became of the rest of a stream.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Missing {
    /// More was printed than this many bytes, and the rest was dropped.
    Over(usize),
    /// It could not be read; why.
    Unread(String),
    /// The run ended the program before it had closed the stream.
    Stopped,
    /// The run ended the program, and whether it had stopped is not known; the words of [`Output::not_known`].
    NotKnown(String),
    /// Nobody could end the program, so perhaps it still runs; the words of [`Output::not_known`].
    NotEnded(String),
    /// The program ended by itself, and another one still held the stream when the time was up. Nobody knows whether more was to come.
    Held,
}

impl std::fmt::Display for Cut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Cut {
            program, stream, ..
        } = self;
        match &self.missing {
            Missing::Over(max) => write!(
                f,
                "{program} printed more than {max} bytes to its {stream}, and only the first {max} were kept. Ask it for less, or raise the limit"
            ),
            Missing::Unread(why) => write!(
                f,
                "the {stream} of {program} could not be read to its end: {why}. Try again"
            ),
            Missing::Stopped => write!(
                f,
                "{program} was ended before it was done, so its {stream} is not whole. Try again; if it is ended again, find out what it waits for"
            ),
            Missing::NotKnown(why) => write!(
                f,
                "{program} {why}. So its {stream} is not whole. Try again; if it says the same, look at the machine and at whom it asks"
            ),
            Missing::NotEnded(why) => write!(
                f,
                "{program} {why}. So its {stream} is not whole. Look whether it still runs, and wait for its end before you start it again"
            ),
            Missing::Held => write!(
                f,
                "{program} has ended, but a program that it left behind still held its {stream} when the time was up, so more could have come. Try again; if it says the same, end the program that was left behind"
            ),
        }
    }
}

impl std::error::Error for Cut {}

/// For callers whose error is a text.
impl From<Cut> for String {
    fn from(cut: Cut) -> String {
        cut.to_string()
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Cut {
    fn fake(stream: &'static str, missing: Missing) -> Cut {
        Cut {
            program: "the program".into(),
            stream,
            missing,
        }
    }
}

/// What a program printed to one of its streams. Whoever decides on it takes [`text`](Self::text) or [`bytes`](Self::bytes), which refuse
/// a part; whoever only shows it to a person takes [`shown`](Self::shown).
#[derive(Debug, Clone, Copy)]
pub struct Printed<'a> {
    bytes: &'a [u8],
    cut: Option<&'a Cut>,
}

impl<'a> Printed<'a> {
    /// All of it.
    ///
    /// # Errors
    ///
    /// A [`Cut`] when it isn't known to be whole.
    pub fn bytes(self) -> Result<&'a [u8], Cut> {
        self.cut.map_or(Ok(self.bytes), |cut| Err(cut.clone()))
    }

    /// All of it as lossy UTF-8.
    ///
    /// # Errors
    ///
    /// A [`Cut`] when it isn't known to be whole.
    pub fn text(self) -> Result<String, Cut> {
        self.bytes()
            .map(|all| String::from_utf8_lossy(all).into_owned())
    }

    /// The start of it, up to and with the first `end`: a program that marks the end of its answer has given it whole, whatever is missing
    /// behind it. `None` when it is whole and has no such mark.
    ///
    /// # Errors
    ///
    /// A [`Cut`] when the mark isn't there and could have come.
    pub fn up_to(self, end: &str) -> Result<Option<String>, Cut> {
        let text = String::from_utf8_lossy(self.bytes);
        match (text.find(end), self.cut) {
            (Some(at), _) => Ok(Some(text[..at + end.len()].to_string())),
            (None, None) => Ok(None),
            (None, Some(cut)) => Err(cut.clone()),
        }
    }

    /// What there is of it, for a person: when it isn't known to be whole, the last line says so. Never decide on it.
    pub fn shown(self) -> String {
        let text = String::from_utf8_lossy(self.bytes);
        let Some(cut) = self.cut else {
            return text.into_owned();
        };
        let what = match cut.missing {
            Missing::Held => "perhaps not all of it",
            Missing::Over(_)
            | Missing::Unread(_)
            | Missing::Stopped
            | Missing::NotKnown(_)
            | Missing::NotEnded(_) => "not all of it",
        };
        format!("{}\n({what}: {cut})", text.trim_end())
            .trim_start()
            .to_string()
    }

    /// Like [`shown`](Self::shown), for a message that says itself how the program ended ("failed (signal 9): its last words"): what a program
    /// wrote until it was ended stands there without a second word about its end. A part that got lost is still marked, and so is an end of
    /// which nobody knows whether the program had stopped.
    pub fn last_words(self) -> String {
        match self.cut {
            Some(cut) if cut.missing == Missing::Stopped => {
                String::from_utf8_lossy(self.bytes).into_owned()
            }
            _ => self.shown(),
        }
    }
}

impl Output {
    /// What is not known about the end of the program ([`Outcome::TimedOut`]), as words to stand behind its name: it was ended, and nobody
    /// knows whether it had stopped, or nobody could end it. `None` when all is known, and when it ended by itself. Whoever writes about the
    /// end of a run says this and not that the program hung.
    pub fn not_known(&self) -> Option<&str> {
        self.not_known.as_deref()
    }

    /// Why it did not end by itself, in words that stand behind the program's name; `None` when it did.
    pub fn unfinished(&self) -> Option<&str> {
        match self.outcome {
            Outcome::Exited(_) => None,
            Outcome::OutputCap => Some("was ended, because it wrote too much"),
            Outcome::TimedOut => Some(self.not_known().unwrap_or(DID_NOT_GET_ON)),
        }
    }

    /// It exited with status 0.
    pub fn success(&self) -> bool {
        matches!(self.outcome, Outcome::Exited(s) if s.success())
    }

    /// A run that never was, for tests of what is made of one: both streams are whole.
    #[cfg(any(test, feature = "test-support"))]
    pub fn fake(outcome: Outcome, stdout: &str, stderr: &str) -> Output {
        Output {
            outcome,
            stdout: stdout.into(),
            stderr: stderr.into(),
            stdout_cut: None,
            stderr_cut: None,
            not_known: None,
        }
    }

    /// The same run, whose program was ended without anybody knowing whether it had stopped; `why`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn ended_unknown(mut self, why: &str) -> Output {
        let why = ended_blind(why);
        self.outcome = Outcome::TimedOut;
        self.stdout_cut = Some(Cut::fake("standard output", Missing::NotKnown(why.clone())));
        self.stderr_cut = Some(Cut::fake("error output", Missing::NotKnown(why.clone())));
        self.not_known = Some(why);
        self
    }

    /// The same run with a part of its standard output missing.
    #[cfg(any(test, feature = "test-support"))]
    pub fn cut_stdout(mut self) -> Output {
        self.stdout_cut = Some(Cut::fake("standard output", Missing::Over(4)));
        self
    }

    /// The same run with a part of its error output missing.
    #[cfg(any(test, feature = "test-support"))]
    pub fn cut_stderr(mut self) -> Output {
        self.stderr_cut = Some(Cut::fake("error output", Missing::Over(4)));
        self
    }

    /// The same run, where a program left behind still held both streams.
    #[cfg(any(test, feature = "test-support"))]
    pub fn held(mut self) -> Output {
        self.stdout_cut = Some(Cut::fake("standard output", Missing::Held));
        self.stderr_cut = Some(Cut::fake("error output", Missing::Held));
        self
    }

    /// The same run, whose program was ended before it was done.
    #[cfg(any(test, feature = "test-support"))]
    pub fn stopped(self) -> Output {
        self.ended_by_the_caller("the program")
    }

    /// The same run, whose program the caller ended: a stream that isn't cut already is not whole. Windows ends a program with an exit
    /// code, so the run itself can't tell.
    pub(crate) fn ended_by_the_caller(mut self, program: &str) -> Output {
        for (cut, stream) in [
            (&mut self.stdout_cut, "standard output"),
            (&mut self.stderr_cut, "error output"),
        ] {
            cut.get_or_insert_with(|| Cut {
                program: program.to_owned(),
                stream,
                missing: Missing::Stopped,
            });
        }
        self
    }

    /// What it printed to its standard output.
    pub fn stdout(&self) -> Printed<'_> {
        Printed {
            bytes: &self.stdout,
            cut: self.stdout_cut.as_ref(),
        }
    }

    /// Its standard output as an answer when it ended well, so all of it or why it is not; after a bad end what there is, to show.
    pub fn printed(&self) -> Result<String, Cut> {
        if self.success() {
            self.stdout().text()
        } else {
            Ok(self.stdout().shown())
        }
    }

    /// What it printed to its error output.
    pub fn stderr(&self) -> Printed<'_> {
        Printed {
            bytes: &self.stderr,
            cut: self.stderr_cut.as_ref(),
        }
    }
}

/// Why a program could not be run. Messages name the program (its file name, never its arguments) and say what to do.
#[derive(Debug)]
pub enum RunError {
    /// The program does not exist or is not on the `PATH`.
    NotFound(String),
    /// The program exists but may not be run.
    PermissionDenied(String),
    /// Starting it failed for another reason.
    Spawn(String, std::io::Error),
    /// Waiting for it failed.
    Wait(String, std::io::Error),
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::NotFound(p) => write!(
                f,
                "{p} is not available on this computer. Install it or check the PATH."
            ),
            RunError::PermissionDenied(p) => {
                write!(f, "Not allowed to run {p}. Check its permissions.")
            }
            RunError::Spawn(p, e) => write!(f, "{p} could not be started: {e}"),
            RunError::Wait(p, e) => write!(f, "Waiting for {p} failed: {e}"),
        }
    }
}

impl std::error::Error for RunError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            RunError::Spawn(_, e) | RunError::Wait(_, e) => Some(e),
            _ => None,
        }
    }
}

/// The program's file name, for messages.
pub(crate) fn program_name(cmd: &Command) -> String {
    std::path::Path::new(cmd.get_program())
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[derive(Default)]
struct Captured {
    bytes: Vec<u8>,
    /// The rest that was dropped or could not be read.
    missing: Option<Missing>,
    /// When the stream was at its end.
    ended: Option<Instant>,
    /// Every byte read from the pipe, the dropped ones included (the stall check's output count).
    seen: u64,
}

enum Event {
    /// The program has ended. Its `Child` comes along, see `status` in [`run_bounded_inner`].
    Exit(std::io::Result<ExitStatus>, Child),
    Cap,
    Drained,
}

/// Reads what is there next. A signal that comes in between is no end.
pub(crate) fn read_some(from: &mut impl Read, into: &mut [u8]) -> std::io::Result<usize> {
    loop {
        match from.read(into) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            read => return read,
        }
    }
}

/// What stands in the place of error output that could not be read.
pub(crate) fn unread(why: &std::io::Error) -> String {
    format!(" (the rest of its error output could not be read: {why})")
}

fn drain(
    mut r: impl Read + Send + 'static,
    max: usize,
    stop_on_cap: bool,
    tx: mpsc::Sender<Event>,
) -> Arc<Mutex<Captured>> {
    let cap = Arc::new(Mutex::new(Captured::default()));
    let shared = cap.clone();
    std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        let mut told = false;
        loop {
            let n = match read_some(&mut r, &mut chunk) {
                Ok(0) => {
                    shared.lock().unwrap_or_else(|p| p.into_inner()).ended = Some(Instant::now());
                    break;
                }
                Ok(n) => n,
                Err(e) => {
                    log::warn!("The output of a program could not be read to its end: {e}");
                    shared.lock().unwrap_or_else(|p| p.into_inner()).missing =
                        Some(Missing::Unread(e.to_string()));
                    break;
                }
            };
            let mut c = shared.lock().unwrap_or_else(|p| p.into_inner());
            c.seen = c.seen.saturating_add(n as u64);
            let room = max.saturating_sub(c.bytes.len());
            c.bytes.extend_from_slice(&chunk[..n.min(room)]);
            if n > room {
                c.missing = Some(Missing::Over(max));
                if stop_on_cap && !told {
                    told = true;
                    paddock_env::nobody_waits(tx.send(Event::Cap));
                }
            }
        }
        paddock_env::nobody_waits(tx.send(Event::Drained));
    });
    cap
}

fn take(c: &Arc<Mutex<Captured>>) -> Captured {
    std::mem::take(&mut *c.lock().unwrap_or_else(|p| p.into_inner()))
}

/// Runs `cmd` to completion with stdin closed and stdout and stderr captured under `limits`. A non-zero exit is not an
/// error: look at [`Output::outcome`]. A timeout or the output cap ends the program's whole tree (the child leads its
/// own process group on Unix) and is reported in the outcome, with what it wrote until then.
pub fn run_bounded(cmd: Command, limits: Limits) -> Result<Output, RunError> {
    run_bounded_inner(cmd, limits, None, &|_| {}, Seams::default())
}

/// [`run_bounded`] that tells `on_start` the program's identity right after it started, before the run waits for anything: a caller
/// that may have to give up on the run (an abandoned phase of a step) can then end the tree itself, by identity, instead of
/// leaving it to the run's own timeout. The identity is `None` when the start time cannot be read (the run logs that): such a
/// program has no identity to end it by.
pub fn run_bounded_noting(
    cmd: Command,
    limits: Limits,
    on_start: &dyn Fn(Option<ProcessId>),
) -> Result<Output, RunError> {
    run_bounded_inner(cmd, limits, None, on_start, Seams::default())
}

/// The most bytes [`run_bounded_with_input`] writes to a child.
pub const MAX_INPUT: usize = 64 * 1024 * 1024;

/// [`run_bounded`] with `input` written to the child's standard input on a thread of its own, then closed: a request list for a
/// batch program (`git cat-file --batch`, `git diff-tree --stdin`, `git hash-object --stdin`) in one start. A child that stops
/// reading early does not block the run (the writer's error is ignored; the outcome says how the child ended).
///
/// # Errors
///
/// As [`run_bounded`], and [`RunError::Spawn`] when `input` is over [`MAX_INPUT`].
pub fn run_bounded_with_input(
    cmd: Command,
    input: Vec<u8>,
    limits: Limits,
) -> Result<Output, RunError> {
    run_bounded_with_input_noting(cmd, input, limits, &|_| {})
}

/// [`run_bounded_with_input`] that tells `on_start` the program's identity right after it started, as [`run_bounded_noting`] does.
/// The limit's clock starts after `on_start` returns and the input is written after it too, so a caller may wait in it for an event
/// of the program's own (a test waits for a helper to report) without spending the limit on that wait.
///
/// # Errors
///
/// As [`run_bounded_with_input`].
pub fn run_bounded_with_input_noting(
    cmd: Command,
    input: Vec<u8>,
    limits: Limits,
    on_start: &dyn Fn(Option<ProcessId>),
) -> Result<Output, RunError> {
    if input.len() > MAX_INPUT {
        return Err(RunError::Spawn(
            program_name(&cmd),
            std::io::Error::other(format!(
                "an input of {} bytes is over the {MAX_INPUT}-byte limit",
                input.len()
            )),
        ));
    }
    run_bounded_inner(cmd, limits, Some(input), on_start, Seams::default())
}

/// What a test sets to reach a timing of the run that a loaded machine only sometimes produces (ER-12): the production values are the
/// defaults, and only the tests of this file build another.
#[derive(Clone, Copy)]
struct Seams {
    /// How long the waiter thread holds back before it reads the child's status; `None`: it is lost without one.
    waiter_delay: Option<Duration>,
    /// How long, after the tree was ended, the run waits for the pipes (a status that is certain to come is waited for apart).
    pipe_grace: Duration,
    /// How the started program is identified.
    root: fn(u32) -> Option<ProcessId>,
    /// How the stall check looks at the tree.
    look: fn(ProcessId) -> Option<crate::Progress>,
    /// See [`SILENT`].
    silent: Duration,
    /// How far the clock of the run is, from its start and the bytes printed so far.
    time: fn(Instant, u64) -> Duration,
    /// Measurement only: takes the bytes away from the watch.
    bytes: fn(u64) -> u64,
}

impl Default for Seams {
    fn default() -> Self {
        Self {
            waiter_delay: Some(Duration::ZERO),
            pipe_grace: PIPE_GRACE,
            root: ProcessId::of,
            look: crate::tree_progress,
            silent: SILENT,
            time: |started, _| started.elapsed(),
            bytes: |seen| seen,
        }
    }
}

fn run_bounded_inner(
    mut cmd: Command,
    limits: Limits,
    input: Option<Vec<u8>>,
    on_start: &dyn Fn(Option<ProcessId>),
    seams: Seams,
) -> Result<Output, RunError> {
    let name = program_name(&cmd);
    cmd.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    crate::sys::own_group(&mut cmd);
    let start = crate::command::spawn_retrying_within(&mut cmd, limits.timeout);
    let mut child = start.map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => RunError::NotFound(name.clone()),
        std::io::ErrorKind::PermissionDenied => RunError::PermissionDenied(name.clone()),
        _ => RunError::Spawn(name.clone(), e),
    })?;
    if limits.lowered {
        crate::sys::lower_child(&child);
    }
    // Taken before the waiter thread can reap the child: by the time a timeout ends the tree, the program may have exited
    // and its pid been handed on, so the tree is ended by identity (ADR 0033).
    let root = (seams.root)(child.id());
    if root.is_none() {
        log::warn!(
            "The start time of {name} (pid {}) could not be read: a timeout or the output cap cannot end its tree",
            child.id()
        );
    }
    on_start(root);
    if let (Some(bytes), Some(mut stdin)) = (input, child.stdin.take()) {
        std::thread::spawn(move || {
            use std::io::Write;
            // A child that stopped reading (or ended) closes the pipe; its outcome is what the run reports.
            crate::cleanup::logged("writing the input of a program", stdin.write_all(&bytes));
        });
    }
    let (tx, rx) = mpsc::channel();
    let mut pipes = 0;
    let out = child.stdout.take().map(|s| {
        pipes += 1;
        drain(s, limits.max_output, limits.stop_on_cap, tx.clone())
    });
    let err = child.stderr.take().map(|s| {
        pipes += 1;
        drain(s, limits.max_output, limits.stop_on_cap, tx.clone())
    });
    let waiter = tx.clone();
    std::thread::spawn(move || {
        let Some(delay) = seams.waiter_delay else {
            return;
        };
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        // Gone once the run has ended: the tree was killed.
        paddock_env::nobody_waits(waiter.send(Event::Exit(child.wait(), child)));
    });
    drop(tx);

    let started = Instant::now();
    let mut watch = limits
        .stall
        .map(|stall| RunWatch::new(stall, limits.spin, seams.silent));
    let seen = || {
        [&out, &err]
            .into_iter()
            .flatten()
            .map(|c| c.lock().unwrap_or_else(|p| p.into_inner()).seen)
            .sum::<u64>()
    };
    // The `Child` is kept with its status until the run returns, whatever the way out. On Windows its open handle keeps the program's number
    // from being given out again, so the ends below can't meet a stranger's tree. On Unix it guarantees nothing: the wait has given the number back.
    let mut status: Option<(std::io::Result<ExitStatus>, Child)> = None;
    let mut stopped: Option<Outcome> = None;
    let mut not_known: Option<String> = None;
    let mut killed_at: Option<Instant> = None;
    // Taken before the tree of a program that has ended is ended: a stream that closes from then on may have closed because of that.
    let mut stopping_at: Option<Instant> = None;
    // The program had ended before the limit was read, only the waiter had not yet read its status: that status is certain to come, so
    // it is waited for up to the hang guard, not the pipes' grace (a starved waiter thread is not a lost status).
    let mut ended_unread = false;
    while status.is_none() || pipes > 0 {
        let wait = match killed_at {
            // After the kill the tree is gone; only a helper that left it can still hold a pipe.
            Some(at) => if ended_unread && status.is_none() {
                paddock_env::hang_guard::HANG_GUARD
            } else {
                seams.pipe_grace
            }
            .saturating_sub(at.elapsed()),
            None => {
                let guard = limits.timeout.saturating_sub(started.elapsed());
                watch
                    .as_ref()
                    .map_or(guard, |w| guard.min(w.sample_interval()))
            }
        };
        // clock: matter — a time that the caller gave (C201 asks it for the reason, where it reads the caller); or the next look, which ends nothing
        match rx.recv_timeout(wait) {
            Ok(Event::Exit(s, child)) => status = Some((s, child)),
            Ok(Event::Drained) => pipes -= 1,
            Ok(Event::Cap) => {
                if killed_at.is_none() {
                    stopped = Some(Outcome::OutputCap);
                    if let Some(r) = root {
                        kill_tree(r);
                    }
                    killed_at = Some(Instant::now());
                }
            }
            Err(RecvTimeoutError::Timeout) if killed_at.is_some() => break,
            Err(RecvTimeoutError::Timeout) => {
                let printed = seen();
                let now = (seams.time)(started, printed);
                let why = match watch.as_mut() {
                    // clock: matter — a time that the caller gave
                    Some(watch) if now < limits.timeout => {
                        watch.look(now, status.is_some(), (seams.bytes)(printed), || {
                            root.and_then(seams.look)
                        })
                    }
                    _ => Some(Why::Limit),
                };
                let Some(why) = why else { continue };
                not_known = log_end(&name, why);
                // Even when the program exited and only a helper holds the pipes open, the tree is ended. A program that had already
                // ended on its own, only not yet read by the waiter (it starts after `on_start`, so under load the limit can win that
                // race), is `Exited` with its real status: it ended before this kill, which is read from the OS (a zombie, or the
                // signaled handle), never guessed from the exit code. Its pid is still held by the unreaped child.
                if status.is_none() {
                    if root.is_some_and(crate::sys::root_ended) {
                        ended_unread = true;
                    } else {
                        stopped = Some(Outcome::TimedOut);
                    }
                }
                stopping_at = Some(Instant::now());
                if let Some(r) = root {
                    kill_tree(r);
                }
                killed_at = Some(Instant::now());
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let outcome = match (stopped, status) {
        (Some(o), _) => o,
        (None, Some((Ok(s), _))) => Outcome::Exited(s),
        (None, Some((Err(e), _))) => return Err(RunError::Wait(name, e)),
        // The waiter vanished without a status: report it as a wait failure.
        (None, None) => {
            return Err(RunError::Wait(
                name,
                std::io::Error::other("the process status was lost"),
            ));
        }
    };
    let (o, e) = (
        out.map(|c| take(&c)).unwrap_or_default(),
        err.map(|c| take(&c)).unwrap_or_default(),
    );
    // Without the start time nobody ends a program (rule 53).
    let not_ended = root.is_none().then(|| NOT_ENDED.to_string());
    // It counts only for a program that had not ended before.
    let not_known = not_ended
        .or(not_known)
        .filter(|_| outcome == Outcome::TimedOut);
    // Only a program that ended with an exit code had said all it wanted to: one that was ended, by this run or by anybody else, may
    // have had more to print, even when its stream came to an end. And after the program's own end a helper may still have held the stream.
    let cut = |c: &Captured, stream: &'static str| {
        let in_time = c
            .ended
            .is_some_and(|end| stopping_at.is_none_or(|stopping| end <= stopping));
        let missing = c.missing.clone().or(match outcome {
            Outcome::Exited(status) if status.code().is_some() => {
                (!in_time).then_some(Missing::Held)
            }
            _ => Some(match &not_known {
                Some(why) if root.is_none() => Missing::NotEnded(why.clone()),
                Some(why) => Missing::NotKnown(why.clone()),
                None => Missing::Stopped,
            }),
        });
        missing.map(|missing| Cut {
            program: name.clone(),
            stream,
            missing,
        })
    };
    let (stdout_cut, stderr_cut) = (cut(&o, "standard output"), cut(&e, "error output"));
    let output = Output {
        outcome,
        stdout: o.bytes,
        stderr: e.bytes,
        stdout_cut,
        stderr_cut,
        not_known,
    };
    log_tool_run(&name, cmd.get_args().count(), started.elapsed(), &output);
    Ok(output)
}

/// The words for a program that a limit ended.
const DID_NOT_GET_ON: &str = "was ended, because it did not get on within its limits";

/// The words for a program without a readable start time.
pub(crate) const NOT_ENDED: &str = "could not be ended, because the system did not say when it had started, and perhaps it still runs";

/// The words for a program that was ended without anybody knowing whether it had stopped; `why`.
fn ended_blind(why: &str) -> String {
    format!("was ended, and whether it had stopped is not known: {why}")
}

/// Says why the watch ends a run ([`log_tool_run`] tells of a time limit), and what is not known then ([`Output::not_known`]).
pub(crate) fn log_end(name: &str, why: Why) -> Option<String> {
    let mins = |time: Duration| match time.as_secs() {
        secs @ 0..120 => format!("{secs} s"),
        secs => format!("{} minutes", secs / 60),
    };
    let (what, time, not_known) = match why {
        Why::Limit => return None,
        Why::Hung(time) => (
            "tool.run stalled: no output, CPU or I/O; ending its tree",
            time,
            None,
        ),
        Why::Spins(time) => (
            "tool.run spinning: CPU but no output or I/O; ending its tree",
            time,
            None,
        ),
        Why::Unseen(time) => (
            "tool.run not known: nobody could look at it, and it printed nothing; ending its tree",
            time,
            Some(ended_blind(&format!(
                "nobody could look at it for {}",
                mins(time)
            ))),
        ),
        Why::Silent(time) => (
            "tool.run not known: a little CPU, no output and no I/O; ending its tree",
            time,
            Some(ended_blind(&format!(
                "it printed nothing and read and wrote nothing for {}, but it used some processor time",
                mins(time)
            ))),
        ),
        Why::Held(time) => (
            "tool.run ended, and another program goes on holding its output; ending what is left of its tree",
            time,
            None,
        ),
    };
    log::warn!(Tool = name, QuietS = time.as_secs(); "{what}");
    not_known
}

/// The `tool.run` line (ER-27): the program's name (never its arguments, which can hold paths and secrets) and how many there were,
/// how it ended (exit code, timeout or output cap), how long it took, and the last of its error output when it did not succeed. A run
/// that succeeded is a debug line (tools run on every poll); one that did not is a warning.
fn log_tool_run(name: &str, args: usize, took: Duration, output: &Output) {
    let ms = u64::try_from(took.as_millis()).unwrap_or(u64::MAX);
    let (how, tail) = describe_run(output);
    if output.success() {
        log::debug!(Tool = name, Args = args, Ms = ms, Exit = how.as_str(); "tool.run");
    } else if first_failure(name, &how) {
        log::warn!(Tool = name, Args = args, Ms = ms, Exit = how.as_str(), StderrTail = tail.as_str(); "tool.run failed");
    } else {
        // The same program failing the same way again (a poll every few seconds) is told once; the repeats are debug lines.
        log::debug!(Tool = name, Args = args, Ms = ms, Exit = how.as_str(); "tool.run failed again");
    }
}

/// Whether this program has not yet failed with this exit in this run of the process. Bounded: past [`MAX_FAILURE_KEYS`] distinct pairs
/// every further failure counts as seen.
fn first_failure(name: &str, how: &str) -> bool {
    use std::collections::HashSet;
    static SEEN: Mutex<Option<HashSet<(String, String)>>> = Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    let set = seen.get_or_insert_with(HashSet::new);
    if set.len() >= MAX_FAILURE_KEYS {
        return false;
    }
    set.insert((name.to_string(), how.to_string()))
}

/// Most distinct (program, exit) failures remembered for [`first_failure`].
const MAX_FAILURE_KEYS: usize = 256;

/// `text` with anything that could be a user's path or file name replaced. Per line, from the first word that holds a `/` or a `\\`
/// (quotes and punctuation stuck to it are part of the word) to the end of the line becomes `<path>`: a path may hold spaces, so
/// there is no telling where it ends. The words before it keep the cause readable, and a trailing `: <phrase>` survives when the phrase
/// is one of the OS's own error texts ([`ERRNO_PHRASES`]; a match against a fixed list, never free text). A remaining word that looks
/// like a file name (a dot and a short extension) becomes `<file>`.
fn scrub_paths(text: &str) -> String {
    text.lines().map(scrub_line).collect::<Vec<_>>().join("\n")
}

/// The OS's error texts that may follow a removed path (no user content in any of them).
const ERRNO_PHRASES: [&str; 14] = [
    "Permission denied",
    "Operation not permitted",
    "No such file or directory",
    "File exists",
    "Is a directory",
    "Not a directory",
    "Directory not empty",
    "Read-only file system",
    "Device or resource busy",
    "No space left on device",
    "Input/output error",
    "Too many open files",
    "Access is denied",
    "The system cannot find the path specified",
];

fn scrub_line(line: &str) -> String {
    // The byte index where the first word holding a separator starts.
    let mut cut = None;
    let mut word_start = None;
    for (i, c) in line.char_indices() {
        if c.is_whitespace() {
            word_start = None;
            continue;
        }
        let start = *word_start.get_or_insert(i);
        if c == '/' || c == '\\' {
            cut = Some(start);
            break;
        }
    }
    let head = &line[..cut.unwrap_or(line.len())];
    let words: Vec<String> = head
        .split_whitespace()
        .map(|w| {
            if looks_like_file_name(w) {
                "<file>".to_string()
            } else {
                w.to_string()
            }
        })
        .collect();
    let mut out = words.join(" ");
    if let Some(at) = cut {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str("<path>");
        let tail = line[at..].trim_end();
        if let Some(phrase) = ERRNO_PHRASES
            .iter()
            .find(|p| tail.ends_with(&format!(": {p}")))
        {
            out.push_str(": ");
            out.push_str(phrase);
        }
    }
    out
}

/// A word with a dot inside and a short alphanumeric extension after the last one (`plan.docx`, `tax-return.pdf`), not a version number.
fn looks_like_file_name(word: &str) -> bool {
    let word =
        word.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ':' | '(' | ')' | '.'));
    let Some((stem, ext)) = word.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && (1..=5).contains(&ext.len())
        && ext.chars().all(|c| c.is_ascii_alphanumeric())
        && ext.chars().any(|c| c.is_ascii_alphabetic())
        && stem.chars().any(|c| c.is_ascii_alphabetic())
}

/// How a run ended in a word (`0`, `3`, `signal`, `timeout`, `not-known`, `output-cap`) and the last 200 characters of its error output.
fn describe_run(output: &Output) -> (String, String) {
    let how = match &output.outcome {
        Outcome::Exited(s) => s
            .code()
            .map_or_else(|| "signal".to_string(), |c| c.to_string()),
        Outcome::TimedOut if output.not_known.is_some() => "not-known".into(),
        Outcome::TimedOut => "timeout".into(),
        Outcome::OutputCap => "output-cap".into(),
    };
    let stderr = String::from_utf8_lossy(&output.stderr);
    let scrubbed = scrub_paths(stderr.trim());
    let tail: String = scrubbed
        .chars()
        .rev()
        .take(200)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    (how, tail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testchild::{Mode, child, lines};

    /// Gives each of these in turn, then the end.
    struct Reads(Vec<std::io::Result<&'static [u8]>>);

    impl Read for Reads {
        fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
            if self.0.is_empty() {
                return Ok(0);
            }
            let bytes = self.0.remove(0)?;
            into[..bytes.len()].copy_from_slice(bytes);
            Ok(bytes.len())
        }
    }

    /// What was read of a program whose output gives `reads`, and whether some of it is missing.
    fn drained(reads: Vec<std::io::Result<&'static [u8]>>) -> (Vec<u8>, bool) {
        let (tx, rx) = mpsc::channel();
        let kept = drain(Reads(reads), 100, false, tx);
        let over = rx.recv_timeout(paddock_testkit::HANG_GUARD);
        assert!(matches!(over, Ok(Event::Drained)));
        let kept = kept.lock().unwrap();
        (kept.bytes.clone(), kept.missing.is_some())
    }

    #[test]
    fn output_that_cannot_be_read_to_its_end_is_not_whole() {
        let broken = || Err(std::io::Error::other("the disk is gone"));
        assert_eq!(
            drained(vec![Ok(b"one"), Ok(b"two")]),
            (b"onetwo".to_vec(), false)
        );
        assert_eq!(
            drained(vec![Ok(b"one"), broken(), Ok(b"two")]),
            (b"one".to_vec(), true)
        );
        // A signal in between is no end.
        let signal = || Err(std::io::ErrorKind::Interrupted.into());
        assert_eq!(
            drained(vec![Ok(b"one"), signal(), signal(), Ok(b"two")]),
            (b"onetwo".to_vec(), false)
        );
    }

    fn limits() -> Limits {
        Limits::new(Duration::from_secs(120))
    }

    /// The gate of a test that starts its timer after the child's first work (`run_bounded_noting`'s callback returns first): waits for
    /// the ready file, and with `program_ends` also for the child to have ended. A child that ended without the file, or never got there,
    /// is ended with its tree before the failure is reported, so no process is left behind.
    fn ready_gate(ready: &std::path::Path, id: Option<crate::ProcessId>, program_ends: bool) {
        let ended = || id.is_some_and(ended_unreaped);
        let seen = paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || {
            ready.try_exists().unwrap() || ended()
        });
        let ok = seen
            && ready.try_exists().unwrap()
            && (!program_ends
                || paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, ended));
        if !ok {
            if let Some(id) = id {
                kill_tree(id);
            }
            panic!(
                "the child did not do its first work (ready file {ready:?}, ended: {})",
                ended()
            );
        }
    }

    /// Whether the child has ended while the run's waiter has not reaped it yet (it is called from `on_start`, before the waiter exists):
    /// a zombie on Unix (`sys::is_ended`: macOS `p_stat`, Linux `/proc`; the unreaped pid cannot be handed on), the signaled handle on
    /// Windows. One look; a caller polls it with the hang guard.
    fn ended_unreaped(id: crate::ProcessId) -> bool {
        // conformance: pid-liveness — the child of this test, not yet reaped: its pid cannot have been handed on
        crate::sys::is_ended(id.pid()) == Some(true)
            || crate::statewait::wait_exited(id, Duration::ZERO)
    }

    /// A program that ended before the limit but whose status the run's waiter had not read when the limit ran out ended on its own: the
    /// verdict is its own exit, never a timeout (the waiter starts after `on_start`, so under load the limit can win that race). The
    /// callback returns only after the child is a zombie, and the limit is zero, so the limit always fires first.
    #[test]
    fn a_program_that_ended_before_the_limit_is_exited_even_when_the_waiter_had_not_read_it() {
        for _ in 0..20 {
            let o = run_bounded_noting(
                child(Mode::Exit3),
                // clock: expires — a zero limit: the program has already ended when it is read, whatever the waiter's timing
                Limits::new(Duration::ZERO),
                &|id| {
                    let id = id.expect("the child's identity is readable");
                    assert!(
                        paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || {
                            ended_unreaped(id)
                        }),
                        "the child ended"
                    );
                },
            )
            .unwrap();
            assert!(
                matches!(o.outcome, Outcome::Exited(s) if s.code() == Some(3)),
                "a program that had ended is Exited with its own status: {:?}",
                o.outcome
            );
        }
    }

    /// The waiter thread reads the status of a program that had already ended, but is held back past the pipes' grace: the status is
    /// certain to come, so the run waits for it and reports `Exited`, never "the process status was lost".
    #[test]
    fn an_ended_program_whose_waiter_is_held_past_the_grace_is_still_exited() {
        let o = run_bounded_inner(
            child(Mode::Exit3),
            // clock: expires — a zero limit: the program has already ended when it is read, whatever the waiter's timing
            Limits::new(Duration::ZERO),
            None,
            &|id| {
                let id = id.expect("the child's identity is readable");
                assert!(
                    paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || {
                        ended_unreaped(id)
                    }),
                    "the child ended"
                );
            },
            Seams {
                // clock: data — a seam length, not a verdict: the waiter is held back and the grace is nil, so the grace always runs out first
                waiter_delay: Some(Duration::from_millis(300)),
                pipe_grace: Duration::ZERO,
                ..Seams::default()
            },
        )
        .unwrap();
        assert!(
            matches!(o.outcome, Outcome::Exited(s) if s.code() == Some(3)),
            "{:?}",
            o.outcome
        );
    }

    /// Decision 699: with a stall check a silent, idle program is ended long before its guard, and one that keeps writing is never
    /// ended by the stall check, only by the guard. Lower bounds only: a busy machine makes neither fail (ER-12).
    #[test]
    fn a_stall_check_ends_a_silent_idle_program_and_spares_a_writing_one() {
        let guard = Duration::from_secs(100);
        let t = Instant::now();
        let o = run_bounded(
            child(Mode::Sleep),
            Limits::new(guard).stall(Duration::from_secs(1)),
        )
        .unwrap();
        assert_eq!(o.outcome, Outcome::TimedOut, "{o:?}");
        assert!(
            t.elapsed() < guard,
            "the stall check, not the guard, ended it: {:?}",
            t.elapsed()
        );
        not_whole(&o);
        let guard = Duration::from_secs(4);
        let t = Instant::now();
        let o = run_bounded(
            child(Mode::Endless),
            Limits::new(guard)
                .stall(Duration::from_secs(1))
                .max_output(1 << 10),
        )
        .unwrap();
        assert_eq!(o.outcome, Outcome::TimedOut, "{o:?}");
        assert!(
            t.elapsed() >= guard,
            "a writing program runs to the guard: {:?}",
            t.elapsed()
        );
    }

    /// Measurement 1908: the two tests of run 13712 as they are, with a program that is held up before its first work for `ms`.
    fn m1908(ms: u64) -> (bool, bool, String) {
        let held = |mut c: Command| {
            c.env(crate::testchild::HELD, ms.to_string());
            c
        };
        let t = Instant::now();
        let writes = run_bounded(
            held(child(Mode::Endless)),
            Limits::new(Duration::from_secs(4))
                .stall(Duration::from_secs(1))
                .max_output(1 << 10),
        )
        .unwrap();
        let ran = t.elapsed();
        let dir = tempfile::tempdir().unwrap();
        let mut leaves = crate::testchild::with_ready_file(Mode::Leave, &dir.path().join("ready"));
        leaves.env(crate::testchild::LIVES, "50");
        let left = run_bounded(
            held(leaves),
            Limits::new(Duration::MAX).stall(Duration::from_secs(1)),
        )
        .unwrap();
        let said = format!(
            "held {ms} ms: writer {:?} after {ran:?}; leaver {:?}",
            writes.outcome, left.outcome
        );
        println!("m1908 {said}");
        (ran >= Duration::from_secs(4), left.success(), said)
    }

    #[test]
    fn m1908_control_without_a_hold() {
        let (writer, leaver, said) = m1908(0);
        assert!(writer && leaver, "{said}");
    }

    #[test]
    fn m1908_a_program_held_up_for_3_s_as_the_tests_are_today() {
        let (writer, leaver, said) = m1908(3000);
        assert!(writer && leaver, "{said}");
    }

    /// The proposed form: bytes are the only sign of life, and the clock of the watch goes on only when the program has printed.
    fn m1908_new_writer(ms: u64, count_bytes: bool) -> u64 {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
        static SEEN: AtomicU64 = AtomicU64::new(0);
        static TIME: AtomicU64 = AtomicU64::new(0);
        static COUNT: AtomicBool = AtomicBool::new(true);
        SEEN.store(0, SeqCst);
        TIME.store(0, SeqCst);
        COUNT.store(count_bytes, SeqCst);
        let seams = Seams {
            look: |_| Some(crate::Progress::from(7)),
            time: |_, seen| {
                if SEEN.swap(seen, SeqCst) != seen {
                    TIME.fetch_add(100, SeqCst);
                }
                Duration::from_millis(TIME.load(SeqCst))
            },
            bytes: |seen| if COUNT.load(SeqCst) { seen } else { 0 },
            ..Seams::default()
        };
        let mut writes = child(Mode::Endless);
        writes.env(crate::testchild::HELD, ms.to_string());
        let limits = Limits::new(Duration::from_secs(4)).stall(Duration::from_secs(1));
        let o =
            run_bounded_inner(writes, limits.max_output(1 << 10), None, &|_| {}, seams).unwrap();
        assert_eq!(o.outcome, Outcome::TimedOut);
        TIME.load(SeqCst)
    }

    #[test]
    fn m1908_the_new_forms_do_not_mind_the_hold() {
        for ms in [0, 3000] {
            let at = m1908_new_writer(ms, true);
            println!("m1908 new writer, held {ms} ms: ended at {at} ms of its own clock");
            assert!(at >= 4000, "{ms}: {at}");
        }
        let at = m1908_new_writer(0, false);
        println!("m1908 new writer, its bytes not counted: ended at {at} ms");
        assert!(
            at < 4000,
            "the control: without the bytes it is ended early, {at}"
        );
        for ms in [0, 3000] {
            let dir = tempfile::tempdir().unwrap();
            let ready = dir.path().join("ready");
            let mut leaves = crate::testchild::with_ready_file(Mode::Leave, &ready);
            leaves.env(crate::testchild::HELD, ms.to_string());
            let o = run_bounded_noting(
                leaves,
                Limits::new(Duration::MAX).stall(Duration::from_secs(1)),
                &|id| ready_gate(&ready, id, true),
            )
            .unwrap();
            assert!(o.success(), "{ms}: {o:?}");
            let why = o.stdout().text().unwrap_err().to_string();
            assert!(why.contains("a program that it left behind"), "{why}");
        }
    }

    /// Without a time limit: a helper that a program left behind holds the output, silent or printing again and again, and the tree of an
    /// ended program can't be read.
    #[test]
    fn a_run_without_a_time_limit_ends_when_a_helper_goes_on_holding_the_output() {
        for prints in [false, true] {
            ends_with_a_helper_that_holds_the_output(prints);
        }
    }

    fn ends_with_a_helper_that_holds_the_output(prints: bool) {
        let dir = tempfile::tempdir().unwrap();
        let ready = dir.path().join("ready");
        let mut leaves = crate::testchild::with_ready_file(Mode::Leave, &ready);
        leaves.env(crate::testchild::LIVES, "50");
        if prints {
            leaves.env(crate::testchild::PRINTS, "1");
        }
        let o = run_bounded(
            leaves,
            Limits::new(Duration::MAX).stall(Duration::from_secs(1)),
        )
        .unwrap();
        assert!(o.success(), "the program itself ended well: {o:?}");
        assert!(
            !crate::testchild::lived_marker(&ready).try_exists().unwrap(),
            "the run waited until the helper ended by itself"
        );
        let why = o.stdout().text().unwrap_err().to_string();
        assert!(why.contains("a program that it left behind"), "{why}");
    }

    /// Without a time limit: a program that nobody can look at. It is ended, and that says nothing about how far it was.
    #[test]
    fn a_run_without_a_time_limit_ends_when_nobody_can_look_at_the_program() {
        let dir = tempfile::tempdir().unwrap();
        let ready = dir.path().join("ready");
        let mut sleeps = crate::testchild::with_ready_file(Mode::Sleep, &ready);
        sleeps.env(crate::testchild::LIVES, "50");
        let seams = Seams {
            look: |_| None,
            ..Seams::default()
        };
        let limits = Limits::new(Duration::MAX).stall(Duration::from_secs(1));
        let o = run_bounded_inner(sleeps, limits, None, &|_| {}, seams).unwrap();
        assert!(
            !crate::testchild::lived_marker(&ready).try_exists().unwrap(),
            "the run waited until the program ended by itself"
        );
        assert_eq!(o.outcome, Outcome::TimedOut);
        let why = o.not_known().expect("nobody saw whether it had stopped");
        assert!(why.contains("nobody could look at it"), "{why}");
        for words in [
            o.stdout().text().unwrap_err().to_string(),
            o.stderr().last_words(),
        ] {
            assert!(
                words.contains("not known") && words.contains(why),
                "{words}"
            );
        }
    }

    /// The last end: a program that uses a little processor time at every look and shows nothing else.
    #[test]
    fn a_run_without_a_time_limit_ends_when_its_program_only_asks_again_and_again() {
        static USED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = tempfile::tempdir().unwrap();
        let ready = dir.path().join("ready");
        let mut sleeps = crate::testchild::with_ready_file(Mode::Sleep, &ready);
        sleeps.env(crate::testchild::LIVES, "50");
        let seams = Seams {
            look: |_| {
                let used = USED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Some(crate::Progress::from(used))
            },
            silent: Duration::from_secs(2),
            ..Seams::default()
        };
        let mut limits = Limits::hang_guarded();
        limits.stall = Some(Duration::from_secs(1));
        let o = run_bounded_inner(sleeps, limits, None, &|_| {}, seams).unwrap();
        assert!(
            !crate::testchild::lived_marker(&ready).try_exists().unwrap(),
            "the run waited until the program ended by itself"
        );
        assert_eq!(o.outcome, Outcome::TimedOut);
        let why = o.not_known().expect("nobody knows what it did");
        assert!(why.contains("read and wrote nothing"), "{why}");
        assert_eq!(describe_run(&o).0, "not-known");
    }

    /// A program without a readable start time can't be ended, so nobody says that it was, or to start it again.
    #[test]
    fn a_program_that_nobody_can_end_is_not_said_to_have_been_ended() {
        let mut sleeps = child(Mode::Sleep);
        sleeps.env(crate::testchild::LIVES, "5");
        let seams = Seams {
            root: |_| None,
            ..Seams::default()
        };
        let limits = Limits::new(Duration::MAX).stall(Duration::from_secs(1));
        let o = run_bounded_inner(sleeps, limits, None, &|_| {}, seams).unwrap();
        assert_eq!(o.outcome, Outcome::TimedOut);
        let why = o.not_known().unwrap();
        let text = o.stdout().text().unwrap_err().to_string();
        for words in [why, &text] {
            assert!(
                words.contains("could not be ended") && !words.contains("ry again"),
                "{words}"
            );
        }
    }

    /// A hang is known, and so is a time limit; a program that ended by itself has nothing that isn't.
    #[test]
    fn only_an_end_that_nobody_could_judge_is_not_known() {
        for (why, known) in [
            (Why::Limit, true),
            (Why::Hung(STALL), true),
            (Why::Spins(SPIN), true),
            (Why::Held(STALL), true),
            (Why::Unseen(STALL), false),
            (Why::Silent(SILENT), false),
        ] {
            assert_eq!(log_end("tool", why).is_none(), known, "{why:?}");
        }
        let said = log_end("tool", Why::Silent(SILENT)).unwrap();
        assert!(said.contains("for 60 minutes"), "{said}");
        // clock: expires — a program that never ends by itself while the test runs
        let limits = Limits::new(Duration::from_millis(300));
        let o = run_bounded(child(Mode::Sleep), limits).unwrap();
        assert_eq!((o.outcome, o.not_known()), (Outcome::TimedOut, None));
    }

    /// The input reaches the child in one start, and a child that never reads a large input still ends the run.
    #[test]
    fn a_run_with_input_hands_it_to_the_child_and_a_child_that_ignores_it_does_not_block() {
        let o = run_bounded_with_input(
            child(Mode::Answer),
            b"one\ntwo two\nexit\n".to_vec(),
            limits(),
        )
        .unwrap();
        assert!(o.success(), "{o:?}");
        let text = o.stdout().text().unwrap();
        assert_eq!(lines(&text), ["len 3", "len 7"], "{text:?}");
        let o = run_bounded_with_input(child(Mode::Exit3), vec![b'x'; 8 * 1024 * 1024], limits())
            .unwrap();
        assert!(
            matches!(o.outcome, Outcome::Exited(s) if s.code() == Some(3)),
            "{o:?}"
        );
        let e = run_bounded_with_input(child(Mode::Exit3), vec![0; MAX_INPUT + 1], limits())
            .unwrap_err();
        assert!(e.to_string().contains("over the"), "{e}");
    }

    #[test]
    fn a_run_tells_its_caller_who_it_started_while_the_program_runs() {
        // The caller may give up on the run and end the tree itself: it is told the identity of the program once, at its start, while
        // the program still runs (a callback after the program ended could not end anything).
        let told = Mutex::new(Vec::new());
        let o = run_bounded_noting(
            child(Mode::Sleep),
            Limits::new(Duration::from_millis(300)),
            &|id| {
                told.lock()
                    .unwrap()
                    .push(id.map(|id| (id, id.confirmed_running())));
            },
        )
        .unwrap();
        assert_eq!(o.outcome, Outcome::TimedOut);
        let told = told.into_inner().unwrap();
        assert_eq!(told.len(), 1, "told once: {told:?}");
        let (id, running) = told[0].expect("the start time of a child of this test is readable");
        assert!(running, "the program ran when the caller was told: {id:?}");
        // The run returns when the pipes closed and the status arrived; Windows still lists an ended process while any handle to it is
        // open (the run's own `Child` is dropped as it returns, or later by its waiter thread), so "gone" is awaited on the signal Windows
        // documents, the process handle (WaitForSingleObject), with a hang guard: never read once, right after the return.
        assert!(
            crate::statewait::wait_exited(id, paddock_testkit::HANG_GUARD),
            "the timed-out program is gone: {id:?}"
        );
    }

    #[test]
    fn a_run_with_input_tells_its_caller_who_it_started_before_the_limit_runs() {
        // The same hand-over as `run_bounded_noting`, for a run with input; the caller is told once, while the program runs.
        let told = Mutex::new(Vec::new());
        let o = run_bounded_with_input_noting(
            child(Mode::Sleep),
            b"x".to_vec(),
            Limits::new(Duration::from_millis(300)),
            &|id| {
                told.lock()
                    .unwrap()
                    .push(id.map(|id| (id, id.confirmed_running())));
            },
        )
        .unwrap();
        assert_eq!(o.outcome, Outcome::TimedOut);
        let told = told.into_inner().unwrap();
        assert_eq!(told.len(), 1, "told once: {told:?}");
        let (id, running) = told[0].expect("the start time of a child of this test is readable");
        assert!(running, "the program ran when the caller was told: {id:?}");
        assert!(
            crate::statewait::wait_exited(id, paddock_testkit::HANG_GUARD),
            "the timed-out program is gone: {id:?}"
        );
    }

    #[test]
    fn a_lowered_run_ends_like_any_other() {
        let o = run_bounded(child(Mode::Exit3), limits().lowered()).unwrap();
        assert!(matches!(o.outcome, Outcome::Exited(s) if s.code() == Some(3)));
    }

    #[test]
    fn a_run_is_described_by_its_exit_and_the_tail_of_its_error_output() {
        let o = run_bounded(child(Mode::Exit3), limits()).unwrap();
        let (how, tail) = describe_run(&o);
        assert_eq!(how, "3");
        assert!(tail.chars().count() <= 200);
        let long = Output::fake(Outcome::TimedOut, "", &"e".repeat(1000));
        let (how, tail) = describe_run(&long);
        assert_eq!((how.as_str(), tail.chars().count()), ("timeout", 200));
    }

    #[test]
    fn paths_in_the_error_output_never_reach_the_log() {
        // Paths with spaces (the three the review found leaking), Windows, quoted, and a bare file name.
        for (input, forbidden) in [
            (
                "cannot read /Users/sam/My Secret Plans/tax return.pdf",
                ["Secret", "tax", "return", "sam"],
            ),
            (
                "cannot read C:\\Users\\Bob Smith\\My Docs\\plan.docx: denied",
                ["Bob", "Smith", "Docs", "plan"],
            ),
            (
                "open \"/home/a b/c d.txt\" failed",
                ["a b", "c d", "home", ".txt"],
            ),
            (
                "error reading tax-return.pdf",
                ["tax", "return", "pdf", "tax-return"],
            ),
        ] {
            let out = scrub_paths(input);
            for word in forbidden {
                assert!(
                    !out.contains(word),
                    "{word} survived in {out:?} (from {input:?})"
                );
            }
        }
        // The cause stays readable.
        assert!(
            scrub_paths("smartctl: cannot read /dev/disk0").starts_with("smartctl: cannot read")
        );
        assert_eq!(
            scrub_paths("exit 3\nsecond /x/y line"),
            "exit 3\nsecond <path>"
        );
        let o = Output::fake(Outcome::TimedOut, "", "failed on /Users/sam/My Secret.doc");
        let (_, tail) = describe_run(&o);
        assert!(
            !tail.contains("sam") && !tail.contains("Secret") && tail.contains("<path>"),
            "{tail}"
        );
    }

    #[test]
    fn a_word_with_a_separator_starts_the_cut_whatever_surrounds_it() {
        // The six the final review found passing through, and what must be left of them.
        for (input, want) in [
            (
                "rm: cannot remove \u{2018}/home/sam/My Plans/x\u{2019}: Permission denied",
                "rm: cannot remove <path>: Permission denied",
            ),
            ("cannot open `/Users/sam/secret'", "cannot open <path>"),
            ("cannot read Documents/taxes/plan", "cannot read <path>"),
            ("open ../../Users/sam/notes failed", "open <path>"),
            ("files a,/Users/sam/x failed", "files <path>"),
            ("%USERPROFILE%\\Docs\\plan failed", "<path>"),
        ] {
            let out = scrub_paths(input);
            assert_eq!(out, want, "from {input:?}");
            for word in ["sam", "taxes", "Plans", "secret", "notes", "Docs", "plan"] {
                assert!(
                    !out.contains(word) || want.contains(word),
                    "{word} survived in {out:?}"
                );
            }
        }
    }

    #[test]
    fn the_errno_phrase_after_a_path_is_kept_and_nothing_else_is() {
        assert_eq!(
            scrub_paths("smartctl: /dev/disk0: Operation not permitted"),
            "smartctl: <path>: Operation not permitted"
        );
        assert_eq!(
            scrub_paths("open /x/y: No such file or directory"),
            "open <path>: No such file or directory"
        );
        // Free text after the path is not a phrase from the list: it goes with the path.
        assert_eq!(scrub_paths("open /x/y: sam's secret plans"), "open <path>");
        assert_eq!(
            scrub_paths("open /x/y: Permission denied for sam"),
            "open <path>"
        );
    }

    #[test]
    fn the_same_failure_of_the_same_program_is_told_once() {
        assert!(first_failure("tool-a-for-the-test", "3"));
        assert!(
            !first_failure("tool-a-for-the-test", "3"),
            "the repeat is not a warning"
        );
        assert!(
            first_failure("tool-a-for-the-test", "4"),
            "another exit is new"
        );
        assert!(
            first_failure("tool-b-for-the-test", "3"),
            "another program is new"
        );
    }

    /// After a good end a part is no answer; after a bad one it is shown, and says that it is a part.
    #[test]
    fn a_part_of_what_a_program_printed_is_no_answer_after_a_good_end() {
        let ran = |code| Output::fake(Outcome::fake_exit(code), "a\n", "");
        for code in [0, 3] {
            assert_eq!(ran(code).printed().as_deref(), Ok("a\n"));
            let other = ran(code).cut_stderr().printed();
            assert_eq!(
                other.as_deref(),
                Ok("a\n"),
                "nobody asked for the error output"
            );
        }
        assert!(ran(0).cut_stdout().printed().is_err());
        assert!(ran(0).held().printed().is_err());
        assert!(
            ran(3)
                .cut_stdout()
                .printed()
                .unwrap()
                .contains("not all of it")
        );
    }

    #[test]
    fn output_and_status_are_returned() {
        let o = run_bounded(child(Mode::Exit3), limits()).unwrap();
        assert!(!o.success());
        assert!(matches!(o.outcome, Outcome::Exited(s) if s.code() == Some(3)));
        assert_eq!(lines(&o.stdout().text().unwrap()), ["bye"]);
        assert!(o.stderr().text().unwrap().len() < 1024 * 1024);
    }

    #[test]
    fn a_missing_program_is_reported_by_name_not_by_arguments() {
        let mut c = crate::command("/nonexistent/dir/paddock-no-such-program");
        c.arg("--secret-argument");
        let e = run_bounded(c, limits()).unwrap_err();
        assert!(matches!(e, RunError::NotFound(_)), "{e}");
        let m = e.to_string();
        assert!(
            m.contains("paddock-no-such-program")
                && !m.contains("secret-argument")
                && !m.contains("/nonexistent"),
            "{m}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_may_not_run_is_reported() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("not-executable");
        std::fs::write(&p, "a file without the execute bit\n").unwrap();
        let e = run_bounded(crate::command(&p), limits()).unwrap_err();
        assert!(matches!(e, RunError::PermissionDenied(_)), "{e}");
        assert!(e.to_string().contains("Not allowed to run not-executable"));
    }

    #[test]
    fn the_other_errors_have_messages_and_sources() {
        let io = || std::io::Error::other("boom");
        let spawn = RunError::Spawn("tool".into(), io());
        assert!(
            spawn
                .to_string()
                .contains("tool could not be started: boom")
        );
        assert!(std::error::Error::source(&spawn).is_some());
        let wait = RunError::Wait("tool".into(), io());
        assert!(wait.to_string().contains("Waiting for tool failed"));
        assert!(std::error::Error::source(&wait).is_some());
        assert!(std::error::Error::source(&RunError::NotFound("t".into())).is_none());
    }

    #[test]
    fn a_hung_program_and_its_grandchild_are_ended_at_the_timeout() {
        // The timer starts after the child has told its grandchild's pid (the callback returns first), so a slow start of this whole test
        // binary cannot end the run before there is a pid to look for. The child never ends by itself; only the timeout does.
        let dir = tempfile::tempdir().unwrap();
        let ready = dir.path().join("ready");
        let o = run_bounded_noting(
            crate::testchild::with_ready_file(Mode::Tree, &ready),
            // clock: expires — a program that never ends; the test asserts nothing of ours before the expiry
            Limits::new(Duration::from_millis(300)),
            &|id| ready_gate(&ready, id, false),
        )
        .unwrap();
        assert_eq!(o.outcome, Outcome::TimedOut);
        let helper = crate::testchild::told_in(&o.stdout().shown())
            .expect("the child told its grandchild's pid before the timeout");
        // The pipes reach EOF, and the run returns, a moment before the killed grandchild stops showing as running (Windows
        // ends a process asynchronously): wait on that state with a deadline, as the other tree tests do.
        assert!(
            crate::testchild::is_gone(helper),
            "the grandchild survived the timeout"
        );
    }

    #[test]
    fn an_endless_writer_is_held_to_the_cap_and_ended_when_asked() {
        let o = run_bounded(
            child(Mode::Endless),
            limits().max_output(10_000).stop_on_cap(),
        )
        .unwrap();
        assert_eq!(o.outcome, Outcome::OutputCap);
        not_whole(&o);
        assert_eq!(o.stdout.len(), 10_000);
    }

    #[test]
    fn an_endless_writer_without_stop_on_cap_is_cut_until_the_timeout() {
        // The timeout ends a child that has already written: the callback runs before the run's timer starts, and returns only
        // once the child (a re-run of this whole test binary, slow to start on a loaded Windows runner) has put output in the pipe.
        let dir = tempfile::tempdir().unwrap();
        let ready = dir.path().join("ready");
        let o = run_bounded_noting(
            crate::testchild::endless_with_ready_file(&ready),
            // clock: expires — a writer that never stops; it has written (the ready file) before the timer starts
            Limits::new(Duration::from_millis(800)).max_output(1000),
            &|_| {
                paddock_testkit::wait_until_within(
                    "the endless writer's first output",
                    paddock_testkit::HANG_GUARD,
                    || ready.try_exists().unwrap(),
                );
            },
        )
        .unwrap();
        assert_eq!(o.outcome, Outcome::TimedOut);
        assert!(o.stdout().bytes().is_err());
        assert_eq!(o.stdout.len(), 1000, "never more than the cap is kept");
    }

    /// A waiter thread that is gone without a status is an error of the run, never a program that ended.
    #[test]
    fn a_run_whose_waiter_is_lost_is_an_error() {
        let seams = Seams {
            waiter_delay: None,
            ..Seams::default()
        };
        let e = run_bounded_inner(child(Mode::Exit3), limits(), None, &|_| {}, seams).unwrap_err();
        assert!(matches!(e, RunError::Wait(..)), "{e}");
    }

    /// While a helper holds the pipes of a program that has ended, the limit can still end that program's tree. So its number has to stay its
    /// own until the run returns. That a number is given out again can't be forced; what is looked at is that it still names the program.
    #[cfg(windows)]
    #[test]
    fn an_ended_program_keeps_its_number_while_the_run_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let ready = dir.path().join("ready");
        let mut leaves = crate::testchild::with_ready_file(Mode::Leave, &ready);
        leaves.env(crate::testchild::LIVES, "50");
        let (tx, rx) = mpsc::channel();
        std::thread::scope(|s| {
            let run = s.spawn(move || {
                run_bounded_noting(leaves, limits(), &|id| {
                    ready_gate(&ready, id, true);
                    let id = id.unwrap();
                    tx.send((id, crate::descendants_of(id).unwrap())).unwrap();
                })
            });
            let (id, below) = rx.recv_timeout(paddock_testkit::HANG_GUARD).unwrap();
            // The run can't have returned: the helper holds the pipes, and the limit is far off.
            // conformance: expiry-under-test — the number must not be lost in it; without the kept `Child` it is within a moment
            let lost = paddock_testkit::poll_until_within(Duration::from_secs(2), || {
                ProcessId::of(id.pid()) != Some(id)
            });
            for helper in &below {
                crate::end(*helper);
            }
            let o = run.join().unwrap().unwrap();
            assert!(o.success(), "{:?}", o.outcome);
            assert!(!below.is_empty(), "the helper was not found");
            assert!(
                !lost,
                "the number of {id} was given back while the run went on"
            );
        });
    }

    // Windows has no process group to reach a helper whose parent already exited (no job object yet).
    #[cfg(unix)]
    #[test]
    fn a_helper_left_holding_the_pipes_does_not_hang_the_run() {
        // The subject is the run returning, with the program's own `Exited` outcome, when the limit ends a helper that holds the pipes after
        // the program is gone. The limit must run out (the helper never lets go), so it is a real expiry; but the program's own exit must
        // come first, so the callback returns only after the program has ended (the timer starts then) and a slow runner cannot turn
        // "the program exited" into a timeout. (Reading a normal exit after a timeout kill as `Exited` is the product side of this: P2.)
        let dir = tempfile::tempdir().unwrap();
        let ready = dir.path().join("ready");
        let o = run_bounded_noting(
            crate::testchild::with_ready_file(Mode::Leave, &ready),
            // clock: expires — a helper that holds the pipes and never lets go; the program has already exited when the timer starts
            Limits::new(Duration::from_millis(800)),
            &|id| ready_gate(&ready, id, true),
        )
        .unwrap();
        assert!(
            o.success(),
            "the program itself exited cleanly: {:?}",
            o.outcome
        );
        let helper = crate::testchild::told_in(&o.stdout().shown()).unwrap();
        // The pipes reach EOF a moment before the killed helper shows as a zombie: wait for that state (a deadline, not a sleep).
        assert!(
            crate::testchild::is_gone(helper),
            "the helper that held the pipes was ended with the tree"
        );
        // The limit really ended the helper (after it is gone: one that ran out its lifetime, nothing ended it, writes this file first).
        assert!(
            !crate::testchild::lived_marker(&ready).try_exists().unwrap(),
            "the helper ran to the end of its lifetime: the limit never ended it"
        );
    }

    /// A table of runs: whether each stream comes as a text, and the reason when it doesn't. The exit status is told in every one.
    #[cfg(unix)]
    #[test]
    fn each_stream_says_for_itself_whether_it_is_whole() {
        let sh = |script: &str, limits: Limits| {
            let mut cmd = crate::command("/bin/sh");
            cmd.args(["-c", script]);
            run_bounded(cmd, limits).unwrap()
        };
        let long = limits().max_output(4);
        // clock: expires — a helper that holds a stream for 30 s, longer than the limit
        let short = Limits::new(Duration::from_secs(2));
        let (over, held) = (Some("more than 4 bytes"), Some("left behind"));
        let stopped = Some("ended before it was done");
        // The script, its limits, how it ended, then for each stream what is there and why it isn't known to be whole.
        type Stream = (&'static str, Option<&'static str>);
        let table: [(&str, Limits, bool, Stream, Stream); 11] = [
            (
                "printf out; printf err >&2",
                limits(),
                true,
                ("out", None),
                ("err", None),
            ),
            ("", limits(), true, ("", None), ("", None)),
            (
                "printf outer; printf err >&2",
                long,
                true,
                ("oute", over),
                ("err", None),
            ),
            (
                "printf out; printf error >&2",
                long,
                true,
                ("out", None),
                ("erro", over),
            ),
            (
                "printf outer; printf error >&2; exit 3",
                long,
                false,
                ("oute", over),
                ("erro", over),
            ),
            // Ended by a signal, whoever sent it, with its streams open and with both closed before.
            (
                "printf half; printf er >&2; kill -9 $$",
                limits(),
                false,
                ("half", stopped),
                ("er", stopped),
            ),
            (
                "printf half; exec >&- 2>&-; kill -9 $$",
                limits(),
                false,
                ("half", stopped),
                ("", stopped),
            ),
            // Exactly the limit is not over it.
            ("printf 1234", long, true, ("1234", None), ("", None)),
            // A helper is left behind: with both streams, with the standard output alone, and with none of them.
            (
                "printf out; sleep 30 & exit 0",
                short,
                true,
                ("out", held),
                ("", held),
            ),
            (
                "printf out; sleep 30 2>/dev/null & exit 0",
                short,
                true,
                ("out", held),
                ("", None),
            ),
            (
                "printf out; sleep 30 >/dev/null 2>&1 & exit 0",
                short,
                true,
                ("out", None),
                ("", None),
            ),
        ];
        for (script, limits, success, stdout, stderr) in table {
            let o = sh(script, limits);
            assert_eq!(o.success(), success, "{script}: {o:?}");
            for (printed, (text, cut)) in [(o.stdout(), stdout), (o.stderr(), stderr)] {
                assert!(printed.shown().starts_with(text), "{script}: {o:?}");
                match cut {
                    None => {
                        assert_eq!(printed.text().unwrap(), text, "{script}");
                        assert_eq!(printed.bytes().unwrap(), text.as_bytes(), "{script}");
                        assert_eq!(printed.shown(), text, "{script}");
                    }
                    Some(why) => {
                        let e = printed.text().unwrap_err();
                        assert_eq!(printed.bytes().unwrap_err(), e, "{script}");
                        assert!(e.to_string().contains(why), "{script}: {e}");
                        assert!(e.to_string().contains("sh "), "{script}: {e}");
                        let shown = printed.shown();
                        assert!(shown.contains("not all of it"), "{script}: {shown}");
                    }
                }
            }
        }
    }

    #[test]
    fn an_answer_that_marks_its_end_is_whole_whatever_is_missing_behind_it() {
        let run = |text| Output::fake(Outcome::TimedOut, text, "");
        let cut = |text| run(text).cut_stdout();
        let up_to = |o: Output| o.stdout().up_to("END");
        assert_eq!(up_to(run("a END b END")), Ok(Some("a END".into())));
        assert_eq!(up_to(cut("a END b EN")), Ok(Some("a END".into())));
        assert_eq!(up_to(run("a EN")), Ok(None));
        assert!(up_to(cut("a EN")).is_err());
        assert!(up_to(cut("")).is_err());
    }

    /// Windows ends a program with exit code 1, so only the caller that ended it knows. A reason that is known already stays.
    #[test]
    fn a_program_that_the_caller_ended_has_no_whole_text_whatever_its_exit_code() {
        let o = Output::fake(Outcome::fake_exit(1), "half", "er")
            .cut_stderr()
            .ended_by_the_caller("tool");
        let why = |printed: Printed| printed.text().unwrap_err().to_string();
        assert!(why(o.stdout()).starts_with("tool was ended before it was done"));
        assert!(why(o.stderr()).contains("more than 4 bytes"));
    }

    /// Neither stream of a program that was ended is taken for whole.
    fn not_whole(o: &Output) {
        for printed in [o.stdout(), o.stderr()] {
            assert!(printed.text().is_err(), "{o:?}");
        }
    }

    /// The end of a program by its time limit is told as that, on every system.
    #[test]
    fn the_text_of_a_program_that_was_ended_is_not_whole() {
        let dir = tempfile::tempdir().unwrap();
        let ready = dir.path().join("ready");
        let o = run_bounded_noting(
            crate::testchild::with_ready_file(Mode::Tree, &ready),
            // clock: expires — a program that never ends; it has printed its line before the timer starts
            Limits::new(Duration::from_millis(300)),
            &|id| ready_gate(&ready, id, false),
        )
        .unwrap();
        assert_eq!(o.outcome, Outcome::TimedOut);
        not_whole(&o);
        let why = o.stdout().text().unwrap_err().to_string();
        assert!(why.contains("ended before it was done"), "{why}");
        assert!(o.stdout().shown().contains("pid "), "{o:?}");
        let (shown, words) = (o.stdout().shown(), o.stdout().last_words());
        assert!(shown.contains("not all of it") && !words.contains("not all of it"));
        assert!(words.contains("pid "), "{words}");
        let lost = o.cut_stdout().stdout().last_words();
        assert!(lost.contains("not all of it"), "{lost}");
    }

    #[test]
    fn a_text_that_is_not_known_to_be_whole_says_what_is_missing_and_what_to_do() {
        let says = |missing| {
            Cut {
                program: "git".into(),
                stream: "standard output",
                missing,
            }
            .to_string()
        };
        for (missing, reason) in [
            (Missing::Over(4096), "more than 4096 bytes"),
            (
                Missing::Unread("the disk is gone".into()),
                "the disk is gone",
            ),
            (Missing::Stopped, "ended before it was done"),
            (
                Missing::NotKnown(ended_blind("nobody could look at it for 5 minutes")),
                "not known: nobody could look at it",
            ),
            (Missing::Held, "a program that it left behind"),
        ] {
            let why = says(missing);
            for part in ["git", "standard output", reason] {
                assert!(why.contains(part), "{part}: {why}");
            }
            assert!(why.contains("ry again") || why.contains("Ask it"), "{why}");
        }
    }

    #[test]
    fn a_program_the_os_cannot_start_is_a_spawn_error() {
        // A name with a NUL byte can never be a program on any OS: neither "not found" nor "permission denied".
        let e = run_bounded(crate::command("paddock\0program"), limits()).unwrap_err();
        assert!(
            matches!(&e, RunError::Spawn(_, io) if io.kind() == std::io::ErrorKind::InvalidInput),
            "{e:?}"
        );
    }
}
