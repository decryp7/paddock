//! A whole `run`: the command with its output, limits, log and record; every phase timed and logged.

mod log;

use crate::capture::{self, RunLog};
use crate::exit;
use crate::launch::{self, By, NotRun, Own, Started, Step, Still, Target};
use crate::log::Field;
use crate::programs::{Span, Title};
use crate::room::{self, Admission, Asks};
use crate::running::RunMark;
use crate::safe::{Argv, Safe};
use crate::session::{Request, Session};
use crate::timefmt::clock_text;
#[cfg(any(not(unix), test))]
pub(crate) use log::CLEANER;
pub(crate) use log::LOCAL_CMD;
pub(crate) use log::clean_run_logs;
use log::{Passed, not_recorded, open_run_log, record, safe_tail};
use paddock_proc::{ProcessId, command, lower_priority};
use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

/// Options of one run.
#[derive(Debug, Clone, Copy, Default)]
pub struct RunOpts {
    /// Run the command at lower priority.
    pub low: bool,
    /// End the command with [`exit::RUN_LIMIT`] once it has run this long.
    pub run_max: Option<Duration>,
    /// End the command with [`exit::HUNG`] when it has written nothing and its process tree used no CPU and read or wrote no bytes for this long ([`crate::hang`]).
    pub stall: Option<Duration>,
    /// Give the command this many threads, where it takes a number ([`room::with_threads`]).
    pub threads: Option<u32>,
    /// Do not wait for room, nor anything below this step ([`crate::room`]).
    pub no_wait: bool,
}

/// A stop request (SIGINT/SIGTERM): the exit code to leave with, or None.
pub type Stop<'a> = &'a (dyn Fn() -> Option<i32> + Sync);

/// The variable `run` hands the command it runs: `<run id>:<pid>-<start>`, the run and the process that holds it. A `run` that inherits it
/// from a live one is a part of that step (`run -- ./dev gen check`).
pub const HELD_VAR: &str = "DEVKIT_RUN_HELD";
/// Its name in a run of an older tree, which wrote no start.
pub const HELD_BEFORE: &str = "THROTTLE_HELD";

/// The mark of a step of this process, for [`HELD_VAR`]. `None` where the system does not say when this process started: a mark without
/// that is not believed, so what the step starts is a step of its own.
pub(crate) fn mark(run_id: &str) -> Option<String> {
    let me = ProcessId::of(std::process::id())?;
    Some(format!("{run_id}:{}", Span::program(me).as_str()))
}

/// The step that the environment `get` says this process is a part of, whichever tree's run says so. `None` for a step of its own: no mark,
/// one that cannot be read, or one of a run that is gone, also when its pid belongs to another program by now (a mark left in a shell that
/// outlived its run; rule 53).
pub fn part_of(get: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let holder = |mark: &str| Some(mark.trim().rsplit_once(':')?.1.to_string());
    let ours = get(HELD_VAR).filter(|mark| {
        let id = holder(mark).and_then(|h| Span::read(&h)?.process());
        id.is_some_and(ProcessId::may_be_alive)
    });
    ours.or_else(|| {
        get(HELD_BEFORE).filter(|mark| {
            let pid = holder(mark).and_then(|h| h.parse().ok());
            // conformance: pid-liveness — an older tree's mark names no start; whoever has the pid counts as its run
            pid.is_some_and(|pid: u32| paddock_proc::presence(pid).may_be_alive())
        })
    })
}

/// A run that is a part of the step `outer` ([`HELD_VAR`]): the same limits and stop handling as a run of its own, and its exit code is
/// passed on.
pub fn run_nested(
    h: &Session,
    name: &Safe,
    args: &Argv,
    opts: RunOpts,
    stop: Stop<'_>,
    outer: &str,
) -> i32 {
    (h.say)(&format!(
        "{name} runs as a part of the step {outer} ({HELD_VAR})"
    ));
    h.log.info(
        "run.run",
        "nested run inside a step",
        &[
            ("Agent", Field::from(name)),
            ("HeldBy", Field::from(h.own(outer))),
            (
                "Command",
                Field::from(h.cfg.secrets.command(args).cut(MAX_CMD)),
            ),
        ],
    );
    let run_log = open_run_log(h, name, args);
    // To be part of a step says nothing about the wait: the step hands that on by itself, and one that needed none leaves it to what it starts.
    let room = Admission::of(Some(h), &asks(args, &opts), &|| stop().is_some());
    let ended = exec(h, Given::of(args), opts, stop, true, run_log.clone(), &room);
    let took = ended.took();
    close(h, name, args, &ended, took, run_log.as_ref());
    let code = ended.code();
    (h.say)(&format!(
        "{name} done rc={code} inside {outer}, ran {:.1} s",
        took.as_secs_f64()
    ));
    if code != 0 {
        h.log.event(
            crate::log::Level::Error,
            "run.run",
            h.own(&format!("the nested command failed: {}", ended.desc())),
            &[("ExitCode", Field::from(code))],
        );
    }
    code
}

/// Whether the environment `get` is one of a CI system (`CI` set and not 0/false).
pub fn ci(get: &dyn Fn(&str) -> Option<String>) -> bool {
    get("CI").is_some_and(|v| !v.is_empty() && v != "0" && v != "false")
}

/// The failure line: the tool's version and the OS, the exit code in hex (NTSTATUS-friendly), the cause and the next step.
pub fn failure_line(
    run_id: &str,
    log: Option<&std::path::Path>,
    code: i32,
    cause: &str,
    next: &str,
) -> String {
    let log = log.map_or(String::new(), |p| format!(", log {}", p.display()));
    format!(
        "run {} ({}) exit 0x{:08X}: {cause}. Next: {next}. (run {run_id}{log})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        code as u32
    )
}

/// A failure once: the one `::error::` annotation in CI, a plain line otherwise.
fn failure_words(ci: bool, line: &str) -> String {
    if ci {
        format!("::error::{line}")
    } else {
        line.into()
    }
}

/// Says a failure ([`failure_words`]) before there is a session.
pub fn announce(
    ci: bool,
    secrets: &crate::mask::Secrets,
    run_id: &str,
    log: Option<&std::path::Path>,
    code: i32,
    cause: &str,
    next: &str,
) {
    let line = secrets.own(&failure_line(run_id, log, code, cause, next));
    crate::boot::to_errors(&crate::boot::lines_of(
        "run",
        &failure_words(ci, line.as_str()),
    ));
}

fn ci_error(h: &Session, code: i32, cause: &str, next: &str) {
    let log = h.log.file().map(PathBuf::as_path);
    let line = failure_line(h.log.run_id(), log, code, cause, next);
    (h.say)(&failure_words(h.cfg.ci, &line));
}

/// Writes a step down among the running ones, until the answer is dropped, and what the machine had at that moment into the log.
pub fn begin(h: &Session, name: &Safe) -> Option<RunMark> {
    let mark = match RunMark::make(&h.cfg.root, name) {
        Ok(mark) => Some(mark),
        Err(why) => {
            h.log.warn(
                "run.run",
                "this step is not among the running ones: one that waits does not name it",
                &[("Error", Field::from(h.own(&why.to_string())))],
            );
            None
        }
    };
    let running = RunMark::running(&h.cfg.root);
    h.log.info(
        "run.run",
        "step starts",
        &[
            ("Agent", Field::from(name)),
            (
                "AvailableMemoryMb",
                Field::from(h.load.available_memory_mb()),
            ),
            (
                "RunningSteps",
                Field::from(running.as_ref().ok().map(Vec::len)),
            ),
            (
                "RunningNotMeasured",
                Field::from(running.err().map(|why| h.own(&why.to_string()))),
            ),
            ("Load", Field::from(h.own(&load_now(h)))),
        ],
    );
    mark
}

/// The load averages as text.
fn load_now(h: &Session) -> String {
    h.load
        .load()
        .map_or_else(|| "unknown".into(), crate::machine::load_text)
}

/// A command to start, where its output goes, and who is told that it runs.
pub struct Given<'a> {
    /// The command line.
    pub argv: Argv,
    /// Makes the command of a command line, with its environment and folder: `run` may change the number of its threads first.
    pub command: Make<'a>,
    /// Where its output goes, beside the run log.
    pub target: Arc<dyn Target>,
    /// Told who it is as soon as it has started.
    pub started: Option<Started>,
}

/// See [`Given::command`].
pub type Make<'a> = Box<dyn Fn(&[String]) -> std::process::Command + 'a>;

impl Given<'_> {
    /// The command line `args` in this process's own folder, its output on this process's own.
    pub fn of(args: &Argv) -> Given<'static> {
        Given {
            argv: args.clone(),
            command: Box::new(|words| {
                let mut command = command(&words[0]);
                command.args(&words[1..]);
                command
            }),
            target: Arc::new(Own),
            started: None,
        }
    }
}

/// What became of a step.
#[derive(Debug)]
pub struct Over {
    /// Its exit code, times and whether it hung.
    pub end: capture::RunEnd,
    /// Why it did not end by itself; `None`: it never started.
    pub by: Option<By>,
    /// The same in words.
    pub why: String,
    /// How its program ended; `None`: it never started, or it could not be told.
    pub status: Option<std::process::ExitStatus>,
    /// Its run log.
    pub log: Option<PathBuf>,
    /// How long it waited for room, before it started and not among its times.
    pub waited: Duration,
}

/// Runs `args`. Returns the exit code.
pub fn run(h: &Session, req: Request, args: &Argv, opts: RunOpts, stop: Stop<'_>) -> i32 {
    step(h, &req, Given::of(args), opts, stop).end.exit
}

/// Runs `given`.
pub fn step(h: &Session, req: &Request, given: Given<'_>, opts: RunOpts, stop: Stop<'_>) -> Over {
    let name = req.name.clone();
    let secs = |limit: Option<Duration>| limit.map(|l| l.as_secs());
    h.log.info(
        "run.run",
        "run starts",
        &[
            ("Agent", Field::from(&name)),
            ("Command", Field::from(&req.cmdline)),
            ("Cwd", Field::from(&req.cwd)),
            ("Root", Field::from(h.own(&h.cfg.root.to_string_lossy()))),
            ("LimitSeconds", Field::from(secs(opts.run_max))),
            ("StillSeconds", Field::from(secs(opts.stall))),
        ],
    );
    let run_log = open_run_log(h, &name, &given.argv);
    let asks = Asks {
        name: name.as_str(),
        key: req.row.as_ref().map(Safe::as_str),
        ..asks(&given.argv, &opts)
    };
    let room = Admission::of(Some(h), &asks, &|| stop().is_some());
    let mark = begin(h, &name);
    (h.say)(&format!("{name} starts"));
    let over = run_into(h, req, given, opts, stop, run_log, &room);
    #[expect(
        clippy::let_underscore_must_use,
        reason = "its lock ends with this process at the latest, so a mark that stays misleads nobody; a disk that is silent is said below"
    )]
    let _ = h.log.on_disk(move || drop(mark));
    if h.log.is_silent() {
        let root = h.cfg.root.display();
        (h.say)(&format!(
            "a write into {root} was not done in time (a slow disk or a busy machine): a part of what happened in this run is not in its troubleshooting log. The command itself is not affected"
        ));
    } else if let Some(why) = h.log.fault() {
        let file = h
            .log
            .file()
            .map_or_else(String::new, |f| f.display().to_string());
        (h.say)(&format!(
            "the troubleshooting log of this run is not whole: {file}: {why}. The command itself is not affected"
        ));
    }
    over
}

/// What `opts` say of the step `argv` before it starts.
fn asks<'a>(argv: &'a Argv, opts: &RunOpts) -> Asks<'a> {
    Asks {
        words: argv.raw(),
        threads: opts.threads,
        settled: opts.no_wait,
        ..Asks::default()
    }
}

/// The words for a disk that held the command up for more than a moment, so that nobody takes the disk for the command.
fn held_words(held: Duration) -> String {
    if held < Duration::from_secs(1) {
        return String::new();
    }
    format!(
        "; the log's disk held this command for {} s",
        held.as_secs()
    )
}

/// Says how the command ended and writes the one final record of its log, which `./dev wait --run` reads (user decision 422): last, and once.
fn close(
    h: &Session,
    name: &Safe,
    args: &Argv,
    ended: &Ended,
    took: Duration,
    run_log: Option<&Arc<RunLog>>,
) -> capture::RunEnd {
    let launched = ended.launched();
    let hung = launched.is_some_and(|l| matches!(l.by, By::Still | By::Judge(_)));
    let held = run_log.map_or(Duration::ZERO, |l| l.held());
    let summary = h.own(&format!(
        "run: {name} summary: exit {}, {:.1} s, {}{}{}",
        ended.code(),
        took.as_secs_f64(),
        if hung { "hung" } else { "ran" },
        held_words(held),
        run_log.map_or(String::new(), |l| format!("; log {}", l.path().display()))
    ));
    (h.say)(summary.as_str().trim_start_matches("run: "));
    let end = capture::RunEnd {
        exit: ended.code(),
        seconds: took.as_secs_f64(),
        hung,
        class: Some(crate::quiet::classify(args.raw()).name().to_string()),
        quiet_max_secs: launched.and_then(|l| l.quiet).map(|q| q.as_secs_f64()),
        held_secs: Some(held.as_secs_f64()),
    };
    if let Some(l) = run_log {
        // One limit for the whole end: it lies beside the record, whose disk was waited for already.
        if launched.is_some_and(|l| l.silent) {
            l.let_go();
        }
        let lost = l.finish(&summary, &end);
        if lost != capture::Lost::default() {
            let why = lost
                .why
                .unwrap_or_else(|| "the log could not keep up with the command".into());
            let msg = format!(
                "{} bytes of output are not in the run log: {why}",
                lost.bytes
            );
            (h.say)(&msg);
            h.log.warn(
                "run.capture",
                h.own(&msg),
                &[("Path", Field::from(h.own(&l.path().to_string_lossy())))],
            );
        }
    }
    end
}

/// What the next run of `row` knows: how long it takes, and the memory it needs when that was looked at. What is missing of it is a warning.
fn learn(h: &Session, row: &Safe, secs: f64, peak: Option<u64>) {
    let memory = room::learn(h, row.as_str(), peak);
    let (history, row, now) = (crate::history::History::of(&h.cfg), row.clone(), h.now());
    let time = h.on_disk(move || history.record(&row, secs, now));
    // Each has its own file: both are written, and each says for itself what went wrong.
    let not = |what: &str, of: std::io::Result<()>| of.err().map(|why| format!("{what}: {why}"));
    let gaps = [not("its memory", memory), not("its time", time)];
    let gaps: Vec<String> = gaps.into_iter().flatten().collect();
    if !gaps.is_empty() {
        let (what, why) = (
            "the history of what this step takes is not whole",
            h.own(&gaps.join("; ")),
        );
        // Said too: with a disk that does not answer the log may not get its line before the end.
        (h.say)(&format!("{what}: {why}"));
        h.log
            .warn("run.history", what, &[("Error", Field::from(why))]);
    }
}

/// [`step`] with its log open, and its wait behind it.
fn run_into(
    h: &Session,
    req: &Request,
    given: Given<'_>,
    opts: RunOpts,
    stop: Stop<'_>,
    run_log: Option<Arc<RunLog>>,
    room: &Admission,
) -> Over {
    let name = &req.name;
    let args = &given.argv.clone();
    let ended = exec(h, given, opts, stop, false, run_log.clone(), room);
    let took = ended.took();
    let ran = took.as_secs();
    let held = run_log.as_ref().map_or(Duration::ZERO, |l| l.held());
    let end = close(h, name, args, &ended, took, run_log.as_ref());
    let (code, launched) = (ended.code(), ended.launched().copied());
    let (desc, tail) = match ended {
        Ended::NotStarted(_, why) => (why, None),
        Ended::Ran(ran) => (ran.end.desc, ran.tail),
    };
    // A row that passed teaches the history how long it takes (a failure is not its usual time).
    if code == 0
        && let Some(row) = &req.row
    {
        // The log can hold the last output longer than the command ran: then that is not known apart, and all of its time counts.
        let apart = took.checked_sub(held).filter(|t| !t.is_zero());
        let secs = apart.unwrap_or(took).as_secs_f64();
        learn(h, row, secs, launched.and_then(|l| l.peak));
    }
    let t3 = h.now();
    h.log.info(
        "run.phase",
        "command ended",
        &[
            ("Phase", Field::from("run")),
            (
                "DurationMs",
                Field::from(u64::try_from(took.as_millis()).unwrap_or(u64::MAX)),
            ),
            (
                "HeldByLogMs",
                Field::from(u64::try_from(held.as_millis()).unwrap_or(u64::MAX)),
            ),
            ("ExitCode", Field::from(code)),
            ("Exit", Field::from(h.own(&desc))),
        ],
    );
    (h.say)(&format!(
        "{name} done rc={code} at {}, ran {ran}s",
        clock_text(t3)
    ));
    if code == 0 {
        h.log.info(
            "run.run",
            "run ends",
            &[
                ("ExitCode", Field::from(0)),
                ("RanSeconds", Field::from(ran)),
            ],
        );
    } else {
        let tail_s = tail.unwrap_or_default();
        h.log.event(
            crate::log::Level::Error,
            "run.run",
            h.own(&format!("the command failed: {desc}")),
            &[
                ("Command", Field::from(&req.cmdline)),
                ("ExitCode", Field::from(code)),
                ("Exit", Field::from(h.own(&desc))),
                ("StderrTail", Field::from(tail_s)),
                ("RanSeconds", Field::from(ran)),
            ],
        );
        ci_error(
            h,
            code,
            &format!("the command `{}` failed: {desc}", req.cmdline),
            &format!(
                "read the stderr tail in the log (run {}) and fix the command",
                h.log.run_id()
            ),
        );
    }
    Over {
        end,
        by: launched.map(|l| l.by),
        why: desc,
        status: launched.and_then(|l| l.status),
        log: run_log.map(|l| l.path().to_path_buf()),
        waited: room.waited(),
    }
}

/// The longest command line in the log.
pub const MAX_CMD: usize = 500;
/// What became of the command.
enum Ended {
    /// It never started: the code to leave with, and why.
    NotStarted(i32, String),
    /// It ran.
    Ran(Ran),
}

/// How the command ended.
struct Ran {
    /// The code to leave with, and the same in words.
    end: EndWords,
    /// The end of its errors, when it failed.
    tail: Option<Safe>,
    launched: launch::Ended,
}

impl Ended {
    fn code(&self) -> i32 {
        match self {
            Ended::NotStarted(code, _) => *code,
            Ended::Ran(ran) => ran.end.code,
        }
    }

    fn desc(&self) -> &str {
        match self {
            Ended::NotStarted(_, why) => why,
            Ended::Ran(ran) => &ran.end.desc,
        }
    }

    /// How long the command ran; one that never started took no time.
    fn took(&self) -> Duration {
        self.launched().map_or(Duration::ZERO, |l| l.took)
    }

    fn launched(&self) -> Option<&launch::Ended> {
        match self {
            Ended::NotStarted(..) => None,
            Ended::Ran(ran) => Some(&ran.launched),
        }
    }
}

/// The end of a command for whoever reads of it.
#[derive(Debug, PartialEq, Eq)]
struct EndWords {
    /// The code to leave with.
    code: i32,
    /// What happened.
    desc: String,
    /// Said at once when it was `run` that ended the command for a limit.
    said: Option<String>,
}

/// [`EndWords`] of the end `ran` of a command of the kind `class`, started with `opts`; `usual` is the limit without options.
fn end_words(
    ran: &launch::Ended,
    opts: &RunOpts,
    class: crate::quiet::Class,
    usual: Duration,
) -> EndWords {
    let secs = |d: Option<Duration>| d.map_or(0.0, |d| d.as_secs_f64());
    let of = |code, desc: String, said| EndWords { code, desc, said };
    match (ran.by, ran.status) {
        (By::Stop(signal), _) => of(
            exit::SIGNAL + signal,
            "stopped by a signal to `run`".into(),
            None,
        ),
        (By::Still, _) => {
            let what = format!(
                "hung: no output, CPU or I/O for {} s (class {}",
                secs(opts.stall),
                class.name()
            );
            let basis = crate::quiet::BASIS;
            let usual = usual.as_secs();
            of(
                exit::HUNG,
                format!("{what}, {basis}), so it was ended"),
                Some(format!(
                    "{what}, default {usual} s, {basis}); ended the command and everything it started"
                )),
            )
        }
        (By::Judge(found), _) => {
            let what = found.text(true);
            of(exit::HUNG, format!("hung: {what}"), Some(what))
        }
        (By::Limit, _) => {
            let limit = secs(opts.run_max);
            of(
                exit::RUN_LIMIT,
                format!("ended after the run limit of {limit} s"),
                Some(format!(
                    "run limit: the command ran {limit} s; ended it and everything it started"
                )),
            )
        }
        (By::Itself, status) => {
            let (code, desc) = exit::describe_status(status);
            of(code, desc, None)
        }
    }
}

/// Gives the command of a step what every step gets.
fn dress(h: &Session, cmd: &mut std::process::Command, low: bool, nested: bool) {
    for (name, value) in &h.cfg.set {
        cmd.env(name, value);
    }
    // The correlation id travels to the command, so its own logs can be matched to this run.
    cmd.env(crate::programs::RUN_ID_VAR, h.log.run_id());
    // A `run` of this command is a part of this step (run_nested); a nested run passes on the marker it was given.
    if !nested {
        match mark(h.log.run_id()) {
            Some(mark) => cmd.env(HELD_VAR, mark),
            None => cmd.env_remove(HELD_VAR),
        };
    }
    // No thread or job number is set for the step here (user decisions 605 to 607, 613, 652; one that waited too long has one): every tool uses its own default, the operating
    // system shares the machine, and a variable the caller set reaches the command as it is (ER-47).
    // The prompt policy (ER-47, named: paddock_env::command::no_prompts): no standard input and no toolchain auto-install, so a
    // tool that asks "install X? [Y/n]" cannot hang for hours (cargo llvm-cov did, 2026-11-20). DEVKIT_RUN_STDIN=inherit opts in.
    paddock_env::command::no_prompts(cmd);
    if h.cfg.stdin_inherit {
        cmd.stdin(Stdio::inherit());
    }
    // `--low`: nice 10 (below normal on Windows), children inherit it. Nothing else lowers a step (user decision 584: normal priority).
    if low {
        lower_priority(cmd);
    }
}

/// The caller's stop as the launcher asks for it: the signal, once, and every further one, which the launcher takes for a second stop or for
/// the first one again.
fn signals<'a>(h: &'a Session, stop: Stop<'a>) -> impl FnMut() -> Option<i32> + 'a {
    let mut told = false;
    move || {
        let code = stop()?;
        // Looked at from the first time on, so that "a further signal" is one after the signal that asked for the stop.
        let further = (h.signalled)();
        if std::mem::replace(&mut told, true) {
            return further.then_some(code - exit::SIGNAL);
        }
        h.log.warn(
            "run.run",
            "stop requested: ending the command and everything it started",
            &[("ExitCode", Field::from(code))],
        );
        Some(code - exit::SIGNAL)
    }
}

/// Starts the command through the launcher and waits for it.
fn exec(
    h: &Session,
    given: Given<'_>,
    opts: RunOpts,
    stop: Stop<'_>,
    nested: bool,
    run_log: Option<Arc<RunLog>>,
    room: &Admission,
) -> Ended {
    // Told to stop while it waited for room.
    if let Some(code) = stop() {
        return Ended::NotStarted(code, "stopped before it started".into());
    }
    if let Some(said) = room.text() {
        (h.say)(&said);
    }
    let args = &room.words().map_or_else(
        || given.argv.clone(),
        |words| Argv::new(words.iter().cloned()),
    );
    let class = crate::quiet::classify(args.raw());
    let target = Arc::new(Passed {
        on: given.target,
        log: run_log.clone(),
        tail: h.cfg.stderr_tail.then(Mutex::default),
        cut: OnceLock::new(),
    });
    let agent = run_log.as_ref().map(|l| l.agent());
    let (mut command, told) = ((given.command)(args.raw()), given.started);
    dress(h, &mut command, opts.low, nested);
    room.hand_on(&mut command);
    let program = h.own(&args.raw()[0]).to_string();
    let log = Arc::clone(&h.log);
    let step = Step {
        target: Arc::clone(&target) as Arc<dyn Target>,
        limit: opts.run_max,
        // Always read: with a limit it ends a hung command, without one it only tells the longest time (decision 411).
        still: opts.stall.map_or(Still::Measured, Still::Ends),
        low: opts.low,
        at_terminal: h.cfg.stdin_inherit && std::io::stdin().is_terminal(),
        facts: room.facts(),
        started: Some(Box::new(move |id| {
            if let Some(told) = told {
                told(id);
            }
            let pid = id.map(|id| Field::from(id.pid()));
            log.info(
                "run.run",
                "command started",
                &pid.map(|p| ("ChildPid", p)).into_iter().collect::<Vec<_>>(),
            );
        })),
        ..Step::new(
            command,
            program,
            Title::given(agent.as_deref()),
            class.work(),
        )
    };
    let record = run_log.as_ref().and_then(|l| record(h, args, l));
    let said = |why: &str| not_recorded(h, why);
    let mut asked = signals(h, stop);
    let ran = launch::run_or_unrecorded(step, record, &mut asked, &said, &h.cfg.secrets);
    let ran = match ran {
        Ok(ran) => ran,
        Err(NotRun::NoStart(code, why)) => {
            (h.say)(&format!("run: {why}"));
            if let Some(l) = &run_log {
                l.note(&h.own(&format!("run: {why}")));
            }
            return Ended::NotStarted(code, why);
        }
        // Not even its output could be passed on: no pipe or no thread.
        Err(NotRun::Unrecorded(_, why)) => {
            (h.say)(&format!("run: {why}"));
            return Ended::NotStarted(exit::NOT_RUNNABLE, why);
        }
    };
    let end = end_words(&ran, &opts, class, h.cfg.judge.silence);
    if let Some(said) = &end.said {
        (h.say)(said);
        if matches!(ran.by, By::Still | By::Judge(_)) {
            let secs = |d: Option<Duration>| d.map_or(0.0, |d| d.as_secs_f64());
            h.log.warn(
                "run.hang",
                h.own(said),
                &[
                    ("QuietSeconds", Field::from(secs(ran.quiet))),
                    ("StallSeconds", Field::from(secs(opts.stall))),
                    ("Class", Field::from(class.name())),
                ],
            );
            if let Some(l) = &run_log {
                l.note(&h.own(&format!("run: {said}")));
            }
        } else {
            h.log.warn("run.run", h.own(said), &[]);
        }
    }
    let tail = target.tail.as_ref().map(|t| {
        let kept = t.lock().unwrap_or_else(PoisonError::into_inner);
        safe_tail(&kept, &h.cfg.secrets)
    });
    Ended::Ran(Ran {
        tail: tail.filter(|t| end.code != 0 && !t.as_str().is_empty()),
        end,
        launched: ran,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mask::Secrets;

    /// A command whose record cannot be made runs all the same, and where its records would be stands that it has none (ER-33).
    #[cfg(unix)]
    #[test]
    fn a_command_whose_record_cannot_be_made_leaves_a_note_where_the_records_would_be() {
        let dir = tempfile::tempdir().unwrap();
        let (mut cfg, _) = crate::config::Config::from_env(&|_| None, &crate::places::Host::none());
        cfg.root = dir.path().to_path_buf();
        cfg.record = true;
        // It stands still, so that the log's name is known, and at the time the files below get: with a time weeks ahead of theirs the run
        // cleans them up as old ones while they are read here.
        // clock: data — the time of day of the run
        let now = crate::clock::Clock::now_micros(&crate::clock::SystemClock) / 1_000_000;
        let clock: Arc<dyn crate::clock::Clock> = Arc::new(crate::clock::FakeClock::at_secs(now));
        let args = Argv::new(["true"]);
        let log = cfg
            .runs_dir()
            .join(cfg.secrets.folder_name("N").as_str())
            .join(format!(
                "{}-{}.log",
                crate::timefmt::stamp_text(clock.now_micros()),
                cfg.secrets.log_name(&args).as_str()
            ));
        assert!(log.starts_with(dir.path()), "{}", log.display());
        let record = capture::record_of(&log);
        let trace = crate::programs::Id::new("r-1").unwrap();
        // The files of this process's first steps are there already, so the record of this one cannot be made.
        std::fs::create_dir_all(record.join(trace.as_str())).unwrap();
        let own = paddock_proc::ProcessId::of(std::process::id()).unwrap();
        for n in 1..100 {
            std::fs::write(
                crate::programs::file_of(&record, &trace, &crate::programs::Span::step(own, n)),
                "another's",
            )
            .unwrap();
        }
        let h = Session::new(
            cfg,
            Arc::clone(&clock),
            Arc::new(crate::machine::FakeLoad::new(1.0)),
            Arc::new(
                crate::log::Logger::new("r-1".into(), 1, clock, None, false)
                    .waiting(paddock_testkit::HANG_GUARD),
            ),
            Arc::new(|_: &str| {}),
        );
        assert_eq!(run(&h, request(), &args, RunOpts::default(), &|| None), 0);
        let (_, missing) = crate::programs::read::read_folder(&record, &trace)
            .map(|r| {
                let (s, m) = r.parts();
                (s.len(), m.to_vec())
            })
            .unwrap();
        assert!(
            missing
                .iter()
                .any(|m| m.contains("a step is not recorded: true: ")),
            "{missing:?}"
        );
    }

    /// The memory a step needs and the time it takes are two files: one that cannot be read does not cost the other its line, and the warning
    /// names each that failed and no other.
    #[test]
    fn a_memory_history_that_cannot_be_read_does_not_cost_the_time() {
        let dir = tempfile::tempdir().unwrap();
        let (mut cfg, _) = crate::config::Config::from_env(&|_| None, &crate::places::Host::none());
        cfg.root = dir.path().to_path_buf();
        let clock: Arc<dyn crate::clock::Clock> = Arc::new(crate::clock::SystemClock);
        let log = crate::log::Logger::new("r-1".into(), 1, Arc::clone(&clock), None, false);
        let h = Session::new(
            cfg,
            clock,
            Arc::new(crate::machine::FakeLoad::new(1.0)),
            Arc::new(log.waiting(paddock_testkit::HANG_GUARD)),
            Arc::new(|_: &str| {}),
        );
        let warned = || {
            learn(&h, &"a".into(), 3.0, Some(1 << 30));
            let last = h.log.lines().pop().unwrap_or_default();
            let names = |what: &str| last.contains(what);
            [
                names("not whole"),
                names("its memory: "),
                names("its time: "),
            ]
        };
        assert_eq!(warned(), [false; 3], "the control");
        let file = |name: &str| dir.path().join(name);
        std::fs::remove_file(file(crate::history::MEMORY_FILE)).unwrap();
        std::fs::create_dir(file(crate::history::MEMORY_FILE)).unwrap();
        assert_eq!(warned(), [true, true, false]);
        assert_eq!(crate::history::History::of(&h.cfg).len().unwrap(), 2);
        std::fs::remove_file(file(crate::history::FILE)).unwrap();
        std::fs::create_dir(file(crate::history::FILE)).unwrap();
        assert_eq!(warned(), [true; 3]);
    }

    /// Nobody waits for a line of the log that found no thread or no room, but the end of the run says that it is missing.
    #[test]
    fn a_line_of_the_log_that_was_left_out_is_said_at_the_end() {
        use crate::disk::NoAnswer;
        for (why, words) in [
            (NoAnswer::Stopped, "a line of it: it stopped half way"),
            (NoAnswer::Full, "a line of it: left out: 1000 writes wait"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (mut cfg, _) =
                crate::config::Config::from_env(&|_| None, &crate::places::Host::none());
            cfg.root = dir.path().to_path_buf();
            let clock: Arc<dyn crate::clock::Clock> = Arc::new(crate::clock::SystemClock);
            let said = Arc::new(std::sync::Mutex::new(Vec::new()));
            let told = Arc::clone(&said);
            let file = Some(dir.path().join("log.clef"));
            let log = crate::log::Logger::new("r-1".into(), 1, Arc::clone(&clock), file, false);
            let h = Session::new(
                cfg,
                clock,
                Arc::new(crate::machine::FakeLoad::new(1.0)),
                Arc::new(log.stuck(why)),
                Arc::new(move |line: &str| told.lock().unwrap().push(line.to_string())),
            );
            // A program that every system has: this one, which lists a test that is not there.
            let me = std::env::current_exe().unwrap();
            let args = Argv::new([me.to_str().unwrap(), "--list", "no such test"]);
            assert_eq!(run(&h, request(), &args, RunOpts::default(), &|| None), 0);
            let said = said.lock().unwrap().join("\n");
            assert_eq!(said.matches("is not whole: ").count(), 1, "{said}");
            assert!(said.contains(words), "{said}");
        }
    }

    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::{Receiver, Sender, channel};

    /// A disk that takes nothing until it is let go, and everything from then on.
    struct Disk {
        file: std::fs::File,
        go: Receiver<()>,
    }

    impl Write for Disk {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let _ = self.go.recv();
            self.file.write(bytes)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct Held {
        #[cfg_attr(
            not(unix),
            expect(dead_code, reason = "held so that the folder stays as long as the run")
        )]
        dir: tempfile::TempDir,
        h: Session,
        said: Arc<Mutex<Vec<String>>>,
        log: Arc<RunLog>,
        go: Sender<()>,
    }

    fn held_run() -> Held {
        held_run_in("logs")
    }

    /// [`held_run`] with its log in the folder `name`.
    fn held_run_in(name: &str) -> Held {
        let dir = tempfile::tempdir().unwrap();
        let (mut cfg, _) = crate::config::Config::from_env(&|_| None, &crate::places::Host::none());
        cfg.root = dir.path().to_path_buf();
        let clock: Arc<dyn crate::clock::Clock> = Arc::new(crate::clock::SystemClock);
        let said = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&said);
        let h = Session::new(
            cfg,
            Arc::clone(&clock),
            Arc::new(crate::machine::FakeLoad::new(1.0)),
            Arc::new(
                crate::log::Logger::new("r-1".into(), 1, clock, None, false)
                    .waiting(paddock_testkit::HANG_GUARD),
            ),
            Arc::new(move |m: &str| kept.lock().unwrap().push(m.into())),
        );
        let path = dir.path().join(name).join("20261223T000000.000Z-sh.log");
        std::fs::create_dir(dir.path().join(name)).unwrap();
        let (go, wait) = channel();
        let disk = Disk {
            file: std::fs::File::create(&path).unwrap(),
            go: wait,
        };
        let log = Arc::new(RunLog::over(path, true, disk, Secrets::default()).unwrap());
        Held {
            dir,
            h,
            said,
            log,
            go,
        }
    }

    /// A screen that takes everything and shows nothing. What [`talks_much`] says on the test's own output buries the message of a
    /// failed test: the CI log was cut off before it (run 11868, ER-27).
    #[cfg(unix)]
    struct Unshown;
    #[cfg(unix)]
    impl Target for Unshown {
        fn out(&self, _: &[u8]) -> std::io::Result<()> {
            Ok(())
        }
        fn err(&self, _: &[u8]) -> std::io::Result<()> {
            Ok(())
        }
        fn one_place(&self) -> bool {
            false
        }
    }

    /// `args` as a step is given them, with its output [`Unshown`].
    #[cfg(unix)]
    fn unshown(args: &Argv) -> Given<'static> {
        Given {
            target: Arc::new(Unshown),
            ..Given::of(args)
        }
    }

    /// More than the log's buffer and a pipe hold, from a command that names `mark`.
    #[cfg(unix)]
    fn talks_much(mark: &str) -> Argv {
        Argv::new(["sh", "-c", "yes \"$0\" | head -c 80000000", mark])
    }

    fn request() -> Request {
        Request {
            name: "N".into(),
            cwd: "x".into(),
            cmdline: "x".into(),
            row: None,
        }
    }

    /// The disk stands still for longer than the hang detector would wait: the command is held by us, and is not hung. The time is told in the
    /// summary, in the end's record and apart from the command's own.
    #[cfg(unix)]
    #[test]
    fn a_command_that_the_logs_disk_holds_up_is_not_hung_and_the_time_is_told() {
        let Held {
            dir: _dir,
            h,
            said,
            log,
            go,
        } = held_run();
        // Long enough that a command is not this quiet before its first line on a slow machine: the launcher takes no clock.
        // clock: absence — a command that the log holds up is ended as hung
        let stall = Duration::from_secs(3);
        let opts = RunOpts {
            stall: Some(stall),
            ..RunOpts::default()
        };
        let look = Arc::clone(&log);
        let disk = std::thread::spawn(move || {
            paddock_testkit::wait::wait_until("held for longer than the limit", || {
                // clock: data — the disk goes on once the hold has passed the limit, however long that takes
                look.held() > stall + stall / 3
            });
            drop(go);
        });
        let args = talks_much("held");
        let mut req = request();
        req.row = Some("row".into());
        let over = run_into(
            &h,
            &req,
            unshown(&args),
            opts,
            &|| None,
            Some(Arc::clone(&log)),
            &Admission::default(),
        );
        disk.join().unwrap();
        let said = said.lock().unwrap().join("\n");
        assert_eq!(over.end.exit, 0, "{said}");
        let told = said
            .split_once("; the log's disk held this command for ")
            .and_then(|(_, rest)| rest.split_once(" s"));
        assert!(
            told.and_then(|(n, _)| n.parse::<u64>().ok())
                .is_some_and(|n| n >= stall.as_secs()),
            "{said}"
        );
        assert!(!said.contains("not in the run log"), "{said}");
        let end = over.end;
        assert!(
            end.held_secs.is_some_and(|s| s > stall.as_secs_f64()),
            "{end:?}"
        );
        let usual = crate::history::History::of(&h.cfg)
            .expected_secs("row")
            .unwrap()
            .expect("it passed");
        assert!(
            (usual - (end.seconds - end.held_secs.unwrap())).abs() < 0.01,
            "the disk's time is none of the row's: {usual} of {end:?}"
        );
        assert!(
            end.quiet_max_secs.is_none_or(|q| q < stall.as_secs_f64()),
            "the time held is no quiet time of the command: {end:?}"
        );
        let kept = std::fs::metadata(log.path()).unwrap().len();
        assert!(kept >= 80_000_000, "every byte is there: {kept}");
    }

    /// A stop while the disk stands still: the command and everything below it are gone, and nobody waits for the disk.
    #[cfg(unix)]
    #[test]
    fn a_stop_reaches_a_command_that_is_held_up_at_once() {
        let Held {
            dir,
            h,
            said,
            log,
            go,
        } = held_run();
        let mark = dir.path().to_string_lossy().into_owned();
        let look = Arc::clone(&log);
        let stop = move || look.holds().then_some(143);
        let args = talks_much(&mark);
        let over = run_into(
            &h,
            &request(),
            unshown(&args),
            RunOpts::default(),
            &stop,
            Some(Arc::clone(&log)),
            &Admission::default(),
        );
        drop(go);
        assert_eq!((over.end.exit, over.by), (143, Some(By::Stop(15))));
        // Which bound ended the wait for the disk says that the stop was heard, not the clock: how long the buffer takes to fill is the
        // machine's matter. A run that was not let go waits for the disk until that "took nothing".
        let said = said.lock().unwrap().join("\n");
        assert!(
            said.contains("had not taken it 2 s after the stop"),
            "{said}"
        );
        paddock_testkit::wait::wait_until("everything it started is gone", || {
            paddock_proc::processes_mentioning(&mark).is_empty()
        });
    }

    /// The record and the log lie on one disk. When the end has waited for the record in vain, it gives the log a moment and not the whole time
    /// again.
    #[cfg(unix)]
    #[test]
    fn a_disk_that_was_silent_for_the_record_is_not_waited_for_as_long_again() {
        let mut held = held_run_in(crate::launch::faults::STALLS);
        held.h.cfg.record = true;
        let over = run_into(
            &held.h,
            &request(),
            unshown(&Argv::new(["sh", "-c", "exit 3"])),
            RunOpts::default(),
            &|| None,
            Some(Arc::clone(&held.log)),
            &Admission::default(),
        );
        drop(held.go);
        crate::launch::faults::answer(held.dir.path());
        assert_eq!(over.end.exit, 3);
        // Which limit ended the wait for the log says it, not a clock: one that nobody cut short "took nothing for 10 s".
        let said = held.said.lock().unwrap().join("\n");
        assert!(
            said.contains("had not taken it 2 s after the stop"),
            "{said}"
        );
    }

    /// The person at the screen has read a line before the log makes its writer wait.
    #[test]
    fn the_screen_gets_a_piece_before_the_log_holds_it_up() {
        #[derive(Default)]
        struct Screen(AtomicU64);
        impl Target for Screen {
            fn out(&self, piece: &[u8]) -> std::io::Result<()> {
                self.0.fetch_add(piece.len() as u64, Ordering::SeqCst);
                Ok(())
            }
            fn err(&self, _: &[u8]) -> std::io::Result<()> {
                Ok(())
            }
            fn one_place(&self) -> bool {
                false
            }
        }
        const ALL: u64 = 80_000_000;
        let Held { log, go, .. } = held_run();
        let screen = Arc::new(Screen::default());
        let passed = Arc::new(Passed {
            on: Arc::clone(&screen) as Arc<dyn Target>,
            log: Some(Arc::clone(&log)),
            tail: None,
            cut: OnceLock::new(),
        });
        let writes = Arc::clone(&passed);
        let given = Arc::new(AtomicU64::new(0));
        let counted = Arc::clone(&given);
        let thread = std::thread::spawn(move || {
            let piece = [b'y'; 8192];
            while counted.fetch_add(8192, Ordering::SeqCst) < ALL {
                writes.out(&piece).unwrap();
            }
        });
        paddock_testkit::wait::wait_until("the log holds the output", || log.holds());
        let (shown, given) = (
            screen.0.load(Ordering::SeqCst),
            given.load(Ordering::SeqCst),
        );
        assert!(given < ALL, "it is held in the middle");
        paddock_testkit::wait::wait_until("the log counts it", || log.held() > Duration::ZERO);
        assert!(passed.held() > Duration::ZERO, "the step hears of it");
        assert_eq!(shown, given, "the piece that is held is on the screen");
        drop(go);
        thread.join().unwrap();
    }

    /// Only the end of the errors is kept in memory, however much a command says; a caller that reads no more costs nothing of it.
    #[test]
    fn the_end_of_the_errors_is_kept_and_no_more() {
        struct Closed;
        impl Target for Closed {
            fn out(&self, _: &[u8]) -> std::io::Result<()> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn err(&self, _: &[u8]) -> std::io::Result<()> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn one_place(&self) -> bool {
                false
            }
        }
        let said: Vec<u8> = (0..100_000u32).map(|n| n as u8).collect();
        let passed = Passed {
            on: Arc::new(Closed),
            log: None,
            tail: Some(Mutex::default()),
            cut: OnceLock::new(),
        };
        for piece in said.chunks(8192) {
            passed.err(piece).unwrap();
            passed.out(b"no error").unwrap();
        }
        let kept = passed.tail.unwrap().into_inner().unwrap();
        assert_eq!(kept.len(), log::TAIL_BYTES + log::TAIL_BEFORE);
        assert!(said.ends_with(&kept));
    }

    #[test]
    fn a_line_that_is_said_holds_no_value_this_machine_knows() {
        let value = ["quiet", "Harbour", "72"].concat();
        let Held { mut h, said, .. } = held_run();
        h.cfg.secrets = Secrets::of([("NAS_PASSWORD".to_string(), value.clone())]);
        let kept = Arc::clone(&said);
        let h = Session::new(
            h.cfg,
            h.clock,
            h.load,
            h.log,
            Arc::new(move |m: &str| kept.lock().unwrap().push(m.into())),
        );
        (h.say)(&format!("cannot open /x/{value}"));
        assert_eq!(*said.lock().unwrap(), ["cannot open /x/***"]);
    }

    /// The record that stays on this machine shows a command line; a value the machine knows is not in it, whatever word it stands in.
    #[cfg(unix)]
    #[test]
    fn a_record_on_this_machine_holds_no_value_this_machine_knows() {
        let value = ["quiet", "Harbour", "73"].concat();
        let Held {
            dir, mut h, log, ..
        } = held_run();
        h.cfg.secrets = Secrets::of([("NAS_PASSWORD".to_string(), value.clone())]);
        h.cfg.record = true;
        // The program's own path is always shown, so the value would be seen there.
        let program = dir.path().join(&value).join("say");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&program, mode).unwrap();
        let args = Argv::new([program.display().to_string(), "x".into()]);
        let over = run_into(
            &h,
            &request(),
            unshown(&args),
            RunOpts::default(),
            &|| None,
            Some(Arc::clone(&log)),
            &Admission::default(),
        );
        assert_eq!(over.end.exit, 0);
        let (mut folders, mut text) = (vec![capture::record_of(log.path())], String::new());
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if paddock_testkit::path::is_dir(&path) {
                    folders.push(path);
                } else {
                    text.push_str(&std::fs::read_to_string(path).unwrap());
                }
            }
        }
        assert!(text.contains("***/say"), "{text}");
        assert!(!text.contains(&value), "{text}");
    }
}
