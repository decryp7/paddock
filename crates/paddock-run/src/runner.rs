//! A whole `run`: the command with its output, limits, log and record; every phase timed and logged.

use crate::capture::{self, RunLog, Stream};
use crate::exit::{self, describe_exit, tail_text as tail_of};
use crate::launch::{self, By, NotRun, Own, Record, Started, Step, Still, Target};
use crate::log::Field;
use crate::programs::{About, Id, Title};
use crate::room::{self, Room};
use crate::safe::{Argv, Safe};
use crate::session::{Request, Session};
use crate::timefmt::clock_text;
use paddock_env::held_lock::{HeldLock, Mode, is_held};
use paddock_proc::{command, lower_priority};
use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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

const TAIL_BYTES: usize = 16 * 1024;
/// What is kept of the errors beyond the shown part, so that a secret that lies across its beginning is still found. As long as
/// [`crate::mask`] holds back of a line.
const TAIL_BEFORE: usize = 8 * 1024;

/// The end of what a command wrote as errors, as it may be kept: masked first and cut afterwards. `kept` is the last of it, up to
/// [`TAIL_BYTES`] and [`TAIL_BEFORE`]: when it is as long as that, it may begin with the rest of a secret, so its first part is only read.
fn safe_tail(kept: &[u8], secrets: &crate::mask::Secrets) -> Safe {
    let text = secrets.text(&String::from_utf8_lossy(kept));
    let was_cut = kept.len() >= TAIL_BYTES + TAIL_BEFORE;
    let text = text.as_str().as_bytes();
    let from = if was_cut {
        TAIL_BEFORE.min(text.len())
    } else {
        0
    };
    secrets.own(&tail_of(&text[from..], 40, TAIL_BYTES))
}

/// The variable `run` hands the command it runs: `<run id>:<pid>` of the run. A `run` that inherits it from a live one is a part of
/// that step (`run -- ./dev gen check`).
pub const HELD_VAR: &str = "DEVKIT_RUN_HELD";
/// Its name in a run of an older tree.
const HELD_BEFORE: &str = "THROTTLE_HELD";

/// The step this process says it is a part of, whichever tree's run says so.
pub fn held_value() -> Option<String> {
    crate::boot::env_get(HELD_VAR).or_else(|| crate::boot::env_get(HELD_BEFORE))
}

/// The run a `DEVKIT_RUN_HELD` value names, when that process is still alive: `Some(text)` for a part of that step, `None` for a step of its
/// own (no marker, a malformed one, or a run that is gone: a marker left in a shell that outlived its run).
pub fn held_by(h: &Session, value: Option<&str>) -> Option<String> {
    held_by_procs(h.procs.as_ref(), value)
}

/// [`held_by`] over a process table alone: for a caller that decides before it has a [`Session`] (the shim's nested pass-through).
pub fn held_by_procs(procs: &dyn crate::procs::Procs, value: Option<&str>) -> Option<String> {
    let v = value?.trim();
    let (_, pid) = v.rsplit_once(':')?;
    let pid: u32 = pid.parse().ok()?;
    (!crate::procs::is_gone(procs, pid, crate::procs::RecordedStart::Unknown))
        .then(|| v.to_string())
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
    let t = Instant::now();
    let run_log = open_run_log(h, name, args);
    let ended = exec(h, Given::of(args), opts, stop, true, run_log.clone(), None);
    close(h, name, args, &ended, t.elapsed(), run_log.as_ref());
    let Ended { code, desc, .. } = ended;
    (h.say)(&format!(
        "{name} done rc={code} inside {outer}, ran {:.1} s",
        t.elapsed().as_secs_f64()
    ));
    if code != 0 {
        h.log.event(
            crate::log::Level::Error,
            "run.run",
            h.own(&format!("the nested command failed: {desc}")),
            &[("ExitCode", Field::from(code))],
        );
    }
    code
}

/// Whether a CI system is running us (`CI` set and not 0/false).
pub fn ci() -> bool {
    std::env::var("CI").is_ok_and(|v| !v.is_empty() && v != "0" && v != "false")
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
fn failure_words(line: &str) -> String {
    if ci() {
        format!("::error::{line}")
    } else {
        line.into()
    }
}

/// Says a failure ([`failure_words`]) before there is a session.
pub fn announce(
    secrets: &crate::mask::Secrets,
    run_id: &str,
    log: Option<&std::path::Path>,
    code: i32,
    cause: &str,
    next: &str,
) {
    let line = secrets.own(&failure_line(run_id, log, code, cause, next));
    eprintln!(
        "{}",
        crate::boot::lines_of("run", &failure_words(line.as_str()))
    );
}

fn ci_error(h: &Session, code: i32, cause: &str, next: &str) {
    let log = h.log.file().map(PathBuf::as_path);
    let line = failure_line(h.log.run_id(), log, code, cause, next);
    (h.say)(&failure_words(&line));
}

fn ms(a: Instant) -> u64 {
    u64::try_from(a.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// A step that runs, written down as a file `<root>/running/<pid>.<start>.<n>` with its name, so that one that waits can say who
/// works. Shown, never counted. The step holds a kernel lock on its file for as long as it runs: the lock ends with the process, and holds
/// across containers that share the folder, where a process number says nothing. The file of a step that ended without removing it is not
/// shown and is removed by whoever looks. Removed when the step ends.
#[derive(Debug)]
pub struct RunMark {
    path: std::path::PathBuf,
    _held: HeldLock,
}

impl RunMark {
    fn make(root: &std::path::Path, name: &Safe) -> Option<RunMark> {
        let dir = root.join("running");
        std::fs::create_dir_all(&dir).ok()?;
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let pid = std::process::id();
        let started = paddock_proc::ProcessId::of(pid).map_or(0, |id| id.started().as_micros());
        let file = format!("{pid}.{started}.{n}");
        // Under a name that no reader takes until it is locked: an unlocked record is one that may be removed.
        let (path, new) = (dir.join(&file), dir.join(format!(".{file}")));
        std::fs::write(&new, name.as_str()).ok()?;
        // Shared: on Windows a reader can then still read the name.
        let held = std::fs::File::open(&new)
            .and_then(|f| HeldLock::try_lock(f, Mode::Shared))
            .ok()
            .flatten();
        let made = held.filter(|_| std::fs::rename(&new, &path).is_ok());
        if made.is_none() {
            let _ = std::fs::remove_file(&new);
        }
        Some(RunMark { path, _held: made? })
    }

    /// The names of the steps that run now: the files that are locked. One that nobody holds is removed; one whose lock cannot be asked for
    /// is shown and kept, because not known is not gone.
    fn running(root: &std::path::Path) -> Vec<String> {
        let Ok(dir) = std::fs::read_dir(root.join("running")) else {
            return Vec::new();
        };
        let mut names = Vec::new();
        for e in dir.filter_map(Result::ok) {
            if e.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let held = std::fs::File::open(e.path()).and_then(|f| is_held(f, Mode::Exclusive));
            match held {
                Ok(false) => {
                    let _ = std::fs::remove_file(e.path());
                }
                // Gone between the listing and the look.
                Err(why) if why.kind() == std::io::ErrorKind::NotFound => {}
                _ => {
                    let said = std::fs::read_to_string(e.path()).unwrap_or_default();
                    names.push(if said.is_empty() { "?".into() } else { said });
                }
            }
        }
        names.sort();
        names
    }
}

impl Drop for RunMark {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Writes a step down among the running ones, until the answer is dropped, and what the machine had at that moment into the log.
pub fn begin(h: &Session, name: &Safe) -> Option<RunMark> {
    let mark = RunMark::make(&h.cfg.root, name);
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
                Field::from(RunMark::running(&h.cfg.root).len()),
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

/// Who asks for room ([`room`]), and what is said meanwhile: what is missing, and who works.
pub fn room_for(h: &Session, name: &str, need: Option<u64>, stopped: &dyn Fn() -> bool) -> Room {
    let say = |missing: &str| {
        let who = RunMark::running(&h.cfg.root);
        let who = if who.is_empty() {
            "no step of this folder".into()
        } else {
            who.join(", ")
        };
        let line = format!("{name} {missing}. Running now: {who}");
        (h.say)(&line);
        h.log.info("run.room", h.own(&line), &[]);
    };
    let mut limits = h.cfg.wait;
    if let Some(bytes) = need {
        limits.memory_mb = bytes.div_ceil(1 << 20);
    }
    let room = room::Ask {
        root: &h.cfg.root,
        limits,
        first: h.cfg.first,
        load: h.load.as_ref(),
        clock: h.clock.as_ref(),
        stopped,
        say: &say,
    }
    .wait();
    h.log.info(
        "run.room",
        "looked for room",
        &[
            ("WaitedSeconds", Field::from(room.waited.as_secs_f64())),
            ("Found", Field::from(h.own(&room.seen.text()))),
            ("NeededMemoryMb", Field::from(limits.memory_mb)),
            (
                "Missing",
                Field::from(room.late.map(|why| h.own(&why.to_string()))),
            ),
            ("Alone", Field::from(room.alone.as_ref().map(|a| h.own(a)))),
        ],
    );
    if let Some(told) = room.text() {
        let warning = if room.late.is_some() {
            "::warning::run: "
        } else {
            ""
        };
        (h.say)(&format!("{warning}{name} {told}"));
    }
    room
}

/// The wait of a step before it starts. `None`: it does not wait, because it neither compiles nor tests, was told not to, or belongs to a run
/// that has waited.
fn wait_of(
    h: &Session,
    req: &Request,
    args: &Argv,
    opts: &RunOpts,
    stop: Stop<'_>,
) -> Option<&'static Room> {
    if opts.no_wait || h.cfg.waited || !room::is_heavy(args.raw()) {
        return None;
    }
    let need = req.row.as_ref();
    let need =
        need.and_then(|row| crate::history::History::of_memory(&h.cfg.root).highest(row.as_str()));
    Some(room::once(|| {
        room_for(h, req.name.as_str(), need, &|| stop().is_some())
    }))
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
pub fn step(
    h: &Session,
    req: &Request,
    given: Given<'_>,
    mut opts: RunOpts,
    stop: Stop<'_>,
) -> Over {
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
    let room = wait_of(h, req, &given.argv, &opts, stop);
    if room.is_some_and(|r| r.late.is_some()) {
        opts.threads = Some(1);
    }
    let _mark = begin(h, &name);
    (h.say)(&format!("{name} starts"));
    run_into(h, req, given, opts, stop, run_log, room)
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
    let hung = ended.by == Some(By::Still);
    let held = run_log.map_or(Duration::ZERO, |l| l.held());
    let summary = h.own(&format!(
        "run: {name} summary: exit {}, {:.1} s, {}{}{}",
        ended.code,
        took.as_secs_f64(),
        if hung { "hung" } else { "ran" },
        held_words(held),
        run_log.map_or(String::new(), |l| format!("; log {}", l.path().display()))
    ));
    (h.say)(summary.as_str().trim_start_matches("run: "));
    let end = capture::RunEnd {
        exit: ended.code,
        seconds: took.as_secs_f64(),
        hung,
        class: Some(crate::quiet::classify(args.raw()).name().to_string()),
        quiet_max_secs: ended.quiet_max,
        held_secs: Some(held.as_secs_f64()),
    };
    if let Some(l) = run_log {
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

/// What the next run of `row` knows: how long it takes, and the memory it needs when that was looked at.
fn learn(h: &Session, row: &Safe, secs: f64, peak: Option<u64>) -> std::io::Result<()> {
    use crate::history::History;
    if let Some(bytes) = peak.filter(|b| *b > 0) {
        History::of_memory(&h.cfg.root).add(row.as_str(), bytes, h.now())?;
    }
    History::of(&h.cfg).record(row, secs, h.now())
}

/// [`step`] with its log open, and its wait behind it.
fn run_into(
    h: &Session,
    req: &Request,
    given: Given<'_>,
    opts: RunOpts,
    stop: Stop<'_>,
    run_log: Option<Arc<RunLog>>,
    room: Option<&'static Room>,
) -> Over {
    let name = &req.name;
    let args = &given.argv.clone();
    let t2 = h.now();
    let t_run = Instant::now();
    let ended = exec(h, given, opts, stop, false, run_log.clone(), room);
    let ran = h.now().saturating_sub(t2);
    let held = run_log.as_ref().map_or(Duration::ZERO, |l| l.held());
    let end = close(h, name, args, &ended, t_run.elapsed(), run_log.as_ref());
    let Ended {
        code,
        desc,
        tail,
        by,
        status,
        peak,
        ..
    } = ended;
    // A row that passed teaches the history how long it takes (a failure is not its usual time).
    if code == 0
        && let Some(row) = &req.row
        && let Err(e) = learn(h, row, end.seconds - held.as_secs_f64(), peak)
    {
        h.log.warn(
            "run.history",
            "could not record the run time; the next run has no history for it",
            &[("Error", Field::from(h.own(&e.to_string())))],
        );
    }
    let t3 = h.now();
    h.log.info(
        "run.phase",
        "command ended",
        &[
            ("Phase", Field::from("run")),
            ("DurationMs", Field::from(ms(t_run))),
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
        by,
        why: desc,
        status,
        log: run_log.map(|l| l.path().to_path_buf()),
        waited: room.map_or(Duration::ZERO, |r| r.waited),
    }
}

/// The longest command line in the log.
pub const MAX_CMD: usize = 500;
/// The longest masked command line in a record that stays on this machine (decision 1677 of 2026-12-23).
pub(crate) const LOCAL_CMD: usize = 1000;
/// How often the machine's state is written into such a record.
const SAMPLE: Duration = Duration::from_secs(5);

/// The record of a command on this machine, beside its run log. `None` when it is off or cannot be made: the command runs without.
fn record(h: &Session, args: &Argv, log: &RunLog) -> Option<Record> {
    if !h.cfg.record {
        return None;
    }
    let Some(trace) = Id::new(h.log.run_id()) else {
        not_recorded(h, "the run's id cannot name a folder");
        return None;
    };
    Some(Record {
        folder: capture::record_of(log.path()),
        trace,
        parent: crate::launch::parent(crate::boot::env_get),
        job: None,
        sample: SAMPLE,
        // Every name may stand here: the record stays on this machine.
        listed: Arc::new(|_| true),
        key: None,
        local: Some(crate::launch::LocalCommand {
            shown: h.cfg.secrets.command(args).cut(LOCAL_CMD),
            repeat: h.cfg.secrets.repeat(args, LOCAL_CMD),
        }),
        about: About::of(
            crate::boot::env_get,
            h.cfg.session_var.as_deref(),
            &h.cfg.secrets,
        ),
        made: None,
    })
}

fn not_recorded(h: &Session, why: &str) {
    h.log.warn(
        "run.record",
        h.own(&format!("this command is not recorded: {why}")),
        &[],
    );
}

/// Cleans the folders of the run logs and of the troubleshooting log when that is due, beside the command: a run never waits for it, and one that ends first leaves the rest
/// to the next.
fn clean_run_logs(h: &Session, runs: PathBuf, now: std::time::SystemTime) {
    let log = Arc::clone(&h.log);
    let secrets = h.cfg.secrets.clone();
    let own_logs = h.cfg.logs_dir();
    let clean = move || {
        let Some(mut c) = capture::clean_when_due(&runs, now) else {
            return;
        };
        capture::clean_own_logs(&own_logs, now, &mut c);
        log.info(
            "run.capture",
            "old run logs removed",
            &[
                ("Removed", Field::from(c.logs)),
                ("Folders", Field::from(c.folders)),
                ("NotRemoved", Field::from(c.failed.len())),
                (
                    "FirstError",
                    Field::from(
                        c.failed
                            .first()
                            .map(|(p, e)| secrets.own(&format!("{}: {e}", p.display()))),
                    ),
                ),
            ],
        );
    };
    // No thread, no clean-up this time.
    let _ = std::thread::Builder::new()
        .name("run-clean".into())
        .spawn(clean);
}

/// Opens the run's log in `<runs>/<agent>/` ([`crate::capture`]) and says where it is. `None` (said, never a
/// failure of the run) when it cannot be written: the output still reaches the terminal.
fn open_run_log(h: &Session, name: &Safe, args: &Argv) -> Option<Arc<RunLog>> {
    let runs = h.cfg.runs_dir();
    let agent = h.cfg.secrets.folder_name(name.as_str());
    let now = std::time::UNIX_EPOCH + Duration::from_micros(h.clock.now_micros());
    let stamp = crate::timefmt::stamp_text(h.clock.now_micros());
    match RunLog::create(
        h.log.run_id(),
        &runs,
        &agent,
        &stamp,
        &h.cfg.secrets.log_name(args),
        if h.cfg.copy {
            capture::Keep::Masked(h.cfg.secrets.clone())
        } else {
            capture::Keep::Off
        },
    ) {
        Ok(l) => {
            clean_run_logs(h, runs, now);
            (h.say)(&format!("{name} run log {}", l.path().display()));
            h.log.info(
                "run.capture",
                "run log opened",
                &[("Path", Field::from(h.own(&l.path().to_string_lossy())))],
            );
            Some(Arc::new(l))
        }
        Err(e) => {
            let msg = format!(
                "no run log in {}: {e}; the output goes to the terminal only. Next: name a writable folder in DEVKIT_RUN_LOGS",
                runs.join(agent.as_str()).display()
            );
            (h.say)(&msg);
            h.log.warn("run.capture", h.own(&msg), &[]);
            None
        }
    }
}

/// How the command ended.
struct Ended {
    code: i32,
    desc: String,
    tail: Option<Safe>,
    /// Why it did not end by itself; `None`: it never started.
    by: Option<By>,
    status: Option<std::process::ExitStatus>,
    /// The longest stretch with no output and no CPU change, in seconds; `None` when the CPU could not be read (not measured).
    quiet_max: Option<f64>,
    /// See [`launch::Ended::peak`].
    peak: Option<u64>,
}

/// Where the output of `run`'s command goes: on to the caller, the end of the errors into memory, and into the run log. The log is last: it is
/// the one that can hold the output up.
struct Passed {
    on: Arc<dyn Target>,
    log: Option<Arc<RunLog>>,
    /// The end of the errors, when it is asked for.
    tail: Option<Mutex<Vec<u8>>>,
}

impl Passed {
    fn keep(&self, from: Stream, piece: &[u8]) {
        if let Some(l) = &self.log {
            l.write(from, piece);
        }
    }
}

/// A caller that reads no more costs its own copy only: the log goes on.
impl Target for Passed {
    fn out(&self, piece: &[u8]) -> std::io::Result<()> {
        let _ = self.on.out(piece);
        self.keep(Stream::Out, piece);
        Ok(())
    }
    fn err(&self, piece: &[u8]) -> std::io::Result<()> {
        let _ = self.on.err(piece);
        if let Some(Ok(mut t)) = self.tail.as_ref().map(Mutex::lock) {
            t.extend_from_slice(piece);
            let over = t.len().saturating_sub(TAIL_BYTES + TAIL_BEFORE);
            t.drain(..over);
        }
        self.keep(Stream::Err, piece);
        Ok(())
    }
    /// The log tells the two apart.
    fn one_place(&self) -> bool {
        false
    }
    fn held(&self) -> Duration {
        self.log.as_ref().map_or(Duration::ZERO, |l| l.held())
    }
    fn let_go(&self) {
        if let Some(l) = &self.log {
            l.let_go();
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
        cmd.env(HELD_VAR, format!("{}:{}", h.log.run_id(), h.pid));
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

/// Starts the command through the launcher and waits for it; its words for how it ended.
fn exec(
    h: &Session,
    given: Given<'_>,
    opts: RunOpts,
    stop: Stop<'_>,
    nested: bool,
    run_log: Option<Arc<RunLog>>,
    room: Option<&'static Room>,
) -> Ended {
    let ended = |code: i32, desc: String| Ended {
        code,
        desc,
        tail: None,
        by: None,
        status: None,
        quiet_max: None,
        peak: None,
    };
    // Told to stop while it waited for room.
    if let Some(code) = stop() {
        return ended(code, "stopped before it started".into());
    }
    let changed = opts
        .threads
        .map(|n| (n, room::with_threads(given.argv.raw(), n)));
    if let Some((n, words)) = &changed {
        (h.say)(&match words {
            Some(_) => format!("the command gets {n} thread(s)"),
            None => "threads unchanged: the command takes no number, or an unknown one".into(),
        });
    }
    let unthreaded = room.is_some_and(|r| r.late.is_some()) && matches!(changed, Some((_, None)));
    let args = &changed
        .and_then(|(_, words)| Some(Argv::new(words?)))
        .unwrap_or_else(|| given.argv.clone());
    let class = crate::quiet::classify(args.raw());
    let target = Arc::new(Passed {
        on: given.target,
        log: run_log.clone(),
        tail: h.cfg.stderr_tail.then(Mutex::default),
    });
    let agent = run_log.as_ref().map(|l| l.agent());
    let (mut command, told) = ((given.command)(args.raw()), given.started);
    dress(h, &mut command, opts.low, nested);
    if room.is_some() || opts.no_wait {
        command.env(room::PASSED_VAR, "1");
    }
    let program = h.own(&args.raw()[0]).to_string();
    let log = Arc::clone(&h.log);
    let step = Step {
        target: Arc::clone(&target) as Arc<dyn Target>,
        limit: opts.run_max,
        // Always read: with a limit it ends a hung command, without one it only tells the longest time (decision 411).
        still: opts.stall.map_or(Still::Measured, Still::Ends),
        low: opts.low,
        at_terminal: h.cfg.stdin_inherit && std::io::stdin().is_terminal(),
        waited: room,
        unthreaded,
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
    let mut told = false;
    let mut asked = || {
        let code = stop()?;
        // Looked at from the first time on, so that "a further signal" is one after the signal that asked for the stop.
        let further = (h.signalled)();
        if std::mem::replace(&mut told, true) {
            // Every further signal reaches the launcher, which knows whether it is a second stop or the first one again.
            return further.then_some(code - exit::SIGNAL);
        }
        h.log.warn(
            "run.run",
            "stop requested: ending the command and everything it started",
            &[("ExitCode", Field::from(code))],
        );
        Some(code - exit::SIGNAL)
    };
    let record = run_log.as_ref().and_then(|l| record(h, args, l));
    let ran = launch::run_or_unrecorded(step, record, &mut asked, &|why| not_recorded(h, why));
    let ran = match ran {
        Ok(ran) => ran,
        Err(NotRun::NoStart(code, why)) => {
            (h.say)(&format!("run: {why}"));
            if let Some(l) = &run_log {
                l.note(&h.own(&format!("run: {why}")));
            }
            return ended(code, why);
        }
        // Not even its output could be passed on: no pipe or no thread.
        Err(NotRun::Unrecorded(_, why)) => {
            (h.say)(&format!("run: {why}"));
            return ended(exit::NOT_RUNNABLE, why);
        }
    };
    let secs = |d: Option<Duration>| d.map_or(0.0, |d| d.as_secs_f64());
    let (code, desc) = match (ran.by, ran.status) {
        (By::Stop(signal), _) => (exit::SIGNAL + signal, "stopped by a signal to `run`".into()),
        (By::Still, _) => {
            let limit = secs(opts.stall);
            let basis = crate::quiet::BASIS;
            let msg = format!(
                "hung: no output, CPU or I/O for {limit} s (class {}, default {} s, {basis}); ended the command and everything it started",
                class.name(),
                crate::quiet::default_limit(class).as_secs(),
            );
            (h.say)(&msg);
            h.log.warn(
                "run.hang",
                h.own(&msg),
                &[
                    ("QuietSeconds", Field::from(secs(ran.quiet))),
                    ("StallSeconds", Field::from(limit)),
                    ("Class", Field::from(class.name())),
                ],
            );
            if let Some(l) = &run_log {
                l.note(&h.own(&format!("run: {msg}")));
            }
            let desc = format!(
                "hung: no output, CPU or I/O for {limit} s (class {}, {basis}), so it was ended",
                class.name()
            );
            (exit::HUNG, desc)
        }
        (By::Limit, _) => {
            let limit = secs(opts.run_max);
            let msg =
                format!("run limit: the command ran {limit} s; ended it and everything it started");
            (h.say)(&msg);
            h.log.warn("run.run", h.own(&msg), &[]);
            (
                exit::RUN_LIMIT,
                format!("ended after the run limit of {limit} s"),
            )
        }
        (By::Itself, None) => (1, "could not wait for the command".into()),
        (By::Itself, Some(status)) => {
            #[cfg(unix)]
            let sig = std::os::unix::process::ExitStatusExt::signal(&status);
            #[cfg(not(unix))]
            let sig = None;
            describe_exit(status.code(), sig)
        }
    };
    let tail = target.tail.as_ref().and_then(|t| t.lock().ok());
    let tail = tail.map(|t| safe_tail(&t, &h.cfg.secrets));
    Ended {
        code,
        desc,
        tail: tail.filter(|t| code != 0 && !t.as_str().is_empty()),
        by: Some(ran.by),
        status: ran.status,
        quiet_max: ran.quiet.map(|q| q.as_secs_f64()),
        peak: ran.peak,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mask::Secrets;

    /// A record is alive as long as its file is locked, whatever process number it names: in another container that number is nobody's
    /// or somebody else's.
    #[test]
    fn a_record_of_a_running_step_is_judged_by_its_lock() {
        let dir = tempfile::tempdir().unwrap();
        let running = dir.path().join("running");
        std::fs::create_dir_all(&running).unwrap();
        // No process of this machine has this number.
        let elsewhere = running.join("4000000000.1.0");
        std::fs::write(&elsewhere, "of another container").unwrap();
        let held = HeldLock::try_lock(std::fs::File::open(&elsewhere).unwrap(), Mode::Shared)
            .unwrap()
            .unwrap();
        let mine = RunMark::make(dir.path(), &Safe::from("mine")).unwrap();
        for _ in 0..2 {
            assert_eq!(
                RunMark::running(dir.path()),
                ["mine", "of another container"]
            );
        }
        drop(held);
        drop(mine);
        assert!(RunMark::running(dir.path()).is_empty());
        assert!(!elsewhere.exists(), "one that nobody holds is removed");
    }

    /// A command whose record cannot be made runs all the same, and where its records would be stands that it has none (ER-33).
    #[cfg(unix)]
    #[test]
    fn a_command_whose_record_cannot_be_made_leaves_a_note_where_the_records_would_be() {
        let dir = tempfile::tempdir().unwrap();
        let (mut cfg, _) = crate::config::Config::from_env(&|_| None, &crate::places::Host::none());
        cfg.root = dir.path().to_path_buf();
        cfg.record = true;
        let clock: Arc<dyn crate::clock::Clock> =
            Arc::new(crate::clock::FakeClock::at_secs(1_800_000_000));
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
        let trace = Id::new("r-1").unwrap();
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
            Arc::new(OsProcs),
            Arc::new(crate::machine::FakeLoad::new(1.0)),
            Arc::new(crate::log::Logger::new("r-1".into(), 1, clock, None, false)),
            std::process::id(),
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

    /// The secret stands across the beginning of what is shown, and across the beginning of what is kept at all.
    #[test]
    fn the_tail_of_the_errors_is_masked_before_it_is_cut() {
        let value = ["quiet", "Harbour", "of", "72"].concat();
        let secrets = Secrets::of([("NAS_PASSWORD".to_string(), value.clone())]);
        let all = TAIL_BYTES + TAIL_BEFORE;
        for (behind, before) in [(TAIL_BYTES - 9, 100), (TAIL_BYTES - 9, all), (all - 9, all)] {
            let mut said = [
                vec![b'.'; before],
                value.clone().into_bytes(),
                vec![b'x'; behind],
            ]
            .concat();
            said.drain(..said.len().saturating_sub(all));
            let tail = safe_tail(&said, &secrets);
            assert!(tail.as_str().ends_with("xxx"), "{behind} {before}");
            for from in 0..value.len() - 4 {
                assert!(
                    !tail.as_str().contains(&value[from..from + 4]),
                    "{behind} {before}: {}",
                    &tail.as_str()[..40]
                );
            }
        }
    }

    /// Many hidden values make the text shorter than what is shown, so the beginning of what is kept would come into view.
    #[test]
    fn a_tail_full_of_secrets_does_not_show_the_half_one_it_begins_with() {
        let value = ["quiet", "Harbour", "of", "72"].concat();
        let secrets = Secrets::of([("NAS_PASSWORD".to_string(), value.clone())]);
        let mut said = format!("{value} ").repeat(2000).into_bytes();
        let all = TAIL_BYTES + TAIL_BEFORE;
        said.drain(..said.len() - all);
        assert!(
            !said.starts_with(value.as_bytes()),
            "it begins inside a value"
        );
        let tail = safe_tail(&said, &secrets);
        assert!(
            !tail.as_str().contains("72 ")
                && !tail.as_str().starts_with(|c: char| c.is_alphanumeric()),
            "{tail}"
        );
    }

    #[test]
    fn a_known_value_of_no_shape_is_not_in_the_tail() {
        let value = ["quiet", "Harbour", "72"].concat();
        let secrets = Secrets::of([("NAS_PASSWORD".to_string(), value.clone())]);
        let tail = safe_tail(
            format!("could not sign in as {value}\nend").as_bytes(),
            &secrets,
        );
        assert_eq!(tail.as_str(), "could not sign in as ***\nend");
    }

    use crate::procs::OsProcs;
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
        let dir = tempfile::tempdir().unwrap();
        let (mut cfg, _) = crate::config::Config::from_env(&|_| None, &crate::places::Host::none());
        cfg.root = dir.path().to_path_buf();
        let clock: Arc<dyn crate::clock::Clock> = Arc::new(crate::clock::SystemClock);
        let said = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&said);
        let h = Session::new(
            cfg,
            Arc::clone(&clock),
            Arc::new(OsProcs),
            Arc::new(crate::machine::FakeLoad::new(1.0)),
            Arc::new(crate::log::Logger::new("r-1".into(), 1, clock, None, false)),
            std::process::id(),
            Arc::new(move |m: &str| kept.lock().unwrap().push(m.into())),
        );
        let path = dir.path().join("20261223T000000.000Z-sh.log");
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

    #[cfg(unix)]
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
            None,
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
            None,
        );
        drop(go);
        assert_eq!((over.end.exit, over.by), (143, Some(By::Stop(15))));
        // Which bound ended the wait for the disk says that the stop was heard, not the clock: how long the buffer takes to fill is the
        // machine's matter. A run that was not let go waits for the disk until that "took nothing".
        let said = said.lock().unwrap().join("\n");
        assert!(
            said.contains("the run was stopped before the disk had taken it"),
            "{said}"
        );
        paddock_testkit::wait::wait_until("everything it started is gone", || {
            paddock_proc::processes_mentioning(&mark).is_empty()
        });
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
        };
        for piece in said.chunks(8192) {
            passed.err(piece).unwrap();
            passed.out(b"no error").unwrap();
        }
        let kept = passed.tail.unwrap().into_inner().unwrap();
        assert_eq!(kept.len(), TAIL_BYTES + TAIL_BEFORE);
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
            h.procs,
            h.load,
            h.log,
            h.pid,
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
            None,
        );
        assert_eq!(over.end.exit, 0);
        let (mut folders, mut text) = (vec![capture::record_of(log.path())], String::new());
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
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
