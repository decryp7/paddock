//! A whole `run`: the command with its output, limits, log and record; every phase timed and logged.

use crate::capture::{self, RunLog, Stream};
use crate::exit::{self, describe_exit, tail_text as tail_of};
use crate::hang::{HangWatch, Verdict};
use crate::launch::{By, Observer, Record, TURN};
use crate::log::Field;
use crate::programs::Id;
use crate::safe::{Argv, Safe};
use crate::session::{Request, Session};
use crate::status::Event;
use crate::timefmt::clock_text;
use paddock_proc::{
    ProcessId, RunState, command, kill_tree, lower_priority, run_state, tree_progress,
};
#[cfg(unix)]
use std::io::IsTerminal;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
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
    let Ended { code, desc, .. } = exec(h, args, opts, stop, true, run_log);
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

/// Says a failure once: the one `::error::` annotation in CI, a plain line otherwise.
pub fn announce(
    secrets: &crate::mask::Secrets,
    run_id: &str,
    log: Option<&std::path::Path>,
    code: i32,
    cause: &str,
    next: &str,
) {
    let line = secrets.own(&failure_line(run_id, log, code, cause, next));
    if ci() {
        eprintln!("::error::{line}");
    } else {
        eprintln!("run: {line}");
    }
}

fn ci_error(h: &Session, code: i32, cause: &str, next: &str) {
    announce(
        &h.cfg.secrets,
        h.log.run_id(),
        h.log.file().map(std::path::PathBuf::as_path),
        code,
        cause,
        next,
    );
}

fn ms(a: Instant) -> u64 {
    u64::try_from(a.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// What follows the step's name in the line a step prints when it starts: the push gate reads it to know that its step runs.
pub const STARTED_AT_ONCE: &str = " starts at once (no queue)";

/// The run's id in a status file: its pid and agent name, so two runs never share one.
fn status_id(h: &Session, name: &Safe) -> String {
    format!("{}-{name}", h.pid)
}

fn now_ms(h: &Session) -> u64 {
    h.clock.now_micros() / 1000
}

/// Appends `event` to the caller's status file ([`crate::status`]); nothing when it named none.
fn status_event(h: &Session, event: Event) {
    if let Some(path) = &h.cfg.status_file {
        crate::status::append(path, &event);
    }
}

/// Available memory under which a step that starts at once says so (MiB; decision 584 of 2026-12-17: it warns and never refuses).
pub const LOW_MEMORY_MB: u64 = 8 * 1024;

/// A step that runs, written down as a file `<root>/running/<pid>.<start>` so the next step can count how many run at
/// that moment. By identity (pid plus start time, rule 53): the file of a step that ended without removing it is not counted and is
/// removed by whoever counts. Removed when the step ends.
#[derive(Debug)]
pub struct RunMark(std::path::PathBuf);

impl RunMark {
    fn make(root: &std::path::Path) -> Option<RunMark> {
        let id = paddock_proc::ProcessId::of(std::process::id())?;
        let dir = root.join("running");
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join(format!("{}.{}", id.pid(), id.started().as_micros()));
        std::fs::write(&path, b"").ok()?;
        Some(RunMark(path))
    }

    /// How many steps run now: the files whose process is confirmed running; a file whose process is confirmed gone is removed.
    fn running(root: &std::path::Path) -> usize {
        let Ok(dir) = std::fs::read_dir(root.join("running")) else {
            return 0;
        };
        let mut n = 0;
        for e in dir.filter_map(Result::ok) {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some((pid, at)) = name
                .split_once('.')
                .and_then(|(p, a)| Some((p.parse::<u32>().ok()?, a.parse::<u64>().ok()?)))
            else {
                continue;
            };
            let id = paddock_proc::ProcessId::new(pid, paddock_proc::StartTime::from_micros(at));
            if id.confirmed_running() {
                n += 1;
            } else if id.has_ended() {
                let _ = std::fs::remove_file(e.path());
            }
        }
        n
    }
}

impl Drop for RunMark {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Starts a step: at once, whatever the machine does. The caller's status file ([`crate::status`]) gets its events, the log what the machine
/// had at that moment. The answer is the step's entry in the folder of running steps, removed when it is dropped.
pub fn begin(h: &Session, req: &Request) -> Option<RunMark> {
    let id = status_id(h, &req.name);
    status_event(
        h,
        Event::Queued {
            id: id.clone(),
            agent: req.name.to_string(),
            at_ms: now_ms(h),
        },
    );
    (h.say)(&format!("{}{STARTED_AT_ONCE}", req.name));
    // A start is judged by what the machine had when each step started: the available memory and
    // the number of steps running (this one included), in the log record; under 8 GiB also one warning. Never a refusal.
    let mark = RunMark::make(&h.cfg.root);
    let running = RunMark::running(&h.cfg.root);
    let memory = h.load.available_memory_mb();
    h.log.info(
        "run.run",
        "admitted at once",
        &[
            ("Agent", Field::from(&req.name)),
            ("AvailableMemoryMb", Field::from(memory)),
            ("RunningSteps", Field::from(running)),
            ("Load", Field::from(h.own(&load_now(h)))),
        ],
    );
    if let Some(mb) = memory.filter(|m| *m < LOW_MEMORY_MB) {
        let msg = format!(
            "::warning::run: {} starts with {:.1} GiB of memory available (under {} GiB) and {running} heavy steps running; it is not held back",
            req.name,
            mb as f64 / 1024.0,
            LOW_MEMORY_MB / 1024
        );
        (h.say)(&msg);
        h.log.warn(
            "run.memory",
            "low memory at the start of a step",
            &[
                ("AvailableMemoryMb", Field::from(mb)),
                ("RunningSteps", Field::from(running)),
                ("LimitMb", Field::from(LOW_MEMORY_MB)),
            ],
        );
    }
    status_event(
        h,
        Event::Admitted {
            id,
            queued_secs: 0.0,
            at_ms: now_ms(h),
        },
    );
    mark
}

/// The load averages as text.
fn load_now(h: &Session) -> String {
    h.load
        .load()
        .map_or_else(|| "unknown".into(), crate::machine::load_text)
}

/// Runs `args`. Returns the exit code.
pub fn run(h: &Session, req: Request, args: &Argv, opts: RunOpts, stop: Stop<'_>) -> i32 {
    let name = req.name.clone();
    h.log.info(
        "run.run",
        "run starts",
        &[
            ("Agent", Field::from(&name)),
            ("Command", Field::from(&req.cmdline)),
            ("Cwd", Field::from(&req.cwd)),
            ("Root", Field::from(h.own(&h.cfg.root.to_string_lossy()))),
        ],
    );
    let _mark = begin(h, &req);
    let run_log = open_run_log(h, &name, args);
    run_into(h, &req, args, opts, stop, run_log)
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

/// [`run`] with its log open.
fn run_into(
    h: &Session,
    req: &Request,
    args: &Argv,
    opts: RunOpts,
    stop: Stop<'_>,
    run_log: Option<Arc<RunLog>>,
) -> i32 {
    let name = &req.name;
    let t2 = h.now();
    let t_run = Instant::now();
    let Ended {
        code,
        desc,
        tail,
        hung,
        quiet_max,
    } = exec(h, args, opts, stop, false, run_log.clone());
    let ran = h.now().saturating_sub(t2);
    let held = run_log.as_ref().map_or(Duration::ZERO, |l| l.held());
    status_event(
        h,
        Event::Done {
            id: status_id(h, name),
            ran_secs: t_run.elapsed().as_secs_f64(),
            code,
            at_ms: now_ms(h),
        },
    );
    let summary = h.own(&format!(
        "run: {name} summary: exit {code}, {:.1} s, {}{}{}",
        t_run.elapsed().as_secs_f64(),
        if hung { "hung" } else { "ran" },
        held_words(held),
        run_log
            .as_ref()
            .map_or(String::new(), |l| format!("; log {}", l.path().display()))
    ));
    (h.say)(summary.as_str().trim_start_matches("run: "));
    let end = crate::capture::RunEnd {
        exit: code,
        seconds: t_run.elapsed().as_secs_f64(),
        hung,
        class: Some(crate::quiet::classify(args.raw()).name().to_string()),
        quiet_max_secs: quiet_max,
        held_secs: Some(held.as_secs_f64()),
    };
    if let Some(l) = &run_log {
        // The one final record `./dev wait --run` reads (user decision 422): last in the log, written once.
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
    // The caller's own copy of it (`DEVKIT_RUN_END_FILE`): how a caller learns "hung" without reading a line.
    if let Some(p) = &h.cfg.end_file {
        crate::capture::write_end_file(p, &end);
    }
    // A row that passed teaches the history how long it takes (a failure is not its usual time).
    if code == 0
        && let Some(row) = &req.row
        && let Err(e) = crate::history::History::of(&h.cfg).record(
            row,
            t_run.elapsed().saturating_sub(held).as_secs_f64(),
            h.now(),
        )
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
    code
}

/// The longest command line in the log.
pub const MAX_CMD: usize = 500;
/// The longest masked command line in a record that stays on this machine (decision 1677 of 2026-12-23).
const LOCAL_CMD: usize = 1000;
/// How often the machine's state is written into such a record.
const SAMPLE: Duration = Duration::from_secs(5);

/// The record of a command on this machine, beside its run log. `None` when it is off or cannot be made: the command runs without.
fn observer(h: &Session, args: &Argv, log: &RunLog) -> Option<Observer> {
    if !h.cfg.record {
        return None;
    }
    let of = |k: &str| crate::boot::env_get(k);
    let made = Id::new(h.log.run_id())
        .ok_or_else(|| "the run's id cannot name a folder".to_string())
        .and_then(|trace| {
            let record = Record {
                folder: capture::record_of(log.path()),
                trace,
                parent: crate::launch::parent(of),
                job: None,
                sample: SAMPLE,
                // Every name may stand here: the record stays on this machine.
                listed: Arc::new(|_| true),
                key: None,
                local: Some(h.cfg.secrets.command(args).cut(LOCAL_CMD)),
            };
            Observer::new(record, &args.raw()[0])
        });
    made.inspect_err(|why| {
        h.log.warn(
            "run.record",
            h.own(&format!("this command is not recorded: {why}")),
            &[],
        );
    })
    .ok()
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
    /// Ended by the hang detector.
    hung: bool,
    /// The longest stretch with no output and no CPU change, in seconds; `None` when the CPU could not be read (not measured).
    quiet_max: Option<f64>,
}

/// Copies one output pipe of the command to `run`'s own stream and the run log, counting the bytes (the hang detector's output
/// signal) and keeping the stderr tail when asked. The log is last: it is the one that can hold the output up.
fn pump(
    mut from: impl Read + Send + 'static,
    mut screen: impl Write + Send + 'static,
    stream: Stream,
    log: Option<Arc<RunLog>>,
    bytes: Arc<AtomicU64>,
    tail: Option<Arc<Mutex<Vec<u8>>>>,
    open: Arc<AtomicUsize>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        while let Ok(n) = from.read(&mut buf) {
            if n == 0 {
                break;
            }
            let chunk = &buf[..n];
            let _ = screen.write_all(chunk);
            let _ = screen.flush();
            bytes.fetch_add(n as u64, Ordering::SeqCst);
            if let Some(t) = &tail
                && let Ok(mut t) = t.lock()
            {
                t.extend_from_slice(chunk);
                let over = t.len().saturating_sub(TAIL_BYTES + TAIL_BEFORE);
                t.drain(..over);
            }
            if let Some(l) = &log {
                l.write(stream, chunk);
            }
        }
        open.fetch_sub(1, Ordering::SeqCst);
    })
}

fn held(log: &Option<Arc<RunLog>>) -> Duration {
    log.as_ref().map_or(Duration::ZERO, |l| l.held())
}

/// The command is being ended: its output waits for no disk any more.
fn let_go(log: &Option<Arc<RunLog>>) {
    if let Some(l) = log {
        l.let_go();
    }
}

/// Starts the command and waits for it.
fn exec(
    h: &Session,
    args: &Argv,
    opts: RunOpts,
    stop: Stop<'_>,
    nested: bool,
    run_log: Option<Arc<RunLog>>,
) -> Ended {
    // Set once the wait loop has ended; every later way out of this function carries it.
    let quiet_cell: std::cell::Cell<Option<f64>> = std::cell::Cell::new(None);
    let ended = |code: i32, desc: String, tail: Option<Safe>| Ended {
        quiet_max: quiet_cell.get(),
        code,
        desc,
        tail,
        hung: false,
    };
    let words = args.raw();
    let mut cmd = command(&words[0]);
    cmd.args(&words[1..]);
    for (name, value) in &h.cfg.set {
        cmd.env(name, value);
    }
    // The correlation id travels to the command, so its own logs can be matched to this run.
    cmd.env(crate::programs::RUN_ID_VAR, h.log.run_id());
    // The end file is this run's: a `run` the command starts never writes it.
    cmd.env_remove(crate::capture::END_FILE_VAR);
    // A `run` of this command is a part of this step (run_nested); a nested run passes on the marker it was given.
    if !nested {
        let held = format!("{}:{}", h.log.run_id(), h.pid);
        cmd.env(HELD_VAR, &held);
    }
    // No thread or job number is set for the step (user decisions 605 to 607, 613, 652): every tool uses its own default, the operating
    // system shares the machine, and a variable the caller set reaches the command as it is (ER-47).
    // The prompt policy (ER-47, named: paddock_env::command::no_prompts): no standard input and no toolchain auto-install, so a
    // tool that asks "install X? [Y/n]" cannot hang for hours (cargo llvm-cov did, 2026-11-20). DEVKIT_RUN_STDIN=inherit opts in.
    paddock_env::command::no_prompts(&mut cmd);
    if h.cfg.stdin_inherit {
        cmd.stdin(Stdio::inherit());
    }
    // `--low`: nice 10 (below normal on Windows), children inherit it. Nothing else lowers a step (user decision 584: normal priority).
    let low = opts.low;
    if low {
        lower_priority(&mut cmd);
    }
    #[cfg(unix)]
    if !std::io::stdin().is_terminal() {
        use std::os::unix::process::CommandExt;
        // Its own process group, so a stop reaches the whole tree (a terminal user keeps Ctrl-C going straight to the command).
        #[expect(
            clippy::disallowed_methods,
            reason = "`run` waits for the command and ends its group"
        )]
        cmd.process_group(0);
    }
    let observer = run_log.as_ref().and_then(|l| observer(h, args, l));
    if let Some(o) = &observer {
        o.tell(&mut cmd);
    }
    // Both streams are pipes: `run` copies them to its own and to the run log, and counts them for the hang detector.
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let code = if e.kind() == std::io::ErrorKind::NotFound {
                exit::NOT_FOUND
            } else {
                exit::NOT_RUNNABLE
            };
            if let Some(o) = observer {
                o.discard();
            }
            let msg = format!("cannot run '{}': {e}", h.own(&words[0]));
            (h.say)(&format!("run: {msg}"));
            if let Some(l) = &run_log {
                l.note(&h.own(&format!("run: {msg}")));
            }
            return ended(code, msg, None);
        }
    };
    if low {
        // Unix: through the held child, right after the start (no fork window); Windows lowered it with the creation flags.
        paddock_proc::lower_spawned(&child);
    }
    let tail = Arc::new(Mutex::new(Vec::<u8>::new()));
    let bytes = Arc::new(AtomicU64::new(0));
    let open = Arc::new(AtomicUsize::new(0));
    let mut pumps = Vec::new();
    let log_arc = run_log.clone();
    if let Some(out) = child.stdout.take() {
        open.fetch_add(1, Ordering::SeqCst);
        pumps.push(pump(
            out,
            std::io::stdout(),
            Stream::Out,
            log_arc.clone(),
            Arc::clone(&bytes),
            None,
            Arc::clone(&open),
        ));
    }
    if let Some(err) = child.stderr.take() {
        open.fetch_add(1, Ordering::SeqCst);
        let t = h.cfg.stderr_tail.then(|| Arc::clone(&tail));
        pumps.push(pump(
            err,
            std::io::stderr(),
            Stream::Err,
            log_arc,
            Arc::clone(&bytes),
            t,
            Arc::clone(&open),
        ));
    }
    let id = ProcessId::of(child.id());
    h.log.info(
        "run.run",
        "command started",
        &[("ChildPid", Field::from(child.id()))],
    );
    let class = crate::quiet::classify(args.raw());
    let observing = match (observer, id) {
        (Some(o), Some(root)) => {
            let title = crate::programs::Title::given(Some(
                &run_log.as_ref().map_or_else(String::new, |l| l.agent()),
            ));
            Some(o.start(root, title, class.work(), Arc::clone(&bytes)))
        }
        (Some(o), None) => {
            o.discard();
            None
        }
        (None, _) => None,
    };
    let mut stopped: Option<i32> = None;
    let mut deadline: Option<Instant> = None;
    let run_end = opts.run_max.map(|m| Instant::now() + m);
    let mut over_run = false;
    let t_start = Instant::now();
    let since_start = || u64::try_from(t_start.elapsed().as_micros()).unwrap_or(u64::MAX);
    // Always watched: with a limit it ends a hung command, without one it only measures the longest quiet stretch (decision 411).
    let mut hang = Some(match opts.stall {
        Some(d) => HangWatch::new(d, since_start()),
        None => HangWatch::measuring(since_start()),
    });
    let mut hung = false;
    let mut hang_noted = false;
    if hang.is_some() && id.is_none() {
        // No identity, no CPU reading (and nothing to end by): the detector is not measured, never a silent pass (ER-33).
        hang = None;
        if opts.stall.is_some() {
            let msg = "--stall: the command's start time cannot be read, so its CPU time cannot be either; the hang detector is off for this run";
            (h.say)(msg);
            h.log.warn("run.hang", msg, &[]);
        }
    }
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => {}
            Err(_) => break None,
        }
        if stopped.is_none()
            && let Some(code) = stop()
        {
            stopped = Some(code);
            h.log.warn(
                "run.run",
                "stop requested: ending the command and everything it started",
                &[("ExitCode", Field::from(code))],
            );
            let_go(&run_log);
            if let Some(id) = id {
                let _ = kill_tree(id);
            }
            deadline = Some(Instant::now() + Duration::from_secs(10));
        }
        if !over_run
            && stopped.is_none()
            && run_end.is_some_and(|e| Instant::now() >= e + held(&run_log))
        {
            over_run = true;
            let msg = format!(
                "run limit: the command ran {} s; ending it and everything it started",
                opts.run_max.map_or(0, |m| m.as_secs())
            );
            (h.say)(&msg);
            h.log.warn("run.run", h.own(&msg), &[]);
            let_go(&run_log);
            if let Some(id) = id {
                let _ = kill_tree(id);
            }
            deadline = Some(Instant::now() + Duration::from_secs(10));
        }
        if let Some(w) = hang.as_mut()
            && run_log.as_ref().is_some_and(|l| l.holds())
        {
            // It may stand still because of us.
            w.touch(since_start());
        } else if !hung
            && !over_run
            && stopped.is_none()
            && let (Some(w), Some(id)) = (hang.as_mut(), id)
        {
            let now = since_start();
            match w.observe(now, bytes.load(Ordering::SeqCst), || tree_progress(id)) {
                // `run` sets no spin check (HangWatch::spinning), so a watch here never says Spinning.
                Verdict::Alive | Verdict::Spinning(_) => {}
                Verdict::NotMeasured => {
                    if !hang_noted && opts.stall.is_some() {
                        hang_noted = true;
                        let msg = "--stall: the CPU time and I/O of the command's processes cannot be read now; \
                                   the hang detector waits (unknown is never idle)";
                        (h.say)(msg);
                        h.log.warn("run.hang", msg, &[]);
                    }
                }
                #[expect(
                    clippy::disallowed_methods,
                    reason = "a production read after the event that settles it: the hang verdict means the whole --stall window passed with no output and no CPU, and a stop lasts until the command is resumed, so the read follows the window instead of racing a change; it only excuses a paused command (App Tamer) and any other state ends it, as before"
                )]
                Verdict::Hung(quiet) => {
                    if run_state(id) == RunState::Stopped {
                        // Paused by a signal or the OS (App Tamer): not stuck, it goes on when resumed.
                        w.touch(now);
                        h.log.info(
                            "run.hang",
                            "quiet, but the command is stopped (paused), not hung",
                            &[],
                        );
                    } else {
                        hung = true;
                        let limit = opts.stall.map_or(0.0, |d| d.as_secs_f64());
                        let msg = format!(
                            "hung: no output, CPU or I/O for {limit} s (class {}, default {} s, {}); ending the command and everything it started",
                            class.name(),
                            crate::quiet::default_limit(class).as_secs(),
                            crate::quiet::BASIS
                        );
                        (h.say)(&msg);
                        h.log.warn(
                            "run.hang",
                            h.own(&msg),
                            &[
                                ("QuietSeconds", Field::from(quiet.as_secs_f64())),
                                ("StallSeconds", Field::from(limit)),
                                ("Class", Field::from(class.name())),
                                ("OutputBytes", Field::from(bytes.load(Ordering::SeqCst))),
                            ],
                        );
                        if let Some(l) = &run_log {
                            l.note(&h.own(&format!("run: {msg}")));
                        }
                        let_go(&run_log);
                        // By the identity `run` holds (pid plus start time, rule 53): its group, then each process of its tree.
                        let _ = kill_tree(id);
                        deadline = Some(Instant::now() + Duration::from_secs(10));
                    }
                }
            }
        }
        if deadline.is_some_and(|d| Instant::now() >= d) {
            let _ = child.kill();
            deadline = None;
        }
        std::thread::sleep(TURN);
    };
    quiet_cell.set(
        hang.as_ref()
            .map(|w| w.longest_quiet(since_start()).as_secs_f64()),
    );
    if let Some(o) = observing {
        o.held(held(&run_log));
        let by = match stopped {
            Some(code) => By::Stop(code),
            None if hung || over_run => By::Limit,
            None => By::Itself,
        };
        if let Err(why) = o.finish(status, by) {
            h.log.warn(
                "run.record",
                h.own(&format!("the record of this command is not whole: {why}")),
                &[],
            );
        }
    }
    // The command ended, but a background process it started may still hold an output pipe open. Never wait for that
    // for long: give the pipes `drain` to run dry, keep watching for a stop request, then leave the readers behind.
    let closed = || open.load(Ordering::SeqCst) == 0;
    if !pumps.is_empty() {
        if !closed() {
            h.log.info(
                "run.run",
                "command exited; draining its output",
                &[("DrainMs", Field::from(h.cfg.drain.as_millis() as u64))],
            );
        }
        let end = Instant::now() + h.cfg.drain;
        // What the disk still holds up comes from the command itself, not from somebody it left behind.
        let holds = || run_log.as_ref().is_some_and(|l| l.holds());
        while !closed() && (Instant::now() < end || holds()) {
            if stopped.is_none()
                && let Some(code) = stop()
            {
                stopped = Some(code);
                let_go(&run_log);
                h.log.warn(
                    "run.run",
                    "stop requested while draining the command's output",
                    &[("ExitCode", Field::from(code))],
                );
                break;
            }
            std::thread::sleep(TURN);
        }
        if closed() {
            for p in pumps {
                let _ = p.join();
            }
        } else {
            h.log.warn(
                "run.run",
                "the output is still held open by a process the command left running; not waiting for it",
                &[],
            );
        }
    }
    let tail_str = tail
        .lock()
        .ok()
        .map(|t| safe_tail(&t, &h.cfg.secrets))
        .filter(|t| !t.as_str().is_empty());
    if let Some(code) = stopped {
        return ended(code, "stopped by a signal to `run`".into(), tail_str);
    }
    if hung {
        let limit = opts.stall.map_or(0.0, |d| d.as_secs_f64());
        return Ended {
            code: exit::HUNG,
            desc: format!(
                "hung: no output, CPU or I/O for {limit} s (class {}, {}), so it was ended",
                class.name(),
                crate::quiet::BASIS
            ),
            tail: tail_str,
            hung: true,
            quiet_max: quiet_cell.get(),
        };
    }
    if over_run {
        let m = opts.run_max.map_or(0, |m| m.as_secs());
        return ended(
            exit::RUN_LIMIT,
            format!("ended after the run limit of {m} s"),
            tail_str,
        );
    }
    let Some(status) = status else {
        return ended(1, "could not wait for the command".into(), tail_str);
    };
    #[cfg(unix)]
    let sig = std::os::unix::process::ExitStatusExt::signal(&status);
    #[cfg(not(unix))]
    let sig = None;
    let (code, desc) = describe_exit(status.code(), sig);
    ended(code, desc, if code == 0 { None } else { tail_str })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mask::Secrets;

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
        cfg.end_file = Some(dir.path().join("end.json"));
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
            dir,
            h,
            said,
            log,
            go,
        } = held_run();
        let stall = Duration::from_millis(300);
        let opts = RunOpts {
            stall: Some(stall),
            ..RunOpts::default()
        };
        let look = Arc::clone(&log);
        let disk = std::thread::spawn(move || {
            paddock_testkit::wait::wait_until("held for longer than the limit", || {
                look.held() > 4 * stall
            });
            drop(go);
        });
        let code = run_into(
            &h,
            &request(),
            &talks_much("held"),
            opts,
            &|| None,
            Some(Arc::clone(&log)),
        );
        disk.join().unwrap();
        let said = said.lock().unwrap().join("\n");
        assert_eq!(code, 0, "{said}");
        assert!(
            said.contains("; the log's disk held this command for 1 s"),
            "{said}"
        );
        assert!(!said.contains("not in the run log"), "{said}");
        let end = capture::read_end_of(&dir.path().join("end.json")).unwrap();
        assert!(end.held_secs.is_some_and(|s| s > 1.0), "{end:?}");
        assert!(
            end.quiet_max_secs.is_none_or(|q| q < 1.0),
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
            dir, h, log, go, ..
        } = held_run();
        let mark = dir.path().to_string_lossy().into_owned();
        let look = Arc::clone(&log);
        let stop = move || look.holds().then_some(143);
        let begun = Instant::now();
        let args = talks_much(&mark);
        let code = run_into(
            &h,
            &request(),
            &args,
            RunOpts::default(),
            &stop,
            Some(Arc::clone(&log)),
        );
        let took = begun.elapsed();
        drop(go);
        assert_eq!(code, 143);
        assert!(
            took < Duration::from_secs(9),
            "{took:?}: it waited for the disk"
        );
        paddock_testkit::wait::wait_until("everything it started is gone", || {
            paddock_proc::processes_mentioning(&mark).is_empty()
        });
    }

    /// The person at the screen has read a line before the log makes its writer wait.
    #[test]
    fn the_screen_gets_a_piece_before_the_log_holds_it_up() {
        #[derive(Clone, Default)]
        struct Screen(Arc<Mutex<u64>>);
        impl Write for Screen {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                *self.0.lock().unwrap() += bytes.len() as u64;
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        /// Counts what was read.
        struct Endless(Arc<AtomicU64>);
        impl Read for Endless {
            fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
                if self.0.load(Ordering::SeqCst) > 80_000_000 {
                    return Ok(0);
                }
                to.fill(b'y');
                self.0.fetch_add(to.len() as u64, Ordering::SeqCst);
                Ok(to.len())
            }
        }
        let Held { log, go, .. } = held_run();
        let (screen, read) = (Screen::default(), Arc::new(AtomicU64::new(0)));
        let open = Arc::new(AtomicUsize::new(1));
        let counted = Arc::new(AtomicU64::new(0));
        let thread = pump(
            Endless(Arc::clone(&read)),
            screen.clone(),
            Stream::Out,
            Some(Arc::clone(&log)),
            Arc::clone(&counted),
            None,
            open,
        );
        paddock_testkit::wait::wait_until("the log holds the output", || log.holds());
        let (shown, taken) = (*screen.0.lock().unwrap(), read.load(Ordering::SeqCst));
        assert!(taken < 80_000_000, "it is held in the middle");
        assert_eq!((shown, counted.load(Ordering::SeqCst)), (taken, taken));
        drop(go);
        thread.join().unwrap();
    }

    /// Only the end of the errors is kept in memory, however much a command says.
    #[test]
    fn the_pump_keeps_the_end_of_the_errors_and_no_more() {
        let said: Vec<u8> = (0..100_000u32)
            .flat_map(|n| (n as u8).to_le_bytes())
            .collect();
        let tail = Arc::new(Mutex::new(Vec::new()));
        pump(
            std::io::Cursor::new(said.clone()),
            std::io::sink(),
            Stream::Err,
            None,
            Arc::default(),
            Some(Arc::clone(&tail)),
            Arc::new(AtomicUsize::new(1)),
        )
        .join()
        .unwrap();
        let kept = tail.lock().unwrap();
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
        let code = run_into(
            &h,
            &request(),
            &args,
            RunOpts::default(),
            &|| None,
            Some(Arc::clone(&log)),
        );
        assert_eq!(code, 0);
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
