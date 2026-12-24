//! A whole `run`: home guard, queue, take, load gate, the command, release; every phase timed and logged.

use crate::capture::{self, RunLog, Stream};
use crate::exit::{self, describe_exit, tail_text as tail_of};
use crate::hang::{HangWatch, Verdict};
use crate::launch::{By, Observer, Record};
use crate::lock::{Acquirer, Poll, Request, Throttle};
use crate::log::Field;
use crate::programs::Id;
use crate::safe::{Argv, Safe};
use crate::status::Event;
use crate::timefmt::clock_text;
use paddock_proc::queue_stall::StallClock;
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
#[derive(Debug, Clone, Copy)]
pub struct RunOpts {
    /// Wait for the load gate after taking the lock.
    pub gate: bool,
    /// Run the command at lower priority.
    pub low: bool,
    /// Give up with [`exit::QUEUE_LIMIT`] when no slot was taken (queue and load gate included) within this long.
    pub queue_max: Option<Duration>,
    /// Give up with [`exit::QUEUE_LIMIT`] when the queue (or the load gate) made no progress for this long ([`paddock_proc::queue_stall`]): the
    /// wait is bounded by progress, not by its length, so a queue that keeps moving is waited for.
    pub queue_stall: Option<Duration>,
    /// End the command with [`exit::RUN_LIMIT`] once it has run this long (queue time is not counted).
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

/// The variable throttle hands the command it runs: `<run id>:<pid>` of the run that holds the slot. A throttle run that inherits it (a throttle
/// step of a command that is itself a heavy step: `./dev throttle -- ./dev gen check`) runs inside that slot instead of queuing for a
/// slot its own parent holds (ER-43: a waiter never holds the capacity the work it waits for needs).
pub const HELD_VAR: &str = "THROTTLE_HELD";

/// The holder a `THROTTLE_HELD` value names, when that process is still alive: `Some(text)` to run inside its slot, `None` to queue as
/// usual (no marker, a malformed one, or a holder that is gone: a marker left in a shell that outlived its run).
pub fn held_by(h: &Throttle, value: Option<&str>) -> Option<String> {
    held_by_procs(h.procs.as_ref(), value)
}

/// [`held_by`] over a process table alone: for a caller that decides before it has booted a [`Throttle`] (the shim's nested pass-through).
pub fn held_by_procs(procs: &dyn crate::procs::Procs, value: Option<&str>) -> Option<String> {
    let v = value?.trim();
    let (_, pid) = v.rsplit_once(':')?;
    let pid: u32 = pid.parse().ok()?;
    (!crate::procs::is_gone(procs, pid, crate::record::RecordedStart::Unknown))
        .then(|| v.to_string())
}

/// A run inside the slot an ancestor holds ([`HELD_VAR`]): no ticket, no queue, no load gate; the command runs with the same run
/// limit and stop handling as a normal run, and its exit code is passed on.
pub fn run_nested(
    h: &Throttle,
    name: &str,
    args: &Argv,
    opts: RunOpts,
    stop: Stop<'_>,
    outer: &str,
) -> i32 {
    (h.say)(&format!(
        "{name} runs inside the slot {outer} already holds ({HELD_VAR}): no second slot, no queue (ER-43)"
    ));
    h.log.info(
        "throttle.run",
        "nested run inside a held slot",
        &[
            ("Agent", Field::from(h.own(name))),
            ("HeldBy", Field::from(h.own(outer))),
            (
                "Command",
                Field::from(h.cfg.secrets.command(args).cut(MAX_CMD)),
            ),
        ],
    );
    let t = Instant::now();
    let run_log = open_run_log(h, name, args);
    let Ended { code, desc, .. } = exec(h, args, opts, stop, None, true, run_log);
    (h.say)(&format!(
        "{name} done rc={code} inside {outer}, ran {:.1} s",
        t.elapsed().as_secs_f64()
    ));
    if code != 0 {
        h.log.event(
            crate::log::Level::Error,
            "throttle.run",
            h.own(&format!("the nested command failed: {desc}")),
            &[("ExitCode", Field::from(code))],
        );
    }
    code
}

/// A declared light command that ran `secs` over its class limit ([`crate::gate::LIGHT_LIMIT_SECS`]) is said and logged: it is not
/// stopped (it may be a one-off), but never silent (ER-33). Returns whether it was over. Only with the queue on: a light command takes
/// a place in the quick lane, and without a queue there is no lane to take it from (user decision 584).
pub fn report_light_over(h: &Throttle, req: &Request, secs: f64) -> bool {
    if !h.cfg.queue || !crate::gate::light_over(req.light, secs) {
        return false;
    }
    (h.say)(&format!(
        "::warning::throttle: {} was declared light (class limit {} s) and ran {secs:.1} s: `{}`. Next: make it cheaper, or take it out of the light commands (tools/paddock-dev/src/light.rs) so it queues as a heavy step",
        req.name,
        crate::gate::LIGHT_LIMIT_SECS,
        req.cmdline
    ));
    h.log.warn(
        "throttle.light-over",
        "a light command ran over its class limit",
        &[
            ("Command", Field::from(&req.cmdline)),
            ("RanSeconds", Field::from(secs)),
            ("LimitSeconds", Field::from(crate::gate::LIGHT_LIMIT_SECS)),
        ],
    );
    true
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
        "throttle {} ({}) exit 0x{:08X}: {cause}. Next: {next}. (run {run_id}{log})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        code as u32
    )
}

/// Says a failure once: the one `::error::` annotation in CI, a plain line otherwise.
pub fn announce(run_id: &str, log: Option<&std::path::Path>, code: i32, cause: &str, next: &str) {
    let line = failure_line(run_id, log, code, cause, next);
    if ci() {
        eprintln!("::error::{line}");
    } else {
        eprintln!("throttle: {line}");
    }
}

fn ci_error(h: &Throttle, code: i32, cause: &str, next: &str) {
    announce(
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

/// What follows the step's name in the line a step prints when it starts without a queue (`<name> starts at once (no queue)`): the
/// push gate reads it, as it reads "holds the lock" for a queued step, to know the step left the queue.
pub const STARTED_AT_ONCE: &str = " starts at once (no queue)";

/// A slot taken: the holder's handle and what the wait cost.
pub struct Admitted<'a> {
    /// The slot, held until released or dropped; `None` when steps do not queue ([`crate::config::Config::queue`] off).
    pub acq: Option<Acquirer<'a>>,
    /// Seconds from the first ticket to the slot (queue and load gate).
    pub queued: f64,
    /// Whole seconds waited, as the lines say it.
    pub waited: u64,
    /// Epoch second the slot was taken.
    pub held_from: u64,
    /// Without a queue: this step's entry in the folder of running steps, removed when the step ends ([`RunMark`]).
    pub mark: Option<RunMark>,
}

/// Admission of one run: a ticket, the queue, the load gate and the slot, with every wait timed and logged and the queue limit, the queue
/// stall, a stop request and a lock that cannot be taken ending it with the exit code to leave with. The run itself ([`run`]) and a
/// participant that supervises its own command (the shim) both take their slot through it, so the rules are written once (ER-22).
pub fn admit<'a>(
    h: &'a Throttle,
    req: &Request,
    opts: &RunOpts,
    stop: Stop<'_>,
) -> Result<Admitted<'a>, i32> {
    // The caller's status file, when it named one (`THROTTLE_STATUS_FILE`): queued now, then admitted, or done without a slot.
    let id = status_id(h, &req.name);
    status_event(
        h,
        Event::Queued {
            id: id.clone(),
            agent: req.name.clone(),
            at_ms: now_ms(h),
        },
    );
    let admitted = if h.cfg.queue {
        admit_queue(h, req, opts, stop)
    } else {
        Ok(admit_at_once(h, req))
    };
    match admitted {
        Ok(a) => {
            status_event(
                h,
                Event::Admitted {
                    id,
                    queued_secs: a.queued,
                    at_ms: now_ms(h),
                },
            );
            Ok(a)
        }
        Err(code) => {
            status_event(
                h,
                Event::Done {
                    id,
                    ran_secs: 0.0,
                    code,
                    at_ms: now_ms(h),
                },
            );
            Err(code)
        }
    }
}

/// The run's id in a status file: its pid and agent name, so two runs never share one.
fn status_id(h: &Throttle, name: &str) -> String {
    format!("{}-{name}", h.pid)
}

fn now_ms(h: &Throttle) -> u64 {
    h.clock.now_micros() / 1000
}

/// Appends `event` to the caller's status file ([`crate::status`]); nothing when it named none.
fn status_event(h: &Throttle, event: Event) {
    if let Some(path) = &h.cfg.status_file {
        crate::status::append(path, &event);
    }
}

/// Available memory under which a step that starts at once says so (MiB; user decision 584: it warns and never refuses).
pub const LOW_MEMORY_MB: u64 = 8 * 1024;

/// A step that runs without a queue, written down as a file `<root>/running/<pid>.<start>` so the next step can count how many run at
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

/// The admission of a step when steps do not queue (user decision 584): at once, with no ticket, slot, load gate, weight or priority
/// marker made, and no wait to report. The line says so (never "waited 0 s").
fn admit_at_once<'a>(h: &'a Throttle, req: &Request) -> Admitted<'a> {
    let t = h.now();
    (h.say)(&format!("{}{STARTED_AT_ONCE}", req.name));
    h.alog(&format!(
        "{} started at once, no queue: {} (cwd {})",
        req.name, req.cmdline, req.cwd
    ));
    // Nothing waits for the machine now, so the trial is judged by what the machine had when each step started: the available memory and
    // the number of steps running (this one included), in the log record; under 8 GiB also one warning. Never a refusal.
    let mark = RunMark::make(&h.cfg.root);
    let running = RunMark::running(&h.cfg.root);
    let memory = h.load.available_memory_mb();
    h.log.info(
        "throttle.run",
        "admitted at once: no queue",
        &[
            ("Agent", Field::from(h.own(&req.name))),
            ("Queue", Field::from(false)),
            ("AvailableMemoryMb", Field::from(memory)),
            ("RunningSteps", Field::from(running)),
            ("Load", Field::from(h.own(&h.load_now()))),
        ],
    );
    if let Some(mb) = memory.filter(|m| *m < LOW_MEMORY_MB) {
        let msg = format!(
            "::warning::throttle: {} starts with {:.1} GiB of memory available (under {} GiB) and {running} heavy steps running; it is not held back",
            req.name,
            mb as f64 / 1024.0,
            LOW_MEMORY_MB / 1024
        );
        (h.say)(&msg);
        h.log.warn(
            "throttle.memory",
            "low memory at the start of a step",
            &[
                ("AvailableMemoryMb", Field::from(mb)),
                ("RunningSteps", Field::from(running)),
                ("LimitMb", Field::from(LOW_MEMORY_MB)),
            ],
        );
    }
    Admitted {
        acq: None,
        queued: 0.0,
        waited: 0,
        held_from: t,
        mark,
    }
}

/// The wait of [`admit`]: ticket, queue, load gate, slot.
fn admit_queue<'a>(
    h: &'a Throttle,
    req: &Request,
    opts: &RunOpts,
    stop: Stop<'_>,
) -> Result<Admitted<'a>, i32> {
    let name = req.name.clone();
    let mut acq = match Acquirer::new(h, req.clone()) {
        Ok(a) => a,
        Err(e) => {
            (h.say)(&e);
            h.log
                .event(crate::log::Level::Error, "throttle.run", h.own(&e), &[]);
            ci_error(
                h,
                exit::LOCK_NOT_TAKEN,
                &e,
                &format!("make {} writable or set THROTTLE_DIR", h.cfg.root.display()),
            );
            return Err(exit::LOCK_NOT_TAKEN);
        }
    };
    let q0 = h.clock.now_micros();
    let queued_secs = || h.clock.now_micros().saturating_sub(q0) as f64 / 1_000_000.0;
    let timing = |q: f64, r: f64| (h.say)(&format!("{name} timing queued {q:.1} s, ran {r:.1} s"));
    let over_queue_limit = || {
        opts.queue_max
            .is_some_and(|m| queued_secs() >= m.as_secs_f64())
    };
    let queue_limit = |what: &str| {
        let (q, max) = (
            queued_secs(),
            opts.queue_max.map_or(0.0, |m| m.as_secs_f64()),
        );
        let msg = format!(
            "{name} queue limit: no slot {what} within {max:.0} s, so the command never ran"
        );
        (h.say)(&msg);
        h.alog(&msg);
        timing(q, 0.0);
        h.log.event(
            crate::log::Level::Error,
            "throttle.run",
            h.own(&msg),
            &[
                ("QueuedSeconds", Field::from(q)),
                ("QueueMaxSeconds", Field::from(max)),
            ],
        );
        ci_error(
            h,
            exit::QUEUE_LIMIT,
            &format!(
                "no throttle slot within the queue limit of {max:.0} s (queued {q:.1} s); the command never ran"
            ),
            "the machine is busy with other agents' heavy steps: re-run when `throttle status` shows it free; this is not a pass",
        );
        exit::QUEUE_LIMIT
    };
    // A stalled queue ends the wait ([`paddock_proc::queue_stall`]): the same exit as the queue limit, but the line names who holds the slot and
    // for how long nothing moved, so a wrapper can tell a busy machine that keeps moving (waited for) from one that does not.
    let mut stall = opts
        .queue_stall
        .map(|d| StallClock::new(d, h.clock.now_micros()));
    let queue_stalled = |quiet: f64, holders: &str| {
        let q = queued_secs();
        let msg = format!(
            "{name} queue stalled: the queue made no progress for {quiet:.0} s (queued {q:.1} s, held by {holders}), so the command never ran"
        );
        (h.say)(&msg);
        h.alog(&msg);
        timing(q, 0.0);
        h.log.event(
            crate::log::Level::Error,
            "throttle.run",
            h.own(&msg),
            &[
                ("QueuedSeconds", Field::from(q)),
                ("QuietSeconds", Field::from(quiet)),
                ("HeldBy", Field::from(h.own(holders))),
            ],
        );
        ci_error(
            h,
            exit::QUEUE_LIMIT,
            &format!(
                "queue stalled: no progress for {quiet:.0} s, held by {holders} (queued {q:.1} s); the command never ran"
            ),
            "look at `throttle status` for the holder, and re-run when it moves; this is not a pass",
        );
        exit::QUEUE_LIMIT
    };
    // The load gate is waited for BEFORE a slot is taken (ER-43: a waiter never holds the capacity the work it waits for needs): a
    // run keeps its ticket and place while the load is high, and takes a slot only when the load lets it start. The gate is read once
    // more after the take, and a slot taken just as the load rose is given back.
    let gate_on = opts.gate && h.load.load().is_some();
    if opts.gate && !gate_on {
        (h.say)("load gate skipped: this platform has no load average");
        h.log.info(
            "throttle.gate",
            "load gate skipped: no load average on this platform",
            &[],
        );
    }
    let mut gate_logged = false;
    let mut gate_said = h.now();
    let mut gate_wait_start: Option<Instant> = None;
    let mut gate_waited = Duration::ZERO;
    loop {
        if over_queue_limit() {
            return Err(queue_limit("taken"));
        }
        if let Some(code) = stop() {
            h.log.warn(
                "throttle.run",
                "stopped while waiting for the lock",
                &[("ExitCode", Field::from(code))],
            );
            ci_error(
                h,
                code,
                "stopped by a signal while waiting for the lock",
                "run it again when you want the step",
            );
            return Err(code);
        }
        if gate_on && let Some(msg) = h.gate_closed() {
            gate_wait_start.get_or_insert_with(Instant::now);
            if let Some(sc) = stall.as_mut() {
                let view = acq.queue_view(opts.run_max);
                if let Some(quiet) = sc.observe(&view, h.clock.now_micros()) {
                    acq.release();
                    return Err(queue_stalled(quiet, &format!("the load gate ({msg})")));
                }
            }
            if !gate_logged {
                gate_logged = true;
                h.log.info(
                    "throttle.gate",
                    h.own(&format!("waiting: {msg}")),
                    &[
                        ("Load", Field::from(h.own(&h.load_now()))),
                        ("Threshold", Field::from(h.cfg.gate_load)),
                    ],
                );
            }
            if h.now().saturating_sub(gate_said) as f64 >= h.cfg.wait_log.as_secs_f64() {
                let w = h.now().saturating_sub(acq.t0());
                h.note_wait(&name, w, &msg);
                h.log.info(
                    "throttle.gate",
                    h.own(&format!("still waiting: {msg}")),
                    &[("Load", Field::from(h.own(&h.load_now())))],
                );
                gate_said = h.now();
            }
            if !h.nap(h.cfg.gate_poll, &|| stop().is_some()) {
                let code = stop().unwrap_or(130);
                h.log.warn(
                    "throttle.run",
                    "stopped at the load gate",
                    &[("ExitCode", Field::from(code))],
                );
                acq.release();
                ci_error(
                    h,
                    code,
                    "stopped by a signal at the load gate",
                    "run it again when the load is lower",
                );
                return Err(code);
            }
            continue;
        }
        if let Some(t) = gate_wait_start.take() {
            gate_waited += t.elapsed();
            h.log.info(
                "throttle.phase",
                "gate over",
                &[
                    ("Phase", Field::from("gate_wait")),
                    ("DurationMs", Field::from(gate_waited.as_millis() as u64)),
                ],
            );
        }
        match acq.poll() {
            Poll::Held => {
                if gate_on && h.gate_closed().is_some() {
                    // The load rose between the check and the take: the slot goes back, the run waits for the load again.
                    acq.step_back();
                    h.log.info(
                        "throttle.gate",
                        "took a slot as the load rose; gave it back",
                        &[],
                    );
                    continue;
                }
                break;
            }
            Poll::GaveUp(e) => {
                (h.say)(&e);
                h.log
                    .event(crate::log::Level::Error, "throttle.run", h.own(&e), &[]);
                ci_error(
                    h,
                    exit::LOCK_NOT_TAKEN,
                    &e,
                    &format!(
                        "check free disk and permissions of {}",
                        h.cfg.root.display()
                    ),
                );
                return Err(exit::LOCK_NOT_TAKEN);
            }
            Poll::Waiting => {
                if let Some(sc) = stall.as_mut() {
                    let view = acq.queue_view(opts.run_max);
                    if let Some(quiet) = sc.observe(&view, h.clock.now_micros()) {
                        return Err(queue_stalled(quiet, &view.holders_text()));
                    }
                }
                if !h.nap(h.cfg.poll, &|| stop().is_some()) {
                    let code = stop().unwrap_or(130);
                    h.log.warn(
                        "throttle.run",
                        "stopped while waiting for the lock",
                        &[("ExitCode", Field::from(code))],
                    );
                    ci_error(
                        h,
                        code,
                        "stopped by a signal while waiting for the lock",
                        "run it again when you want the step",
                    );
                    return Err(code);
                }
            }
        }
    }
    let waited = acq.waited_micros() / 1_000_000;
    let t1 = h.now();
    (h.say)(&format!(
        "{name} holds the lock (pid {}) at {}, waited {waited}s, load {}",
        h.pid,
        clock_text(t1),
        h.load_now()
    ));
    h.alog(&format!(
        "{name} took the lock after {waited}s: {} (cwd {})",
        req.cmdline, req.cwd
    ));
    if gate_on {
        (h.say)(&format!("gate ok, load {}", h.load_now()));
    }
    if over_queue_limit() {
        // The slot came, but only after the limit (the load gate took the time): the limit is about waiting, not about running.
        acq.release();
        return Err(queue_limit("taken before the load gate opened"));
    }
    let queued = queued_secs();
    Ok(Admitted {
        mark: None,
        acq: Some(acq),
        queued,
        waited,
        held_from: t1,
    })
}

/// Runs `args` under the lock. Returns the exit code.
pub fn run(h: &Throttle, req: Request, args: &Argv, opts: RunOpts, stop: Stop<'_>) -> i32 {
    let name = req.name.clone();
    h.log.info(
        "throttle.run",
        "run starts",
        &[
            ("Agent", Field::from(h.own(&name))),
            ("Command", Field::from(&req.cmdline)),
            ("Cwd", Field::from(h.own(&req.cwd))),
            ("High", Field::from(req.high)),
            ("Gate", Field::from(opts.gate)),
            ("GateLoad", Field::from(h.cfg.gate_load)),
            ("Slots", Field::from(h.cfg.slots)),
            ("Root", Field::from(h.own(&h.cfg.root.to_string_lossy()))),
        ],
    );
    let Admitted {
        mut acq,
        queued,
        waited,
        held_from: t1,
        mark: _mark,
    } = match admit(h, &req, &opts, stop) {
        Ok(a) => a,
        Err(code) => return code,
    };
    let timing = |q: f64, r: f64| (h.say)(&format!("{name} timing queued {q:.1} s, ran {r:.1} s"));

    let t2 = h.now();
    let run_log = open_run_log(h, &name, args);
    let t_run = Instant::now();
    let Ended {
        code,
        desc,
        tail,
        hung,
        quiet_max,
    } = exec(h, args, opts, stop, acq.as_mut(), false, run_log.clone());
    let ran = h.now().saturating_sub(t2);
    status_event(
        h,
        Event::Done {
            id: status_id(h, &name),
            ran_secs: t_run.elapsed().as_secs_f64(),
            code,
            at_ms: now_ms(h),
        },
    );
    if h.cfg.queue {
        timing(queued, t_run.elapsed().as_secs_f64());
    }
    let summary = format!(
        "{name} summary: exit {code}, {:.1} s, {}{}",
        t_run.elapsed().as_secs_f64(),
        if hung { "hung" } else { "ran" },
        run_log
            .as_ref()
            .map_or(String::new(), |l| format!("; log {}", l.path().display()))
    );
    (h.say)(&summary);
    let end = crate::capture::RunEnd {
        exit: code,
        seconds: t_run.elapsed().as_secs_f64(),
        hung,
        class: Some(crate::quiet::classify(args.raw()).name().to_string()),
        quiet_max_secs: quiet_max,
    };
    if let Some(l) = &run_log {
        // The one final record `./dev wait --run` reads (user decision 422): last in the log, written once.
        let lost = l.finish(&format!("throttle: {summary}"), &end);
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
                "throttle.capture",
                h.own(&msg),
                &[("Path", Field::from(h.own(&l.path().to_string_lossy())))],
            );
        }
    }
    // The caller's own copy of it (`THROTTLE_END_FILE`): how a caller learns "hung" without a queue line to read.
    if let Some(p) = &h.cfg.end_file {
        crate::capture::write_end_file(p, &end);
    }
    report_light_over(h, &req, t_run.elapsed().as_secs_f64());
    // A row that passed teaches the history how long it takes (a failure is not its usual time).
    if code == 0
        && let Some(row) = &req.row
        && let Err(e) =
            crate::history::History::of(&h.cfg).record(row, t_run.elapsed().as_secs_f64(), h.now())
    {
        h.log.warn(
            "throttle.history",
            "could not record the run time; the next run has no history for it",
            &[("Error", Field::from(h.own(&e.to_string())))],
        );
    }
    let t3 = h.now();
    h.log.info(
        "throttle.phase",
        "command ended",
        &[
            ("Phase", Field::from("run")),
            ("DurationMs", Field::from(ms(t_run))),
            ("ExitCode", Field::from(code)),
            ("Exit", Field::from(h.own(&desc))),
        ],
    );
    let t_rel = Instant::now();
    if let Some(a) = acq.as_mut() {
        a.release();
    }
    h.log.info(
        "throttle.phase",
        "released",
        &[
            ("Phase", Field::from("release")),
            ("DurationMs", Field::from(ms(t_rel))),
        ],
    );
    if h.cfg.queue {
        (h.say)(&format!(
            "{name} done rc={code} at {}, ran {ran}s (held {}s, waited {waited}s), releasing",
            clock_text(t3),
            t3.saturating_sub(t1)
        ));
        h.alog(&format!(
            "{name} done rc={code}, ran {ran}s (held {}s, waited {waited}s): {}",
            t3.saturating_sub(t1),
            req.cmdline
        ));
    } else {
        (h.say)(&format!(
            "{name} done rc={code} at {}, ran {ran}s (no queue)",
            clock_text(t3)
        ));
        h.alog(&format!(
            "{name} done rc={code}, ran {ran}s (no queue): {}",
            req.cmdline
        ));
    }
    if code == 0 {
        h.log.info(
            "throttle.run",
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
            "throttle.run",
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
                "read the stderr tail in the log (run {}) and fix the command, not the lock",
                h.log.run_id()
            ),
        );
    }
    code
}

/// The longest command line in the activity log, a ticket and a line.
pub const MAX_CMD: usize = 500;
/// The longest masked command line in a record that stays on this machine (decision 1677 of 2026-12-23).
const LOCAL_CMD: usize = 1000;
/// How often the machine's state is written into such a record.
const SAMPLE: Duration = Duration::from_secs(5);

/// The record of a command on this machine, beside its run log. `None` when it is off or cannot be made: the command runs without.
fn observer(h: &Throttle, args: &Argv, log: &RunLog) -> Option<Observer> {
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
            "throttle.record",
            h.own(&format!("this command is not recorded: {why}")),
            &[],
        );
    })
    .ok()
}

/// Cleans the folder of the run logs when that is due, beside the command: a run never waits for it, and one that ends first leaves the rest
/// to the next.
fn clean_run_logs(h: &Throttle, runs: PathBuf, now: std::time::SystemTime) {
    let log = Arc::clone(&h.log);
    let secrets = h.cfg.secrets.clone();
    let clean = move || {
        let Some(c) = capture::clean_when_due(&runs, now) else {
            return;
        };
        log.info(
            "throttle.capture",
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
        .name("throttle-clean".into())
        .spawn(clean);
}

/// Opens the run's log in `<runs>/<agent>/` ([`crate::capture`]) and says where it is. `None` (said, never a
/// failure of the run) when it cannot be written: the output still reaches the terminal.
fn open_run_log(h: &Throttle, name: &str, args: &Argv) -> Option<Arc<RunLog>> {
    let runs = h.cfg.runs_dir();
    let agent = h.cfg.secrets.folder_name(name);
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
                "throttle.capture",
                "run log opened",
                &[("Path", Field::from(h.own(&l.path().to_string_lossy())))],
            );
            Some(Arc::new(l))
        }
        Err(e) => {
            let msg = format!(
                "no run log in {}: {e}; the output goes to the terminal only. Next: set PADDOCK_DEV_TARGETS to a writable folder",
                runs.join(agent.as_str()).display()
            );
            (h.say)(&msg);
            h.log.warn("throttle.capture", h.own(&msg), &[]);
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

/// Copies one output pipe of the command to throttle's own stream and the run log, counting the bytes (the hang detector's output
/// signal) and keeping the stderr tail when asked.
fn pump(
    mut from: impl Read + Send + 'static,
    to_stderr: bool,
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
            if to_stderr {
                let mut out = std::io::stderr().lock();
                let _ = out.write_all(chunk);
                let _ = out.flush();
            } else {
                let mut out = std::io::stdout().lock();
                let _ = out.write_all(chunk);
                let _ = out.flush();
            }
            if let Some(l) = &log {
                l.write(if to_stderr { Stream::Err } else { Stream::Out }, chunk);
            }
            bytes.fetch_add(n as u64, Ordering::SeqCst);
            if let Some(t) = &tail
                && let Ok(mut t) = t.lock()
            {
                t.extend_from_slice(chunk);
                let over = t.len().saturating_sub(TAIL_BYTES + TAIL_BEFORE);
                t.drain(..over);
            }
        }
        open.fetch_sub(1, Ordering::SeqCst);
    })
}

/// Starts the command and waits for it.
fn exec(
    h: &Throttle,
    args: &Argv,
    opts: RunOpts,
    stop: Stop<'_>,
    acq: Option<&mut Acquirer<'_>>,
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
    // The correlation id travels to the command, so its own logs can be matched to this run.
    cmd.env(crate::programs::RUN_ID_VAR, h.log.run_id());
    // The end file is this run's: a throttle run the command starts never writes it.
    cmd.env_remove(crate::capture::END_FILE_VAR);
    // A heavy step of this command runs inside this slot (run_nested); a nested run passes on the marker it was given.
    if !nested {
        let held = format!("{}:{}", h.log.run_id(), h.pid);
        cmd.env(HELD_VAR, &held);
        // A binary of the earlier name (`heavy`) inside this command still finds its parent's slot.
        cmd.env("HEAVY_HELD", &held);
    }
    // No thread or job number is set for the step (user decisions 605 to 607, 613, 652): every tool uses its own default, the operating
    // system shares the machine, and a variable the caller set reaches the command as it is (ER-47).
    // The prompt policy (ER-47, named: paddock_env::command::no_prompts): no standard input and no toolchain auto-install, so a
    // tool that asks "install X? [Y/n]" cannot hold the slot for hours (cargo llvm-cov did, 2026-11-20). THROTTLE_STDIN=inherit opts in.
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
            reason = "throttle waits for the command and ends its group"
        )]
        cmd.process_group(0);
    }
    let observer = run_log.as_ref().and_then(|l| observer(h, args, l));
    if let Some(o) = &observer {
        o.tell(&mut cmd);
    }
    // Both streams are pipes: throttle copies them to its own and to the run log, and counts them for the hang detector.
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
            (h.say)(&format!("throttle: {msg}"));
            if let Some(l) = &run_log {
                l.note(&format!("throttle: {msg}"));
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
            false,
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
            true,
            log_arc,
            Arc::clone(&bytes),
            t,
            Arc::clone(&open),
        ));
    }
    // The slot is held by this throttle's own file handle, which the command does not inherit: a command that outlives this throttle
    // never keeps the slot (the kernel frees it when throttle ends, however it ends).
    let id = ProcessId::of(child.id());
    let slot = acq.and_then(|a| a.slot());
    h.log.info(
        "throttle.run",
        "command started",
        &[
            ("ChildPid", Field::from(child.id())),
            ("Slot", Field::from(slot)),
        ],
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
            h.log.warn("throttle.hang", msg, &[]);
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
                "throttle.run",
                "stop requested: ending the command and everything it started",
                &[("ExitCode", Field::from(code))],
            );
            if let Some(id) = id {
                let _ = kill_tree(id);
            }
            deadline = Some(Instant::now() + Duration::from_secs(10));
        }
        if !over_run && stopped.is_none() && run_end.is_some_and(|e| Instant::now() >= e) {
            over_run = true;
            let msg = format!(
                "run limit: the command ran {} s; ending it and everything it started",
                opts.run_max.map_or(0, |m| m.as_secs())
            );
            (h.say)(&msg);
            h.log.warn("throttle.run", h.own(&msg), &[]);
            if let Some(id) = id {
                let _ = kill_tree(id);
            }
            deadline = Some(Instant::now() + Duration::from_secs(10));
        }
        if !hung
            && !over_run
            && stopped.is_none()
            && let (Some(w), Some(id)) = (hang.as_mut(), id)
        {
            let now = since_start();
            match w.observe(now, bytes.load(Ordering::SeqCst), || tree_progress(id)) {
                // throttle sets no spin check (HangWatch::spinning), so a watch here never says Spinning.
                Verdict::Alive | Verdict::Spinning(_) => {}
                Verdict::NotMeasured => {
                    if !hang_noted && opts.stall.is_some() {
                        hang_noted = true;
                        let msg = "--stall: the CPU time and I/O of the command's processes cannot be read now; \
                                   the hang detector waits (unknown is never idle)";
                        (h.say)(msg);
                        h.log.warn("throttle.hang", msg, &[]);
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
                            "throttle.hang",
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
                            "throttle.hang",
                            h.own(&msg),
                            &[
                                ("QuietSeconds", Field::from(quiet.as_secs_f64())),
                                ("StallSeconds", Field::from(limit)),
                                ("Class", Field::from(class.name())),
                                ("OutputBytes", Field::from(bytes.load(Ordering::SeqCst))),
                            ],
                        );
                        if let Some(l) = &run_log {
                            l.note(&format!("throttle: {msg}"));
                        }
                        // By the identity throttle holds (pid plus start time, rule 53): its group, then each process of its tree.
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
        std::thread::sleep(Duration::from_millis(25));
    };
    quiet_cell.set(
        hang.as_ref()
            .map(|w| w.longest_quiet(since_start()).as_secs_f64()),
    );
    if let Some(o) = observing {
        let by = match stopped {
            Some(code) => By::Stop(code),
            None if hung || over_run => By::Limit,
            None => By::Itself,
        };
        if let Err(why) = o.finish(status, by) {
            h.log.warn(
                "throttle.record",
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
                "throttle.run",
                "command exited; draining its output",
                &[("DrainMs", Field::from(h.cfg.drain.as_millis() as u64))],
            );
        }
        let end = Instant::now() + h.cfg.drain;
        while !closed() && Instant::now() < end {
            if stopped.is_none()
                && let Some(code) = stop()
            {
                stopped = Some(code);
                h.log.warn(
                    "throttle.run",
                    "stop requested while draining the command's output",
                    &[("ExitCode", Field::from(code))],
                );
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if closed() {
            for p in pumps {
                let _ = p.join();
            }
        } else {
            h.log.warn(
                "throttle.run",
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
        return ended(code, "stopped by a signal to throttle".into(), tail_str);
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
}
