#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
// ci-runs-reader: wait --ci-run: waits for one run to finish; no pass/fail on a commit
//! `dev wait`: one bounded wait for agents and scripts (ER-21, ER-27).
//!
//! Agents kept writing `while pgrep -f "<cmd>"; do sleep 5; done`: the loop's own command line contains `<cmd>`, so it matches
//! itself and never ends (14 stuck loops in one day); or a `grep` for a line that never comes. This command replaces both:
//!
//! - `--pid <pid>`: until that process exits, identified by pid and start time (rule 53, [`ProcessId`]), so a recycled pid does not
//!   keep the wait alive;
//! - `--file <path> --line <regex>`: until a line (appended after the wait began, or any with `--include-past`) matches;
//! - `--run <log>`: until the throttled command whose run log this is has ended: the one final record `run` writes as the last
//!   line of the log (exit code, seconds, ran or hung; user decision 422), read through `run`'s own reader
//!   (`paddock_run::capture::read_end`), never a pattern over the log text, so queue lines that look like an ending never end it;
//! - `--ci-run <id>`: until the Gitea Actions run completes (`GITEA_TOKEN` from the environment, never printed);
//! - `--until <RFC 3339 time>`: until that clock time (a time given in advance), read through the clock port
//!   ([`Clock::now_unix`], user decision 358); a clock that cannot say the time is NOT MEASURED, never a pass.
//!
//! `--max <duration>` is required: the wait always ends, with an `::error::` line that names the cause and the next step.
//! Phase lines go to standard error as they happen; the result goes to standard output (or JSON with `--json`).
//!
//! A line wait reads the file when the command starts, before it may queue for the worktree's lock, and looks in every pause of that
//! queue too (a signal that comes while it queues ends it). Known gap: a file replaced while queueing that has already grown longer
//! than the start position again is read from that position (a comparison of its first 64 bytes would find it; not built). Also: an
//! old last line without a line end joins the first new line written after it (it is read whole from its start) and can match.
//! Also: [`LineProbe`] checks the file's length, not its identity, so a file replaced by a longer one that holds an old match is
//! accepted (the match is read as a new line).
//!
//! # Structure
//!
//! A [`Probe`] answers one question per poll; [`wait_for`] owns the clock, the interval, the limit and the log. Both the probe's
//! inputs (files, processes, HTTP) and the [`Clock`] are traits, so the tests run with fakes and a fake clock and never sleep.

use crate::curl_config;
use crate::download::{CONNECTS_WITHIN, SILENT_SERVER};
use crate::health::{Health, wait_held};
use crate::http::Http;
use clap::{ArgGroup, Args};
use paddock_cli::{CliError, Report};
use paddock_proc::{Presence, ProcessId};
use regex::Regex;
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How often a wait that queues behind another wait on the same CI run asks the server itself. The other wait looks for both, so this only
/// bounds the harm of one that was stopped (Ctrl-Z) and never ends.
pub const OWN_LOOK: Duration = Duration::from_secs(120);
/// How often the phase line "still waiting" is written.
pub const REPORT_EVERY: Duration = Duration::from_secs(30);
/// Polls in a row that may fail (an unreachable server, an unreadable file) before the wait gives up.
pub const MAX_CONSECUTIVE_ERRORS: u32 = 5;
/// The longest pause between two looks while the server does not answer: the interval doubles per failed look up to this.
pub const MAX_OUTAGE_PAUSE: Duration = Duration::from_secs(60);
/// The shortest pause after a look that is counted: a short fault of this machine is given 20 s before [`MAX_CONSECUTIVE_ERRORS`] is reached.
const FEW_PAUSE: Duration = Duration::from_secs(5);
/// When it is said that something comes unusually late ([`Policy::soon`]). It ends nothing.
pub const UNUSUAL_AFTER: Duration = Duration::from_secs(300);
/// The longest `--max` accepted: a day. Longer means the caller should not be waiting in a loop.
pub const MAX_LIMIT: Duration = Duration::from_secs(24 * 60 * 60);
/// The shortest poll interval, so a typo cannot spin a core.
pub const MIN_INTERVAL: Duration = Duration::from_millis(100);
/// At most this many bytes of a watched file are read per poll.
const READ_CHUNK: u64 = 4 * 1024 * 1024;

/// The time source and the sleeper; the tests use a fake that never sleeps.
pub trait Clock {
    /// Time since the wait began.
    fn elapsed(&self) -> Duration;
    /// Wait `d`.
    fn sleep(&mut self, d: Duration);
    /// The wall clock in whole seconds since the Unix epoch, for `--until`; `None` when this clock cannot say (a wait on a clock time
    /// then ends NOT MEASURED, ER-33). The real clock reads it through the clock port (`paddock_env::clock`).
    fn now_unix(&self) -> Option<u64> {
        None
    }
}

/// The real clock.
pub struct SystemClock(Instant);

impl SystemClock {
    /// A clock that starts now.
    pub fn new() -> SystemClock {
        SystemClock(Instant::now())
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        SystemClock::new()
    }
}

impl Clock for SystemClock {
    fn elapsed(&self) -> Duration {
        self.0.elapsed()
    }
    fn sleep(&mut self, d: Duration) {
        std::thread::sleep(d);
    }
    fn now_unix(&self) -> Option<u64> {
        use paddock_env::clock::Clock as _;
        Some(paddock_env::clock::SystemClock.unix_secs())
    }
}

/// The last moment of a command: its `--max`, on the command's own clock. Only [`begin`] makes one, and it can only be made earlier: so each
/// wait and each question inside the command ends with the command, and none has a time of its own beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Until(Duration);

impl Until {
    /// The moment on the command's clock, as [`wait_for`] takes it.
    pub fn on_clock(self) -> Duration {
        self.0
    }
    /// What is left.
    pub fn left(self, clock: &dyn Clock) -> Duration {
        self.0.saturating_sub(clock.elapsed())
    }
    /// In `most` from now, or this moment when it comes first.
    #[must_use]
    pub fn sooner(self, clock: &dyn Clock, most: Duration) -> Until {
        Until(self.0.min(clock.elapsed().saturating_add(most)))
    }
    /// For a test with a clock of its own.
    #[cfg(test)]
    pub(crate) fn test(at: Duration) -> Until {
        Until(at)
    }
}

/// What a command waits and asks with, all three with one end.
pub struct Begun {
    /// The command's clock.
    pub clock: SystemClock,
    /// Its last moment, for every wait on that clock.
    pub until: Until,
    /// Its questions to the server; none goes on longer.
    pub http: CurlUntil,
}

/// Begins a command's `--max`, now.
pub fn begin(max: Duration) -> Begun {
    let now = Instant::now();
    Begun {
        clock: SystemClock(now),
        until: Until(max),
        // Too far away for this clock is no end.
        http: CurlUntil(now.checked_add(max)),
    }
}

/// A clock that ends every wait when `stop` is set (SIGINT or SIGTERM of the caller): `elapsed` then reads as past any bound, so the wait
/// and the dispatch loops that compare it with their maximum end at once, and `sleep` goes on in slices of a second so a stop is seen
/// within one (the Cancel of a long operation reaches the driver, ER-18).
pub struct StopClock<'a> {
    inner: &'a mut dyn Clock,
    stop: &'a std::sync::atomic::AtomicBool,
}

impl<'a> StopClock<'a> {
    /// `inner` that also ends when `stop` is set.
    pub fn new(inner: &'a mut dyn Clock, stop: &'a std::sync::atomic::AtomicBool) -> Self {
        StopClock { inner, stop }
    }
    fn stopped(&self) -> bool {
        self.stop.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Clock for StopClock<'_> {
    fn elapsed(&self) -> Duration {
        if self.stopped() {
            Duration::from_secs(u64::MAX / 8)
        } else {
            self.inner.elapsed()
        }
    }
    fn sleep(&mut self, d: Duration) {
        let slice = Duration::from_secs(1);
        let mut left = d;
        while !left.is_zero() && !self.stopped() {
            let now = left.min(slice);
            self.inner.sleep(now);
            left -= now;
        }
    }
    fn now_unix(&self) -> Option<u64> {
        self.inner.now_unix()
    }
}

/// The condition of `--until`: only the clock decides, so the probe always looks "not yet" and [`wait_until`] ends the wait.
struct UntilProbe {
    text: String,
}

impl Probe for UntilProbe {
    fn policy(&self) -> Policy {
        Policy::count()
    }
    fn describe(&self) -> String {
        format!("the time {}", self.text)
    }
    fn poll(&mut self) -> Result<Poll, String> {
        Ok(Poll::Pending(format!("before {}", self.text)))
    }
    fn next_step(&self) -> String {
        format!("run it again with a --max that reaches {}, or wait for an earlier time", self.text)
    }
    fn take_notes(&mut self) -> Vec<String> {
        Vec::new()
    }
}

/// Waits until the wall clock reaches `until` (Unix seconds) or `max` passes, whichever is first. The clock decides after every
/// stretch, so a pause of the monotonic clock (a sleeping laptop) cannot end it early or late.
fn wait_until(
    probe: &mut UntilProbe,
    until: u64,
    clock: &mut dyn Clock,
    max: Duration,
    interval: Duration,
    log: &mut dyn Write,
) -> Result<(Outcome, String), CliError> {
    let not_measured = || {
        CliError::new(
            paddock_cli::Exit::NotMeasured,
            "::error::wait: --until NOT MEASURED: this clock cannot say the time of day. Next step: wait on something else (--file, --pid, --ci-run) or run `./dev wait` where the clock is readable.".to_string(),
        )
    };
    let start = clock.now_unix().ok_or_else(not_measured)?;
    let began = clock.elapsed();
    let deadline = start.saturating_add(max.as_secs());
    loop {
        let now = clock.now_unix().ok_or_else(not_measured)?;
        if now >= until {
            let elapsed = clock.elapsed().saturating_sub(began);
            let detail = format!("the time {} has come", probe.text);
            paddock_cli::note(log, &format!("wait: done after {}: {detail}", fmt_duration(elapsed)));
            return Ok((Outcome::Done { detail, elapsed }, String::new()));
        }
        let stop = until.min(deadline);
        if now >= stop {
            let last = format!("before {}", probe.text);
            paddock_cli::note(log, &format!("wait: limit {} reached; last seen: {last}", fmt_duration(max)));
            return Ok((Outcome::TimedOut { last, max }, probe.next_step()));
        }
        // One stretch to `stop` (or to the first report), then the wall clock is read again.
        let stretch = Duration::from_secs(stop - now);
        let limit = clock.elapsed() + stretch;
        match wait_for(probe, clock, limit, interval, log) {
            Outcome::TimedOut { .. } => {}
            other => return Ok((other, probe.next_step())),
        }
    }
}

/// What one poll found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Poll {
    /// The thing waited for happened; the text says what was seen.
    Done(String),
    /// It ended, but not well (a CI run that failed); the wait stops with this as the error.
    Failed(String),
    /// Something that has to be told now, while what is waited for goes on (the first real red of a CI run); the wait stops with it.
    Told(String),
    /// Not yet; the text says what is seen now (it is shown in the "still waiting" lines).
    Pending(String),
    /// The probe did not look: a service it needs is down and the wait is held. Unlike [`Poll::Pending`] this is no answer, so a run
    /// of failed looks is not ended by it and its clock keeps running.
    Held(String),
}

/// How a probe wants failed looks counted. Every probe states it ([`Probe::policy`] has no default), so a wrapper such as
/// `health::Held` cannot drop it without failing to compile (ER-21: it was dropped once, 2026-12-21).
#[derive(Clone, Copy)]
pub struct Policy {
    /// Whether failed looks (a server that is away) are waited out, with pauses that grow, until the caller's `--max` ends the wait. A server
    /// that says nothing says nothing about what is waited for. Else [`MAX_CONSECUTIVE_ERRORS`] of them in a row end the wait.
    pub outlasts: bool,
    /// A failed look that can never succeed on a later look (a missing run): the wait ends at once on it.
    pub permanent: fn(&str) -> bool,
    /// With `outlasts`: a failed look that keeps the count of [`MAX_CONSECUTIVE_ERRORS`] looks all the same (a 401 before any good look:
    /// Gitea refused valid tokens for 2.5 minutes, runs 9284 to 9321, but a wrong token is not worth the whole `--max`).
    pub few_looks: fn(&str) -> bool,
    /// What is waited for comes within seconds. So the looks grow rarer the longer it takes, and after [`UNUSUAL_AFTER`] a warning says what
    /// to do.
    pub soon: bool,
}

fn never(_: &str) -> bool {
    false
}
fn always(_: &str) -> bool {
    true
}

impl Policy {
    /// The count of [`MAX_CONSECUTIVE_ERRORS`] failed looks, for every error.
    pub const fn count() -> Policy {
        Policy {
            outlasts: false,
            permanent: never,
            few_looks: always,
            soon: false,
        }
    }
    /// For a question to the CI server about something that is there or will be: a server that is away is waited out. A forbidden token and
    /// a missing page do not change by looking again. A wrong token, or a question that never left this machine, gets a few looks.
    pub const fn server() -> Policy {
        Policy {
            outlasts: true,
            permanent: |e| matches!(http_status(e), Some(403 | 404)),
            few_looks: |e| http_status(e) == Some(401) || is_refused(e) || never_asked(e),
            soon: false,
        }
    }
    /// [`Policy::server`] for something that the server shows within seconds: a run just dispatched, a rerun just asked for.
    pub const fn soon() -> Policy {
        Policy {
            soon: true,
            ..Policy::server()
        }
    }
}

/// One condition. `poll` must be cheap and never block for long.
pub trait Probe {
    /// What is waited for, in words (the first phase line).
    fn describe(&self) -> String;
    /// Look once. `Err` is a failed look, tolerated up to [`MAX_CONSECUTIVE_ERRORS`] times in a row.
    fn poll(&mut self) -> Result<Poll, String>;
    /// Where in its file a line wait read its event: the byte offset just after the matching line (`None` for every other probe, and
    /// before the event). Shared with waits that join this one ([`crate::wait_lock::Shared::position`]).
    fn matched_end(&self) -> Option<u64> {
        None
    }
    /// Where in its file a line wait began reading: an event that ended before it is no answer to this wait (`None` for every other probe).
    fn started_at(&self) -> Option<u64> {
        None
    }
    /// What to try when the limit passes, for the `::error::` line.
    fn next_step(&self) -> String;
    /// How this probe wants failed looks counted; no default, see [`Policy`].
    fn policy(&self) -> Policy;
    /// Lines the probe wants in the log (a service went down or came back): [`wait_for`] writes them after each look. No default, so a
    /// wrapper cannot lose the inner probe's lines without saying so.
    fn take_notes(&mut self) -> Vec<String>;
}

/// How a wait ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Something was seen that has to be told now; what is waited for goes on.
    Told {
        /// What the probe saw.
        detail: String,
        /// How long it took.
        elapsed: Duration,
    },
    /// The condition held after `elapsed`.
    Done {
        /// What the probe saw.
        detail: String,
        /// How long it took.
        elapsed: Duration,
    },
    /// The condition ended badly.
    Failed {
        /// What the probe saw.
        detail: String,
        /// How long it took.
        elapsed: Duration,
    },
    /// `--max` passed.
    TimedOut {
        /// The last thing the probe saw.
        last: String,
        /// The limit.
        max: Duration,
    },
    /// The probe failed: [`MAX_CONSECUTIVE_ERRORS`] looks in a row, or an error that no later look can change.
    Broken {
        /// The last error.
        error: String,
        /// How long the wait had gone on.
        elapsed: Duration,
        /// How many failed looks there were in a row.
        looks: u32,
    },
}

/// Polls `probe` every `interval` until it is done, failed or `max` passes, writing phase lines to `log`.
pub fn wait_for(probe: &mut dyn Probe, clock: &mut dyn Clock, max: Duration, interval: Duration, log: &mut dyn Write) -> Outcome {
    paddock_cli::note(
        log,
        &format!(
            "wait: waiting for {} (max {} from now, every {}; waiter pid {})",
            probe.describe(),
            fmt_duration(max.saturating_sub(clock.elapsed())),
            fmt_duration(interval),
            std::process::id()
        ),
    );
    let begun = clock.elapsed();
    let mut warned = false;
    let mut last: String;
    let mut errors = 0u32;
    // Failed looks of the count-only kind in a row (a probe that waits a server out counts these apart, so one 401 after timeouts is one).
    let mut few = 0u32;
    let mut first_error: Option<Duration> = None;
    let mut pause = interval;
    let mut next_report = REPORT_EVERY;
    loop {
        let looked = probe.poll();
        for note in probe.take_notes() {
            paddock_cli::note(log, &format!("wait: {note}"));
        }
        // Any answer ends an outage, a finished run included: say how long the server was gone.
        // A hold (`Poll::Held`) is no answer: the outage goes on.
        // conformance: dropped-error — the match below says why a look failed
        if matches!(looked, Ok(Poll::Done(_) | Poll::Failed(_) | Poll::Told(_) | Poll::Pending(_)))
            && let Some(at) = first_error.take()
        {
            paddock_cli::note(
                log,
                &format!(
                    "wait: the server answers again after {} of failed looks ({errors} looks)",
                    fmt_duration(clock.elapsed().saturating_sub(at))
                ),
            );
        }
        match looked {
            Ok(Poll::Done(detail)) => {
                let elapsed = clock.elapsed();
                paddock_cli::note(log, &format!("wait: done after {}: {detail}", fmt_duration(elapsed)));
                return Outcome::Done { detail, elapsed };
            }
            Ok(Poll::Told(detail)) => {
                let elapsed = clock.elapsed();
                paddock_cli::note(log, &format!("wait: told after {}: {detail}", fmt_duration(elapsed)));
                return Outcome::Told { detail, elapsed };
            }
            Ok(Poll::Failed(detail)) => {
                let elapsed = clock.elapsed();
                paddock_cli::note(log, &format!("wait: ended after {}, not well: {detail}", fmt_duration(elapsed)));
                return Outcome::Failed { detail, elapsed };
            }
            Ok(Poll::Pending(detail)) => {
                errors = 0;
                few = 0;
                pause = if probe.policy().soon {
                    // A twentieth of the time so far: about 40 looks in the first minute, and 60 more until 20 minutes.
                    (clock.elapsed().saturating_sub(begun) / 20).min(MAX_OUTAGE_PAUSE).max(interval)
                } else {
                    interval
                };
                last = detail;
            }
            Ok(Poll::Held(detail)) => {
                // A probe that counts looks starts again after a hold: the looks before it are not the looks after it.
                if !probe.policy().outlasts {
                    errors = 0;
                    first_error = None;
                }
                last = detail;
            }
            Err(error) => {
                let policy = probe.policy();
                errors += 1;
                let at = *first_error.get_or_insert(clock.elapsed());
                let since = clock.elapsed().saturating_sub(at);
                paddock_cli::note(
                    log,
                    &format!("wait: look failed ({errors}, {} into the outage): {error}", fmt_duration(since)),
                );
                last = format!("look failed ({errors} in a row, for {}): {error}", fmt_duration(since));
                let waited_out = policy.outlasts && !(policy.few_looks)(&error);
                few = if waited_out { 0 } else { few + 1 };
                let counted = if policy.outlasts { few } else { errors };
                if (policy.permanent)(&error) || counted >= MAX_CONSECUTIVE_ERRORS {
                    return Outcome::Broken {
                        error,
                        elapsed: clock.elapsed(),
                        looks: errors,
                    };
                }
                if waited_out {
                    pause = interval
                        .saturating_mul(1 << (errors - 1).min(6))
                        .min(MAX_OUTAGE_PAUSE)
                        .max(interval);
                } else if policy.outlasts {
                    pause = interval.max(FEW_PAUSE);
                }
            }
        }
        let now = clock.elapsed();
        if probe.policy().soon && !warned && now.saturating_sub(begun) >= UNUSUAL_AFTER {
            warned = true;
            paddock_cli::note(
                log,
                &format!(
                    "::warning::wait: {} usually takes seconds, and {} have passed: {last}. It is still looked for. Next: {}",
                    probe.describe(),
                    fmt_duration(now.saturating_sub(begun)),
                    probe.next_step()
                ),
            );
        }
        if now >= max {
            paddock_cli::note(log, &format!("wait: limit {} reached; last seen: {last}", fmt_duration(max)));
            return Outcome::TimedOut { last, max };
        }
        if now >= next_report {
            paddock_cli::note(log, &format!("wait: still waiting after {}: {last}", fmt_duration(now)));
            next_report = now + REPORT_EVERY;
        }
        // Never sleep past the limit, so the timeout is reported at `max`, not up to one interval later.
        clock.sleep(pause.min(max - now));
    }
}

/// `90s`, `5m`, `1h30m` as text.
pub fn fmt_duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        return format!("{ms}ms");
    }
    let s = d.as_secs();
    match (s / 3600, (s % 3600) / 60, s % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, 0) => format!("{m}m"),
        (0, m, s) => format!("{m}m{s}s"),
        (h, 0, 0) => format!("{h}h"),
        (h, m, 0) => format!("{h}h{m}m"),
        (h, m, s) => format!("{h}h{m}m{s}s"),
    }
}

/// The one reader of a time on a command line, `run`'s too.
pub use paddock_env::parse_duration;

// ---- the files a probe reads ----

/// A file as the probes see it; the tests use an in-memory one.
pub trait Files {
    /// The size of `path`, or `None` when it does not exist.
    fn len(&self, path: &Path) -> std::io::Result<Option<u64>>;
    /// Up to `max` bytes of `path` from `offset`.
    fn read_from(&self, path: &Path, offset: u64, max: u64) -> std::io::Result<Vec<u8>>;
}

/// The real file system.
pub struct DiskFiles;

impl Files for DiskFiles {
    fn len(&self, path: &Path) -> std::io::Result<Option<u64>> {
        match std::fs::metadata(path) {
            Ok(m) => Ok(Some(m.len())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn read_from(&self, path: &Path, offset: u64, max: u64) -> std::io::Result<Vec<u8>> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = std::fs::File::open(path)?;
        f.seek(SeekFrom::Start(offset))?;
        let mut buf = Vec::new();
        f.take(max).read_to_end(&mut buf)?;
        Ok(buf)
    }
}

/// Waits for a line that matches, in what is appended to a file.
pub struct LineProbe<'a> {
    files: &'a dyn Files,
    path: PathBuf,
    pattern: Regex,
    what: String,
    offset: u64,
    /// A partial last line, kept until its newline arrives.
    carry: Vec<u8>,
    lines_seen: u64,
    /// Where this probe began reading (0 again after a rotation: every byte of the new file is new).
    began: u64,
    /// The offset just after the line that matched.
    matched_end: Option<u64>,
}

impl<'a> LineProbe<'a> {
    /// Starts at the end of the file now (or at its start with `include_past`).
    pub fn new(files: &'a dyn Files, path: PathBuf, pattern: Regex, what: String, include_past: bool) -> Result<LineProbe<'a>, String> {
        let offset = if include_past {
            0
        } else {
            files
                .len(&path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?
                .unwrap_or(0)
        };
        Ok(LineProbe {
            files,
            path,
            pattern,
            what,
            offset,
            carry: Vec::new(),
            lines_seen: 0,
            began: offset,
            matched_end: None,
        })
    }
}

impl<'a> LineProbe<'a> {
    /// A probe that reads from `offset` on (what [`read_start`] found when the command started).
    pub fn at(files: &'a dyn Files, path: PathBuf, pattern: Regex, what: String, offset: u64) -> LineProbe<'a> {
        LineProbe {
            files,
            path,
            pattern,
            what,
            offset,
            carry: Vec::new(),
            lines_seen: 0,
            began: offset,
            matched_end: None,
        }
    }
}

/// Feeds `chunk` after `carry` and calls `f` with every complete line (without its line end), in order, until `f` returns `true`; the
/// unfinished rest stays in `carry`. One pass over the bytes: a long chunk costs its length, never its line count times its length.
/// Returns whether `f` stopped it.
fn each_line(carry: &mut Vec<u8>, chunk: &[u8], mut f: impl FnMut(&str, usize) -> bool) -> bool {
    carry.extend_from_slice(chunk);
    let mut start = 0;
    let mut stopped = false;
    while let Some(i) = carry[start..].iter().position(|b| *b == b'\n') {
        let line = String::from_utf8_lossy(&carry[start..start + i]);
        start += i + 1;
        // `start` is now the index just after this line's end, in `carry` followed by `chunk`.
        if f(line.trim_end_matches('\r'), start) {
            stopped = true;
            break;
        }
    }
    carry.drain(..start);
    stopped
}

/// The most of a file's end looked at for a matching line that was there before the wait started.
const PAST_SCAN_MAX: u64 = 4 * 1024 * 1024;

/// Where a line wait starts reading, fixed when the command starts (one read of the file: its length, its end and what is already in it).
struct Start {
    /// The first byte to read: the start of the last unfinished line (the file's length when it ends with a line end), so a line that was
    /// half written then is read whole and a half line is never matched.
    offset: u64,
    /// The last line already in the file that matches (cut short), when `include_past` is off: named to the user, never counted.
    past: Option<String>,
}

/// [`Start`] of the wait on `path` for `pattern`. `include_past` starts at 0 and names nothing. Reads the last [`PAST_SCAN_MAX`] bytes in
/// slices, keeping only the unfinished line between them.
fn read_start(files: &dyn Files, path: &Path, pattern: &Regex, include_past: bool) -> Result<Start, String> {
    if include_past {
        return Ok(Start { offset: 0, past: None });
    }
    let fail = |e: std::io::Error| format!("cannot read {}: {e}", path.display());
    let len = files.len(path).map_err(fail)?.unwrap_or(0);
    let mut pos = len.saturating_sub(PAST_SCAN_MAX);
    // Began inside the file: the first line is a piece of one, dropped up to its line end.
    let mut skipping = pos > 0;
    let mut base = pos;
    let mut carry = Vec::new();
    let mut past = None;
    while pos < len {
        let bytes = files.read_from(path, pos, READ_CHUNK.min(len - pos)).map_err(fail)?;
        if bytes.is_empty() {
            break;
        }
        pos += bytes.len() as u64;
        let mut chunk: &[u8] = &bytes;
        if skipping {
            match chunk.iter().position(|b| *b == b'\n') {
                Some(i) => {
                    chunk = &chunk[i + 1..];
                    base = pos - chunk.len() as u64;
                    skipping = false;
                }
                None => {
                    base = pos;
                    continue;
                }
            }
        }
        let before = carry.len();
        each_line(&mut carry, chunk, |line, _| {
            if pattern.is_match(line) {
                past = Some(truncate(line, 80));
            }
            false
        });
        base += (before + chunk.len() - carry.len()) as u64;
    }
    Ok(Start { offset: base, past })
}

/// The probe of a `--file` wait, made when the command starts: the file, the pattern and the start position come from this
/// one look, and the probe is the one the wait uses (looking in every pause of the queue for the worktree's lock, and after it). A line
/// already there is named once and does not count. `None` for another kind of wait.
fn line_probe<'a>(args: &WaitArgs, files: &'a dyn Files, log: &mut dyn Write) -> Result<Option<LineProbe<'a>>, CliError> {
    let Some(path) = args.file.clone() else {
        return Ok(None);
    };
    let text = args.line.as_deref().unwrap_or_default();
    let pattern = Regex::new(text).map_err(|e| usage(format!("--line is not a valid regular expression: {e}")))?;
    let what = format!("a line matching /{text}/");
    let start = read_start(files, &path, &pattern, args.include_past).map_err(CliError::failure)?;
    if let Some(line) = &start.past {
        paddock_cli::note(
            log,
            &format!(
                "wait: a line matching /{pattern}/ is already in {} (\"{line}\"); it does not count as the signal, only lines written from now on do. Next: add --include-past if an old line should count",
                path.display()
            ),
        );
    }
    Ok(Some(LineProbe::at(files, path, pattern, what, start.offset)))
}

impl Probe for LineProbe<'_> {
    fn policy(&self) -> Policy {
        Policy::count()
    }
    fn describe(&self) -> String {
        format!("{} in {}", self.what, self.path.display())
    }

    fn poll(&mut self) -> Result<Poll, String> {
        let len = self
            .files
            .len(&self.path)
            .map_err(|e| format!("cannot read {}: {e}", self.path.display()))?;
        let Some(len) = len else {
            return Ok(Poll::Pending(format!("{} does not exist yet", self.path.display())));
        };
        if len < self.offset {
            // Truncated or rotated: start again from its beginning.
            self.offset = 0;
            self.began = 0;
            self.carry.clear();
        }
        while self.offset < len {
            let bytes = self
                .files
                .read_from(&self.path, self.offset, READ_CHUNK.min(len - self.offset))
                .map_err(|e| format!("cannot read {}: {e}", self.path.display()))?;
            if bytes.is_empty() {
                break;
            }
            // The offset of the first byte of `carry` (an unfinished line kept from the last look) in the file.
            let base = self.offset - self.carry.len() as u64;
            self.offset += bytes.len() as u64;
            let (pattern, lines_seen) = (&self.pattern, &mut self.lines_seen);
            let mut found = None;
            each_line(&mut self.carry, &bytes, |line, end| {
                *lines_seen += 1;
                if pattern.is_match(line) {
                    found = Some((truncate(line, 200), base + end as u64));
                }
                found.is_some()
            });
            if let Some((line, end)) = found {
                self.matched_end = Some(end);
                return Ok(Poll::Done(format!("line matched: {line}")));
            }
        }
        Ok(Poll::Pending(format!("{} new lines read, none matches yet", self.lines_seen)))
    }

    fn matched_end(&self) -> Option<u64> {
        self.matched_end
    }

    fn started_at(&self) -> Option<u64> {
        Some(self.began)
    }

    fn next_step(&self) -> String {
        format!(
            "check that the writer of {} still runs; if the line was written before this wait began, add --include-past",
            self.path.display()
        )
    }
    fn take_notes(&mut self) -> Vec<String> {
        Vec::new()
    }
}

/// Waits for the final record of a run log ([`paddock_run::capture::RunEnd`], user decision 422). It reads only the end of
/// the log, through `run`'s own reader: lines that merely look like an ending (the queue's `summary`, `done rc=` and `timing`
/// lines, a nested run's record) never end it. A record already in the log counts (it is the run's last word).
pub struct RunEndProbe<'a> {
    files: &'a dyn Files,
    path: PathBuf,
}

impl<'a> RunEndProbe<'a> {
    /// A probe of the run log at `path`.
    pub fn new(files: &'a dyn Files, path: PathBuf) -> RunEndProbe<'a> {
        RunEndProbe { files, path }
    }
}

impl Probe for RunEndProbe<'_> {
    fn policy(&self) -> Policy {
        Policy::count()
    }
    fn describe(&self) -> String {
        format!("the throttled command of {} to end", self.path.display())
    }

    fn poll(&mut self) -> Result<Poll, String> {
        let len = self
            .files
            .len(&self.path)
            .map_err(|e| format!("cannot read {}: {e}", self.path.display()))?;
        let Some(len) = len else {
            return Ok(Poll::Pending(format!("{} does not exist yet", self.path.display())));
        };
        // A log an older `run` wrote has no header and never gets a record: stop at once with the way out (fail fast).
        let head = self
            .files
            .read_from(&self.path, 0, 256.min(len))
            .map_err(|e| format!("cannot read {}: {e}", self.path.display()))?;
        if paddock_run::capture::writes_end_record(&String::from_utf8_lossy(&head)) == Some(false) {
            return Ok(Poll::Failed(format!(
                "this log has no run record ({} was written by a throttle that writes none): use --file --line",
                self.path.display()
            )));
        }
        let from = len.saturating_sub(paddock_run::capture::END_TAIL_BYTES);
        let bytes = self
            .files
            .read_from(&self.path, from, len - from)
            .map_err(|e| format!("cannot read {}: {e}", self.path.display()))?;
        let tail = String::from_utf8_lossy(&bytes);
        // The record names the log by the absolute path `run` printed; a relative spelling is tried in its absolute form too.
        let end = paddock_run::capture::read_end(&tail, &self.path)
            .or_else(|| paddock_run::capture::read_end(&tail, Path::new(&absolute(&self.path))));
        Ok(match end {
            Some(e) => Poll::Done(format!(
                "the throttled command ended: exit {}, {:.1} s, {}",
                e.exit,
                e.seconds,
                if e.hung { "hung" } else { "ran" }
            )),
            None => Poll::Pending(format!("{} has no final record yet", self.path.display())),
        })
    }

    fn next_step(&self) -> String {
        format!(
            "check that the throttled command still runs (its log {} gets the record when it ends); a log from before this change has no record, so wait with --file and --line on it",
            self.path.display()
        )
    }
    fn take_notes(&mut self) -> Vec<String> {
        Vec::new()
    }
}

pub(crate) fn truncate(s: &str, max: usize) -> String {
    // A control character (an escape sequence in a log line) never reaches the terminal.
    let clean = |c: char| if c.is_control() { ' ' } else { c };
    if s.chars().count() <= max {
        s.chars().map(clean).collect()
    } else {
        format!("{}...", s.chars().take(max).map(clean).collect::<String>())
    }
}

// ---- --pid ----

/// Waits for a process to exit; the process is its pid AND its start time, so a recycled pid is "gone" (rule 53).
pub struct PidProbe {
    id: ProcessId,
    alive: Box<dyn Fn(ProcessId) -> Presence>,
}

impl PidProbe {
    /// Waits for `id`; `alive` is `ProcessId::presence` outside the tests. `Unknown` (the process table cannot be read) is
    /// never "done": the wait goes on until `--max`, which ends with an `::error::`.
    pub fn new(id: ProcessId, alive: Box<dyn Fn(ProcessId) -> Presence>) -> PidProbe {
        PidProbe { id, alive }
    }
}

impl Probe for PidProbe {
    fn policy(&self) -> Policy {
        Policy::count()
    }
    fn describe(&self) -> String {
        format!("{} to exit", self.id)
    }
    fn poll(&mut self) -> Result<Poll, String> {
        match (self.alive)(self.id) {
            Presence::Running => Ok(Poll::Pending(format!("{} is still running", self.id))),
            Presence::Unknown => Ok(Poll::Pending(format!(
                "{}: the OS process table cannot be read, so it is not known whether it has exited",
                self.id
            ))),
            Presence::Gone => Ok(Poll::Done(format!(
                "{} has exited (or its pid belongs to another process now)",
                self.id
            ))),
        }
    }
    fn next_step(&self) -> String {
        format!(
            "look at what pid {} is doing (`ps -p {}`) or stop it, then run the wait again",
            self.id.pid(),
            self.id.pid()
        )
    }
    fn take_notes(&mut self) -> Vec<String> {
        Vec::new()
    }
}

// ---- --ci-run ----

/// The server that a run is on, for a [`RunLook`].
pub struct OnServer<'a> {
    /// The connection.
    pub http: &'a mut dyn Http,
    /// The server's address.
    pub server: &'a str,
    /// The repository, `owner/name`.
    pub repo: &'a str,
    /// The token; never printed.
    pub token: &'a str,
}

/// What a look at a run that goes on found.
#[derive(Debug, Default)]
pub struct Seen {
    /// What ends the wait; the run goes on.
    pub told: Option<String>,
    /// Lines for the person who waits; they end nothing.
    pub notes: Vec<String>,
}

/// Looks at a run while it goes on, at every look of the wait. What is worth an early end is the caller's to say, not the wait's.
pub trait RunLook {
    /// `run` is the server's answer about the run.
    fn look(&mut self, on: OnServer<'_>, run: &Value) -> Seen;
}

/// Waits for a Gitea Actions run to complete.
pub struct CiRunProbe<'a> {
    http: &'a mut dyn Http,
    url: String,
    token: String,
    run: u64,
    /// Looks that Gitea answered since the start of this wait (the token worked).
    good_looks: u32,
    /// Looks in a row that Gitea refused the token after `good_looks` > 0: held, not failed ([`REFUSED_HOLD_LOOKS`]).
    refused_in_a_row: u32,
    notes: Vec<String>,
    /// What may end the wait while the run goes on; `None`: the wait is for the run's end.
    look: Option<&'a mut dyn RunLook>,
    /// The server and the repository, for the reader of the jobs.
    at: (String, String),
}

/// How many looks in a row a 401 is held through once the same token has been answered in this wait: 40 looks is 10 minutes at
/// the default 15 s. Cause: on 2026-11-27/28 five waiters (runs 9284, 9285, 9286, 9320, 9321) ended on a 401 for a token that had
/// worked minutes earlier and that a fresh `curl` accepted, each after the five failed looks (about 2.5 minutes) the wait tolerates;
/// the real length of such a refusal is not measured, so the hold is bounded and ends with an `::error::` that names the cause.
pub const REFUSED_HOLD_LOOKS: u32 = 40;

/// Whether a failed look is Gitea refusing the token (curl's `--fail-with-body` text: HTTP 401).
fn is_refused(error: &str) -> bool {
    error.contains("error: 401") || error.contains("invalid username, password or token")
}

impl<'a> CiRunProbe<'a> {
    /// `server` like `https://dev.decryptology.net`, `repo` like `decryp7/paddock`.
    pub fn new(http: &'a mut dyn Http, server: &str, repo: &str, run: u64, token: String) -> CiRunProbe<'a> {
        let url = format!("{}/api/v1/repos/{repo}/actions/runs/{run}", server.trim_end_matches('/'));
        CiRunProbe {
            http,
            url,
            token,
            run,
            good_looks: 0,
            refused_in_a_row: 0,
            notes: Vec::new(),
            look: None,
            at: (server.to_string(), repo.to_string()),
        }
    }

    /// The same wait, ended also by what `look` tells of.
    pub fn telling(mut self, look: &'a mut dyn RunLook) -> CiRunProbe<'a> {
        self.look = Some(look);
        self
    }

    /// What the caller's look tells of the run so far, if this wait ends early at all.
    fn red_so_far(&mut self, run: &Value) -> Option<String> {
        let on = OnServer {
            http: &mut *self.http,
            server: &self.at.0,
            repo: &self.at.1,
            token: &self.token,
        };
        let seen = self.look.as_mut()?.look(on, run);
        self.notes.extend(seen.notes);
        seen.told
    }

    /// A 401 after good looks: the token is not wrong (it worked), so the wait holds up to [`REFUSED_HOLD_LOOKS`] looks in a row,
    /// says so once, and only then fails with the likely causes.
    fn refused(&mut self, error: &str) -> Result<Poll, String> {
        self.refused_in_a_row += 1;
        if self.refused_in_a_row == 1 {
            self.notes.push(format!(
                "::warning::wait: Gitea answered 401 to a token that worked {} looks earlier in this wait; holding up to {REFUSED_HOLD_LOOKS} looks",
                self.good_looks
            ));
        }
        if self.refused_in_a_row <= REFUSED_HOLD_LOOKS {
            return Ok(Poll::Pending(format!(
                "run {}: Gitea refused the token ({} looks in a row); holding",
                self.run, self.refused_in_a_row
            )));
        }
        Err(format!(
            "{error}: the token worked {} looks earlier in this wait, so it is probably not wrong: Gitea or its proxy refused a valid \
             token for {REFUSED_HOLD_LOOKS}+ looks, or the token was revoked. Check with `curl -H \"Authorization: token $GITEA_TOKEN\" \
             <server>/api/v1/user` (never print the token), then run the wait again",
            self.good_looks
        ))
    }
}

impl Probe for CiRunProbe<'_> {
    fn describe(&self) -> String {
        format!("CI run {} to complete", self.run)
    }
    fn poll(&mut self) -> Result<Poll, String> {
        let v = match self.http.get_json(&self.url, &self.token) {
            Ok(v) => v,
            Err(e) if is_refused(&e) && self.good_looks > 0 => return self.refused(&e),
            Err(e) => return Err(e),
        };
        if self.refused_in_a_row > 0 {
            self.notes.push(format!(
                "Gitea answers the token again after {} refused looks",
                self.refused_in_a_row
            ));
            self.refused_in_a_row = 0;
        }
        self.good_looks += 1;
        let status = v.get("status").and_then(Value::as_str).unwrap_or("unknown");
        let conclusion = v.get("conclusion").and_then(Value::as_str).unwrap_or("");
        let finished = matches!(status, "completed" | "success" | "failure" | "cancelled" | "skipped") || !conclusion.is_empty();
        if !finished {
            let still = format!("run {} is {status}", self.run);
            return Ok(self.red_so_far(&v).map_or(Poll::Pending(still), Poll::Told));
        }
        let result = if conclusion.is_empty() { status } else { conclusion };
        let text = format!("run {} finished: {result}", self.run);
        Ok(if result == "success" {
            Poll::Done(text)
        } else {
            Poll::Failed(text)
        })
    }
    fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }
    fn policy(&self) -> Policy {
        Policy {
            // A refused token after the hold is the hold's own end.
            permanent: |e| matches!(http_status(e), Some(403 | 404)) || e.contains("probably not wrong"),
            ..Policy::server()
        }
    }
    fn next_step(&self) -> String {
        format!(
            "open run {} in the browser to see which job is stuck; a queued run means no runner is free",
            self.run
        )
    }
}

/// A job log is a few MB; 64 MiB bounds a runaway one.
const LOG_BYTES: u64 = 64 << 20;

/// Which bytes of an answer are wanted.
struct Part {
    /// The first of them; 0 asks for the whole.
    from: u64,
    /// At most so many.
    at_most: u64,
}

/// The `Accept` value of an artifact download, the one request that follows redirects.
const ACCEPT_ZIP: &str = "application/zip";

/// One curl call per request, no retry: `curl`, with the URL and the Authorization header on standard input (`-K -`) so the token is in no argument list.
///
/// By default it has no last moment: a read goes on while bytes come.
#[derive(Default)]
pub struct CurlOnce {
    /// The last moment of the caller, which ends a read however many bytes still come.
    until: Option<Instant>,
}

impl CurlOnce {
    /// The seconds that are left.
    fn most(&self) -> Option<u32> {
        let left = self.until?.saturating_duration_since(Instant::now()).as_secs_f64().ceil();
        // Curl takes 0 for "no limit".
        Some((left as u32).max(1))
    }

    fn json(url: &str, token: &str, most: Option<u32>) -> Result<Value, String> {
        let body = CurlOnce::get(url, token, "application/json", 16 << 20, most)?;
        serde_json::from_slice(&body).map_err(|e| format!("the server's answer is not JSON: {e}"))
    }

    fn text(url: &str, token: &str, most: Option<u32>) -> Result<String, String> {
        let body = CurlOnce::get(url, token, "text/plain", LOG_BYTES, most)?;
        Ok(String::from_utf8_lossy(&body).into_owned())
    }

    /// One GET through curl: the body, at most `max_bytes`, within `most` seconds when the caller has a last moment.
    fn get(url: &str, token: &str, accept: &str, max_bytes: u64, most: Option<u32>) -> Result<Vec<u8>, String> {
        CurlOnce::request(
            "GET",
            url,
            token,
            accept,
            None,
            Part {
                from: 0,
                at_most: max_bytes,
            },
            most,
        )
    }

    /// The curl config of one request, every value through [`crate::curl_config`]. An empty token is an anonymous request (the planner reads
    /// public run lists without one).
    pub(crate) fn config(method: &str, url: &str, token: &str, accept: &str, body: Option<&str>) -> String {
        let mut out = curl_config::line("url", url);
        if !token.is_empty() {
            out.push_str(&curl_config::line("header", &format!("Authorization: token {token}")));
        }
        out.push_str(&curl_config::line("header", &format!("Accept: {accept}")));
        // An artifact download answers 302 to a signed URL on the same server (Gitea 28.4): follow it, a few hops at most.
        if accept == ACCEPT_ZIP {
            out.push_str("location\nmax-redirs = 3\n");
        }
        if method != "GET" {
            out.push_str(&curl_config::line("request", method));
        }
        if let Some(body) = body {
            out.push_str(&curl_config::line("header", "Content-Type: application/json"));
            out.push_str(&curl_config::line("data-binary", body));
        }
        out
    }

    /// What curl is told on its command line. Only a server that sends nothing ends a request, and the caller's last moment when there is one.
    fn limits(max_bytes: u64, most: Option<u32>) -> Vec<String> {
        // First: no ~/.curlrc, so only this config shapes the request.
        let mut args = ["-q", "-sS", "--fail-with-body", "-K", "-"].map(String::from).to_vec();
        args.extend(CONNECTS_WITHIN.map(String::from));
        args.extend(SILENT_SERVER.map(String::from));
        args.extend(["--max-filesize".into(), max_bytes.to_string()]);
        args.extend(CurlOnce::whole_time(most));
        args
    }

    fn whole_time(most: Option<u32>) -> Vec<String> {
        // clock: matter — what is left until the last moment that the caller gave; the wait ends then
        most.map(|seconds| vec!["--max-time".into(), seconds.to_string()])
            .unwrap_or_default()
    }

    /// One request through curl; a body is sent as JSON through the config on standard input (never an argument). It goes on while bytes come:
    /// curl gives up a server that sends none for five minutes (`paddock_proc::STALL`).
    fn request(
        method: &str,
        url: &str,
        token: &str,
        accept: &str,
        body: Option<&str>,
        part: Part,
        most: Option<u32>,
    ) -> Result<Vec<u8>, String> {
        use std::process::Stdio;
        // The one transport: a test never reaches the real CI server (ER-14), whichever reader or default chose it.
        crate::ci_server::check_url(url)?;
        // A line break would end the value and start a header of its own, so it is refused; every other character is escaped.
        if url.contains(['\n', '\r']) || token.contains(['\n', '\r']) {
            return Err("the URL or the token has a line break, which cannot be sent".into());
        }
        if method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(format!("{method:?} is not an HTTP method"));
        }
        let mut child = paddock_proc::command("curl")
            .args(CurlOnce::limits(part.at_most, most))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start curl: {e}"))?;
        let mut config = CurlOnce::config(method, url, token, accept, body);
        if part.from > 0 {
            config.push_str(&curl_config::line("range", &format!("{}-", part.from)));
        }
        let told = tell(&mut child, &config);
        let out = child.wait_with_output().map_err(|e| format!("curl failed: {e}"))?;
        if !out.status.success() {
            // An empty token would match between every character.
            let mask = |b: &[u8]| {
                let t = String::from_utf8_lossy(b).into_owned();
                if token.is_empty() { t } else { t.replace(token, "***") }
            };
            let (err, body) = (mask(&out.stderr), mask(&out.stdout));
            return Err(format!(
                "curl exited with {}: {} {}",
                exit_text(out.status),
                truncate(err.trim(), 200),
                truncate(body.trim(), 200)
            ));
        }
        told?;
        Ok(out.stdout)
    }
}

/// Gives curl its settings and closes its input. An error counts only when curl then ends well: else its own words say more.
fn tell(curl: &mut std::process::Child, settings: &str) -> Result<(), String> {
    let Some(mut stdin) = curl.stdin.take() else { return Ok(()) };
    stdin
        .write_all(settings.as_bytes())
        .map_err(|e| format!("curl did not read its settings: {e}"))
}

impl Http for CurlOnce {
    fn get_json(&mut self, url: &str, token: &str) -> Result<Value, String> {
        CurlOnce::json(url, token, self.most())
    }

    fn get_text(&mut self, url: &str, token: &str) -> Result<String, String> {
        CurlOnce::text(url, token, self.most())
    }

    fn get_from(&mut self, url: &str, token: &str, from: u64) -> Result<Vec<u8>, String> {
        CurlOnce::request(
            "GET",
            url,
            token,
            "text/plain",
            None,
            Part { from, at_most: LOG_BYTES },
            self.most(),
        )
    }

    fn get_bytes(&mut self, url: &str, token: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
        CurlOnce::get(url, token, ACCEPT_ZIP, max_bytes, self.most())
    }

    fn get_redirect(&mut self, url: &str, token: &str) -> Result<Option<String>, String> {
        use std::process::Stdio;
        if url.contains(['"', '\n', '\\']) || token.contains(['"', '\n', '\\']) {
            return Err("the URL or the token has a character that cannot be sent".into());
        }
        // The same shape as `request`: the URL and the header on standard input, so the token is in no argument list.
        let mut child = paddock_proc::command("curl")
            .args(["-q", "-sS", "-o", "/dev/null", "-w", "%{http_code} %{redirect_url}", "-K", "-"])
            .args(SILENT_SERVER)
            .args(CONNECTS_WITHIN)
            .args(CurlOnce::whole_time(self.most()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start curl: {e}"))?;
        let mut config = curl_config::line("url", url);
        if !token.is_empty() {
            config.push_str(&curl_config::line("header", &format!("Authorization: token {token}")));
        }
        let told = tell(&mut child, &config);
        let out = child.wait_with_output().map_err(|e| format!("curl failed: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "curl exited with {}: {}",
                exit_text(out.status),
                truncate(String::from_utf8_lossy(&out.stderr).trim(), 200)
            ));
        }
        told?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let (code, location) = text.split_once(' ').unwrap_or((text.as_str(), ""));
        Ok((code.starts_with('3') && !location.is_empty()).then(|| location.to_string()))
    }

    fn send_json(&mut self, method: &str, url: &str, token: &str, body: Option<&Value>) -> Result<Value, String> {
        let text = body.map(Value::to_string);
        let answer = CurlOnce::request(
            method,
            url,
            token,
            "application/json",
            text.as_deref(),
            Part {
                from: 0,
                at_most: 16 << 20,
            },
            self.most(),
        )?;
        if answer.iter().all(u8::is_ascii_whitespace) {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&answer).map_err(|e| format!("the server's answer is not JSON: {e}"))
    }
}

/// Answers this process has had from the server (a body, or a 4xx other than 401): once there is one, a read that meets a 401 is
/// held and retried by [`CurlHttp`] ([`Retrying`]); before it, a 401 is a wrong token and ends the call at once. A 5xx or a network
/// failure is retried on the first call too.
static GOOD_ANSWERS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The most a read tries again, its tries and its pauses together (backoff 2, 4, 8, 16, then 30 s). Cause: 2026-11-27/28, Gitea (it shares a
/// host with the CI lanes) refused valid tokens for at least 2.5 minutes under load. It ends one read with an `::error::` naming the
/// causes: the answer is not known. A wait asks again ([`Policy::outlasts`]).
pub const READ_HOLD: Duration = paddock_proc::STALL;

/// The HTTP status curl's `--fail-with-body` text carries (`returned error: 401`), if any.
pub(crate) fn http_status(error: &str) -> Option<u16> {
    let rest = error.split("error: ").nth(1)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|s| (100..600).contains(s))
}

/// Whether a read failed because the server is down, not because of what was asked: no status came back, or a proxy in front of it says
/// that nobody answers behind it.
pub(crate) fn is_down(error: &str) -> bool {
    is_blip(error) && http_status(error).is_none_or(|s| matches!(s, 502..=504))
}

/// How curl ended, in the same words on every system: Rust says "exit code" on Windows, and [`curl_exit`] would not know it there.
fn exit_text(status: std::process::ExitStatus) -> String {
    status
        .code()
        .map_or_else(|| status.to_string(), |code| format!("exit status: {code}"))
}

/// The exit status of a failed curl call, from the text of [`exit_text`] (`curl exited with exit status: 7: ...`).
fn curl_exit(error: &str) -> Option<u32> {
    let rest = error.split("exit status: ").nth(1)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// A failure that says nothing about the token and is worth another try at once: any 5xx, or curl failing at the network
/// (6 resolve, 7 connect, 28 timeout, 52 empty reply, 56 receive; the 2026-11-27 18:00 outage was connect timeouts).
fn is_blip(error: &str) -> bool {
    http_status(error).is_some_and(|s| s >= 500) || curl_exit(error).is_some_and(|c| matches!(c, 6 | 7 | 28 | 52 | 56))
}

/// Whether a write that failed surely did nothing: the server said no (4xx), or the question never reached it. After anything else, such as a
/// proxy's 502, a line that broke or no answer at all, it may have done it all the same.
pub(crate) fn surely_not_done(error: &str) -> bool {
    match (http_status(error), curl_exit(error)) {
        (Some(status), _) => (400..500).contains(&status) && status != 408,
        // Its settings, the address, no such host, no connection.
        (None, Some(code)) => matches!(code, 1..=3 | 5..=7),
        (None, None) => error.starts_with("cannot start curl"),
    }
}

/// A failure on this side: curl didn't start, or it refused what we told it (1 protocol, 2 start, 3 address). An answer that is no JSON is the
/// server's, or that of a proxy in front of it.
fn never_asked(error: &str) -> bool {
    match curl_exit(error) {
        Some(code) => matches!(code, 1..=3),
        None => http_status(error).is_none() && !error.contains("is not JSON"),
    }
}

/// The pause before retry `attempt` (0-based): 2, 4, 8, 16, then 30 s.
fn backoff(attempt: u32) -> Duration {
    Duration::from_secs([2, 4, 8, 16].get(attempt as usize).copied().unwrap_or(30))
}

/// Wraps an [`Http`]: READS (`get_json`, `get_text`) that meet a 5xx or a network failure, or a 401 after the process has had a good answer, are held and
/// retried with backoff for at most [`READ_HOLD`], with one `::warning::`, one recovery line, and at the end one error naming the
/// causes. Writes (`send_json`, `post_json`: a dispatch, a PUT, a DELETE) are passed on once, never retried: a retried dispatch could
/// start two runs. A 401 before any good answer is a wrong token and is returned at once.
pub struct Retrying<'g, H: Http> {
    inner: H,
    good: &'g std::sync::atomic::AtomicU32,
    sleep: Box<dyn FnMut(Duration) + 'g>,
    log: Box<dyn FnMut(&str) + 'g>,
    /// The time since the reader was made: a try that a silent server held counts as the pauses do.
    now: Box<dyn Fn() -> Duration + 'g>,
    /// Whether there is still time for a pause of this length; asked beside [`READ_HOLD`].
    time_for: Box<dyn Fn(Duration) -> bool + 'g>,
}

impl<'g, H: Http> Retrying<'g, H> {
    /// Over `inner`, counting good answers in `good`; `sleep` and `log` are the real ones outside the tests.
    pub fn new(
        inner: H,
        good: &'g std::sync::atomic::AtomicU32,
        sleep: Box<dyn FnMut(Duration) + 'g>,
        log: Box<dyn FnMut(&str) + 'g>,
        now: Box<dyn Fn() -> Duration + 'g>,
    ) -> Retrying<'g, H> {
        Retrying {
            inner,
            good,
            sleep,
            log,
            now,
            time_for: Box::new(|_| true),
        }
    }

    fn read<T>(&mut self, mut once: impl FnMut(&mut H) -> Result<T, String>) -> Result<T, String> {
        use std::sync::atomic::Ordering::Relaxed;
        let (begun, mut attempt, mut warned) = ((self.now)(), 0u32, false);
        loop {
            let looked = once(&mut self.inner);
            let waited = (self.now)().saturating_sub(begun);
            match looked {
                Ok(v) => {
                    if warned {
                        (self.log)(&format!(
                            "the server answers again after {attempt} retries and {}",
                            fmt_duration(waited)
                        ));
                    }
                    self.good.fetch_add(1, Relaxed);
                    return Ok(v);
                }
                // A 401 is held only after a good answer (before one it is a wrong token); a blip is held on the first call too.
                Err(e) if is_blip(&e) || (is_refused(&e) && self.good.load(Relaxed) > 0) => {
                    let pause = backoff(attempt);
                    if waited + pause > READ_HOLD || !(self.time_for)(pause) {
                        return Err(format!(
                            "{e}: the read kept failing for {} \
                             ({attempt} retries): Gitea or its proxy is overloaded or down, the network is down, or (for a 401 after earlier good answers) the token was revoked. Check with \
                             `curl -H \"Authorization: token $GITEA_TOKEN\" <server>/api/v1/user` (never print the token), then run again",
                            fmt_duration(waited)
                        ));
                    }
                    if !warned {
                        warned = true;
                        (self.log)(&format!(
                            "::warning::the server refused a read ({}); it answered earlier, so holding and retrying for up to {}",
                            http_status(&e).map_or("no status".to_string(), |s| format!("HTTP {s}")),
                            fmt_duration(READ_HOLD)
                        ));
                    }
                    (self.sleep)(pause);
                    attempt += 1;
                }
                Err(e) => {
                    // An answer such as 404 shows the server and the token work.
                    if http_status(&e).is_some_and(|s| (400..500).contains(&s) && s != 401) {
                        self.good.fetch_add(1, Relaxed);
                    }
                    return Err(e);
                }
            }
        }
    }
}

impl<H: Http> Http for Retrying<'_, H> {
    fn get_json(&mut self, url: &str, token: &str) -> Result<Value, String> {
        self.read(|h| h.get_json(url, token))
    }
    fn get_text(&mut self, url: &str, token: &str) -> Result<String, String> {
        self.read(|h| h.get_text(url, token))
    }
    fn get_from(&mut self, url: &str, token: &str, from: u64) -> Result<Vec<u8>, String> {
        self.read(|h| h.get_from(url, token, from))
    }
    fn get_bytes(&mut self, url: &str, token: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
        self.read(|h| h.get_bytes(url, token, max_bytes))
    }
    fn get_redirect(&mut self, url: &str, token: &str) -> Result<Option<String>, String> {
        self.read(|h| h.get_redirect(url, token))
    }
    fn send_json(&mut self, method: &str, url: &str, token: &str, body: Option<&Value>) -> Result<Value, String> {
        // Never retried: the call may have reached the server (a dispatch could start two runs).
        self.inner.send_json(method, url, token, body)
    }
}

/// The real HTTP for every caller without a last moment: [`CurlOnce`] under [`Retrying`], the good-answer count shared by the whole process.
pub struct CurlHttp;

/// [`CurlHttp`] for questions that must be over at a given moment, pauses and curl's own time included (`None`: no such moment). A write that
/// this cuts off may have reached the server all the same.
pub struct CurlUntil(Option<Instant>);

impl CurlUntil {
    /// From now on, for `most`.
    pub fn after(most: Duration) -> CurlUntil {
        // clock: matter — a person waits for the page, which then names what was not read
        CurlUntil(Instant::now().checked_add(most))
    }

    /// One try per question, with the same last moment: for a wait that itself asks again.
    fn once(&self) -> CurlOnce {
        CurlOnce { until: self.0 }
    }

    fn layer(&self) -> Retrying<'static, CurlOnce> {
        let until = self.0;
        let begun = Instant::now();
        let mut layer = Retrying::new(
            self.once(),
            &GOOD_ANSWERS,
            Box::new(std::thread::sleep),
            Box::new(|line| {
                paddock_cli::note(&mut std::io::stderr(), &format!("http: {line}"));
            }),
            Box::new(move || begun.elapsed()),
        );
        // clock: matter — the caller's own last moment: a person waits for the page, or it is the command's `--max`
        layer.time_for = Box::new(move |pause| until.is_none_or(|until| Instant::now() + pause < until));
        layer
    }
}

impl Http for CurlUntil {
    fn get_json(&mut self, url: &str, token: &str) -> Result<Value, String> {
        self.layer().get_json(url, token)
    }
    fn get_json_many(&mut self, urls: &[String], token: &str) -> Vec<Result<Value, String>> {
        together(urls, |u| CurlUntil(self.0).get_json(u, token))
    }
    fn get_text(&mut self, url: &str, token: &str) -> Result<String, String> {
        self.layer().get_text(url, token)
    }
    fn get_text_many(&mut self, urls: &[String], token: &str) -> Vec<Result<String, String>> {
        together(urls, |u| CurlUntil(self.0).get_text(u, token))
    }
    fn get_from(&mut self, url: &str, token: &str, from: u64) -> Result<Vec<u8>, String> {
        self.layer().get_from(url, token, from)
    }
    fn get_bytes(&mut self, url: &str, token: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
        self.layer().get_bytes(url, token, max_bytes)
    }
    fn get_redirect(&mut self, url: &str, token: &str) -> Result<Option<String>, String> {
        self.layer().get_redirect(url, token)
    }
    fn send_json(&mut self, method: &str, url: &str, token: &str, body: Option<&Value>) -> Result<Value, String> {
        self.layer().send_json(method, url, token, body)
    }
}

/// One curl for each url, all at once (a handful: the pages of one list); each keeps the shared retry layer of a single read.
fn together<T: Send>(urls: &[String], read: impl Fn(&str) -> Result<T, String> + Sync) -> Vec<Result<T, String>> {
    std::thread::scope(|s| {
        let handles: Vec<_> = urls.iter().map(|u| s.spawn(|| read(u))).collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|_| Err("a read of the server ended unexpectedly".into())))
            .collect()
    })
}

impl Http for CurlHttp {
    fn get_json(&mut self, url: &str, token: &str) -> Result<Value, String> {
        CurlUntil(None).get_json(url, token)
    }
    fn get_json_many(&mut self, urls: &[String], token: &str) -> Vec<Result<Value, String>> {
        CurlUntil(None).get_json_many(urls, token)
    }
    fn get_text_many(&mut self, urls: &[String], token: &str) -> Vec<Result<String, String>> {
        CurlUntil(None).get_text_many(urls, token)
    }
    fn get_text(&mut self, url: &str, token: &str) -> Result<String, String> {
        CurlUntil(None).get_text(url, token)
    }
    fn get_from(&mut self, url: &str, token: &str, from: u64) -> Result<Vec<u8>, String> {
        CurlUntil(None).get_from(url, token, from)
    }
    fn get_bytes(&mut self, url: &str, token: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
        CurlUntil(None).get_bytes(url, token, max_bytes)
    }
    fn get_redirect(&mut self, url: &str, token: &str) -> Result<Option<String>, String> {
        CurlUntil(None).get_redirect(url, token)
    }
    fn send_json(&mut self, method: &str, url: &str, token: &str, body: Option<&Value>) -> Result<Value, String> {
        CurlUntil(None).send_json(method, url, token, body)
    }
}

// ---- the command line ----

/// `wait`'s arguments.
#[derive(Args)]
#[command(group(ArgGroup::new("what").required(true).args(["plock", "pid", "file", "run", "ci_run", "until"])))]
pub struct WaitArgs {
    /// Gone with the queue: refused with the name of `--run`.
    #[arg(long, hide = true, value_name = "NAME")]
    plock: Option<String>,
    /// Until this process exits (checked by pid and start time).
    #[arg(long, value_name = "PID")]
    pid: Option<u32>,
    /// Watch this file (with --line).
    #[arg(long, value_name = "PATH", requires = "line")]
    file: Option<PathBuf>,
    /// The regular expression a line of --file must match.
    #[arg(long, value_name = "REGEX", requires = "file")]
    line: Option<String>,
    /// Until the throttled command with this run log has ended (`run`'s final record of the log: exit code, seconds, ran or hung).
    #[arg(long, value_name = "LOG")]
    run: Option<PathBuf>,
    /// Until this Gitea Actions run completes (the token is read from GITEA_TOKEN).
    #[arg(long, value_name = "ID")]
    pub(crate) ci_run: Option<u64>,
    /// With --ci-run: until the run has ended, whatever fails before. Without it the wait ends with 5 at the first job that is really red
    /// (a trial, a landing or a run by hand); the run goes on. A fault of the server or a runner ends nothing.
    #[arg(long, requires = "ci_run")]
    to_end: bool,
    /// Until this clock time (RFC 3339, for example 2026-12-14T22:30:00Z): a time given in advance.
    #[arg(long, value_name = "TIME")]
    until: Option<String>,
    /// The longest to wait, for example 90s, 10m, 2h. Required: a wait always ends.
    #[arg(long, value_name = "DURATION")]
    max: String,
    /// How often to look (default 2s; 15s for --ci-run).
    #[arg(long, value_name = "DURATION")]
    interval: Option<String>,
    /// Also accept a matching line that is already in the file (default: only lines written after the wait began).
    #[arg(long)]
    include_past: bool,
    /// The Gitea server for --ci-run.
    #[arg(long, default_value = crate::ci_server::REAL, requires = "ci_run")]
    pub(crate) server: String,
    /// The repository for --ci-run.
    #[arg(long, default_value = crate::ci_server::REPO, requires = "ci_run")]
    pub(crate) repo: String,
}

/// What `run_with` needs from the outside, so the tests can fake all of it.
pub struct Env<'a> {
    /// Environment variables.
    pub var: &'a dyn Fn(&str) -> Option<String>,
    /// Files.
    pub files: &'a dyn Files,
    /// HTTP.
    pub http: &'a mut dyn Http,
    /// What ends a `--ci-run` wait before its run has ended.
    pub run_look: &'a mut dyn RunLook,
    /// Whether the process `ProcessId` names is alive.
    pub alive: Box<dyn Fn(ProcessId) -> Presence>,
    /// The process with this pid now, if any.
    pub process: &'a dyn Fn(u32) -> Option<ProcessId>,
    /// A look at a pid, asked only when `process` finds no identity: only a proven `Gone` is "not running".
    pub look: &'a dyn Fn(u32) -> Presence,
    /// Where the locks of one wait per target are, for all worktrees (`None`: outside a repository, no lock is taken).
    pub locks: Option<crate::wait_lock::Locks<'a>>,
    /// Where the one-wait-per-worktree lock is (`None`: outside a repository, no lock is taken).
    pub worktree: Option<crate::wait_lock::WorktreeLocks<'a>>,
    /// The services a `--ci-run` wait holds for while they are down ([`crate::health`]); `None`: no health check.
    pub health: Option<Health<'a>>,
}

/// Runs the command against the real machine. `run_look`: what ends a `--ci-run` wait before its run has ended.
pub fn command(args: &WaitArgs, run_look: &mut dyn RunLook) -> Result<Report, CliError> {
    let var = crate::process_env::var;
    let here = repo_here();
    let presence = |id: ProcessId| id.presence();
    let mut begun = begin(parse_duration(&args.max).map_err(usage)?);
    // One look per poll: the probe holds through a refusal itself, in step with `--max` and its clock.
    let mut http = begun.http.once();
    let mut reach = crate::health::CurlReach;
    let vars: std::collections::HashMap<String, String> = crate::process_env::vars().collect();
    let services = wait_services(&args.server, &vars);
    let env = Env {
        var: &var,
        files: &DiskFiles,
        http: &mut http,
        run_look,
        alive: Box::new(ProcessId::presence),
        process: &ProcessId::of,
        look: &paddock_proc::presence,
        locks: here.as_ref().and_then(|h| real_locks(h, &presence)),
        worktree: here.as_ref().and_then(|h| real_worktree_locks(h, &presence)),
        health: args.ci_run.map(|_| Health::new(services, &mut reach)),
    };
    run_with(args, env, &mut begun.clock, &mut std::io::stderr())
}

/// The services a `--ci-run` wait holds on: Gitea only, and when a part of it fails that is said. Reading a run's state needs nothing else, so RustFS being down must not
/// hold a wait (or turn a run that already failed into "RustFS is down" at `--max`).
pub(crate) fn wait_services(server: &str, env: &std::collections::HashMap<String, String>) -> Vec<crate::health::Service> {
    let mut list = crate::health::services(server, env, false).0;
    list.push(crate::health::parts_to_say(server));
    list
}

/// The canonical absolute form of a path that may not exist yet, so one file has one name whatever folder it is asked from.
fn absolute(p: &Path) -> String {
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().map(|c| c.join(p)).unwrap_or_else(|_| p.to_path_buf())
    };
    crate::worktree::git::canonical(&abs).display().to_string()
}

/// The repository this wait runs in and its worktree's root. Without one there is no lock to take, and a line says why.
fn repo_here() -> Option<(crate::worktree::git::Repo, PathBuf)> {
    let look = || {
        let cwd = std::env::current_dir().map_err(|e| format!("the current folder is not known ({e})"))?;
        let repo = crate::worktree::git::Repo::discover(&cwd)?;
        let root = crate::worktree::git::git_at(&cwd).text(&["rev-parse", "--show-toplevel"])?;
        Ok::<_, String>((repo, crate::worktree::git::canonical(Path::new(root.trim()))))
    };
    look()
        .inspect_err(|why| eprintln!("wait: no lock of this repository ({why}); waiting without one"))
        // conformance: dropped-error — the line above has just said it
        .ok()
}

/// The lock folder under the repository's git common directory.
fn real_locks<'a>(
    (repo, _): &(crate::worktree::git::Repo, PathBuf),
    presence: &'a dyn Fn(ProcessId) -> Presence,
) -> Option<crate::wait_lock::Locks<'a>> {
    Some(crate::wait_lock::Locks {
        dir: crate::wait_lock::dir_for(&repo.common_dir),
        me: ProcessId::of(std::process::id())?,
        presence,
    })
}

/// The one-wait-per-worktree lock: keyed by the worktree root the wait runs in (`git rev-parse --show-toplevel`, canonical), kept in the
/// same folder as the per-target locks.
fn real_worktree_locks<'a>(
    (repo, root): &(crate::worktree::git::Repo, PathBuf),
    presence: &'a dyn Fn(ProcessId) -> Presence,
) -> Option<crate::wait_lock::WorktreeLocks<'a>> {
    Some(crate::wait_lock::WorktreeLocks {
        dir: crate::wait_lock::dir_for(&repo.common_dir),
        root: root.clone(),
        me: ProcessId::of(std::process::id())?,
        now_unix: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        // Self-declared like the worktree tool's caller (README: the guard hook passes it); none is the coordinator.
        owner: crate::process_env::var(paddock_ci_config::settings::PADDOCK_AGENT_ID.name).unwrap_or_default(),
        presence,
    })
}

fn usage(m: String) -> CliError {
    CliError::usage(m).with_hint("Run `./dev wait --help`.")
}

/// The running wait of a worktree in words: pid, start, target, `--max` and the time left.
fn describe_holder(h: &crate::wait_lock::Holder, now_unix: u64) -> String {
    format!(
        "pid {} (started {}) waits for {} (--max {}, {} left)",
        h.id.pid(),
        jiff::Timestamp::from_second(i64::try_from(h.began_unix).unwrap_or(0)).map_or_else(|_| "unknown".into(), |t| t.to_string()),
        h.target,
        fmt_duration(Duration::from_secs(h.max_secs)),
        fmt_duration(Duration::from_secs(h.left_secs(now_unix)))
    )
}

/// What a wait does while it queues behind another wait: it looks for its own signal and sleeps, never past its own `--max`.
struct Queue<'q, 'p> {
    /// The probe that was made when the command started; `None`: this wait can't look yet.
    probe: &'q mut Option<Box<dyn Probe + 'p>>,
    /// The least time between two looks.
    every: Duration,
    max: Duration,
    looked: Option<Duration>,
    /// What ended the queueing: the signal, or the error of a look that no later look can better.
    seen: Option<Result<Poll, String>>,
    /// The failed looks since the last answer: how many, and the last error.
    failed: Option<(u32, String)>,
}

impl Queue<'_, '_> {
    /// One pause; `false` ends the queueing: the signal came, or `--max` passed (after a last look).
    fn pause(&mut self, clock: &mut dyn Clock, d: Duration) -> bool {
        let now = clock.elapsed();
        let due = now >= self.max || self.looked.is_none_or(|at| now.saturating_sub(at) >= self.every);
        if due && let Some(probe) = self.probe.as_mut() {
            self.looked = Some(now);
            match probe.poll() {
                Ok(Poll::Pending(_) | Poll::Held(_)) => self.failed = None,
                // Any other error is no end here: the running wait looks too, and it gives up on a server that stays silent.
                Err(e) if !(probe.policy().permanent)(&e) => {
                    let looks = self.failed.take().map_or(1, |(n, _)| n + 1);
                    self.failed = Some((looks, e));
                }
                end => {
                    self.seen = Some(end);
                    return false;
                }
            }
        }
        if now >= self.max {
            return false;
        }
        clock.sleep(d.min(self.max - now));
        true
    }

    /// What to add to a wait that gives up in the queue: its own looks that failed since the last answer, if there were some.
    fn unread(&self) -> String {
        match &self.failed {
            Some((looks, error)) => format!("; this wait's own look failed ({looks} in a row): {error}"),
            None => String::new(),
        }
    }

    /// The end that was seen while queueing, as the wait's own.
    fn end(&mut self, elapsed: Duration, behind: &str, log: &mut dyn Write) -> Option<Outcome> {
        let said = |found: String| format!("{found} (seen while queued for {behind})");
        let outcome = match self.seen.take()? {
            Ok(Poll::Done(found)) => Outcome::Done {
                detail: said(found),
                elapsed,
            },
            Ok(Poll::Failed(found)) => Outcome::Failed {
                detail: said(found),
                elapsed,
            },
            Ok(Poll::Told(found)) => Outcome::Told {
                detail: said(found),
                elapsed,
            },
            // The report says it: this look, and those that failed before it.
            Err(error) => {
                return Some(Outcome::Broken {
                    error: said(error),
                    elapsed,
                    looks: self.failed.as_ref().map_or(1, |(n, _)| n + 1),
                });
            }
            Ok(Poll::Pending(_) | Poll::Held(_)) => return None,
        };
        let (how, detail) = match &outcome {
            Outcome::Failed { detail, .. } => ("ended", format!(", not well: {detail}")),
            Outcome::Done { detail, .. } => ("done", format!(": {detail}")),
            Outcome::Told { detail, .. } => ("told", format!(": {detail}")),
            _ => return None,
        };
        paddock_cli::note(log, &format!("wait: {how} after {}{detail}", fmt_duration(elapsed)));
        Some(outcome)
    }
}

/// Leaves how this wait ended for the waits of its worktree that joined it (user decision 738); only an event that ended is shared.
fn share(lock: Option<&crate::wait_lock::WorktreeLock>, outcome: &Outcome, position: Option<u64>, log: &mut dyn Write) {
    let Some(lock) = lock else { return };
    let (ok, detail, position) = match outcome {
        Outcome::Done { detail, .. } => (true, detail, position),
        Outcome::Failed { detail, .. } => (false, detail, None),
        // What was told is no end of the event: a joined wait looks itself, and sees the same red at once.
        Outcome::Told { .. } | Outcome::TimedOut { .. } | Outcome::Broken { .. } => return,
    };
    let detail = detail.clone();
    if let Err(e) = lock.share(&crate::wait_lock::Shared { ok, detail, position }) {
        paddock_cli::note(
            log,
            &format!("wait: the result was not shared with joined waits ({e}); they look themselves"),
        );
    }
}

/// Queues behind another wait on `target`, of any worktree. It looks for both; when it ends, this wait looks itself and sees the same. So nobody
/// who watches ends another wait. `None`: no lock could be taken, and this wait goes on without one (said in the log). `Err`: this wait ended in the queue.
fn queue_for_target(
    locks: &crate::wait_lock::Locks<'_>,
    target: &str,
    mut queue: Queue<'_, '_>,
    clock: &mut dyn Clock,
    log: &mut dyn Write,
) -> Result<Option<crate::wait_lock::WaitLock>, Outcome> {
    use crate::wait_lock::LockError;
    let mut behind: Option<String> = None;
    loop {
        let (pid, path) = match crate::wait_lock::acquire(locks, target) {
            Ok(lock) => return Ok(Some(lock)),
            Err(LockError::Held { pid, path }) => (pid, path),
            // This wait deletes nothing, so it needs no lock to be right: two waits only ask twice.
            Err(LockError::NotKnown(why) | LockError::Io(why)) => {
                paddock_cli::note(
                    log,
                    &format!("::warning::wait: {why}; this wait goes on without the lock, so there is nothing to do."),
                );
                return Ok(None);
            }
        };
        let who = behind.get_or_insert_with(|| {
            let who = if pid == 0 { "another wait".into() } else { format!("pid {pid}") };
            paddock_cli::note(
                log,
                &format!(
                    "wait: {who} already waits for {target}; this wait joins it and ends with the same event (ER-32: one looks for both; lock file {})",
                    path.display()
                ),
            );
            who
        });
        if !queue.pause(clock, crate::wait_lock::LOCK_LOOK) {
            let max = queue.max;
            let last = format!("{who} still waited for {target}{}", queue.unread());
            return Err(queue
                .end(clock.elapsed(), &format!("the wait of {who} on the same event"), log)
                .unwrap_or(Outcome::TimedOut { last, max }));
        }
    }
}

/// The command with its outside world passed in.
pub fn run_with(args: &WaitArgs, env: Env<'_>, clock: &mut dyn Clock, log: &mut dyn Write) -> Result<Report, CliError> {
    if args.plock.is_some() {
        return Err(usage(
            "--plock is gone with the queue it waited for: give --run <log>, the path `./dev throttle` prints first.".into(),
        ));
    }
    let max = parse_duration(&args.max).map_err(usage)?;
    if max.is_zero() || max > MAX_LIMIT {
        return Err(usage(format!("--max {} is out of range: use 1s to 24h.", args.max)));
    }
    let default_interval = if args.ci_run.is_some() || args.until.is_some() {
        Duration::from_secs(15)
    } else {
        Duration::from_secs(2)
    };
    let interval = match &args.interval {
        Some(i) => parse_duration(i).map_err(usage)?,
        None => default_interval,
    }
    .max(MIN_INTERVAL);

    // One waiter per target (ER-32): a second one queues behind the first ([`queue_for_target`]).
    // `--include-past` is part of the key: a wait that counts old lines is another wait than one that does not.
    let past = if args.include_past { " include-past" } else { "" };
    let target = if let Some(p) = args.pid {
        format!("pid:{p}")
    } else if let Some(f) = &args.file {
        // The canonical absolute path and the regex: another worktree's file, or another line of the same file, is another wait.
        format!("file:{} line:{}{past}", absolute(f), args.line.as_deref().unwrap_or_default())
    } else if let Some(l) = &args.run {
        format!("run:{}", absolute(l))
    } else if let Some(r) = args.ci_run {
        // A wait that is told of the first red ends before the run does, so it answers nobody who waits for the run's end.
        let what = if args.to_end { "ci-run" } else { "ci-run-first-red" };
        format!("{what}:{}/{}/{r}", args.server, args.repo)
    } else if let Some(t) = &args.until {
        format!("until:{t}")
    } else {
        String::new()
    };
    // What the wait looks at is fixed once, when the command starts, before it may queue for the lock below: the file, its start position
    // and the probe for a line wait, the process for a pid wait. A line written, or a pid reused, while it queued must not change it.
    let mut early: Option<Box<dyn Probe + '_>> = line_probe(args, env.files, log)?.map(|p| Box::new(p) as _);
    if let Some(pid) = args.pid {
        match (env.process)(pid) {
            Some(id) => early = Some(Box::new(PidProbe::new(id, env.alive))),
            // Running (or not known) but without a readable start time: said after the queue, only if this wait looks itself (a wait that
            // joins another one shares its result and needs no identity).
            None if (env.look)(pid) != Presence::Gone => {}
            None => {
                // Already gone: said and done before any queueing.
                paddock_cli::note(log, &format!("wait: pid {pid} is not running; nothing to wait for"));
                return Ok(Report::new(
                    json!({"kind": "pid", "result": "done", "detail": "not running at the start"}),
                    format!("pid {pid} is not running."),
                ));
            }
        }
    }
    if let Some(path) = &args.run {
        early = Some(Box::new(RunEndProbe::new(env.files, path.clone())));
    }
    // Where a line wait began reading: a joined wait's holder may have seen its event before this wait began (a service that said "ready"
    // and was restarted since); such a result is no answer to this wait, which then looks itself.
    let began_at = early.as_ref().and_then(|p| p.started_at());
    let accepts = move |r: &crate::wait_lock::Shared| match (r.position, began_at) {
        (Some(end), Some(began)) => end > began,
        _ => true,
    };
    // One waiter per worktree (ER-32): held for the whole wait, released on every way out (`_worktree` drops, the kernel frees it on a signal).
    // A second wait never ends the running one and is never refused (user decision 738): for the same target it joins it and shares its
    // result; for another target it waits for the lock first. Either is bounded by this wait's own --max.
    // The signal that comes while this wait queues ends it (looked at in every pause of the queue).
    let mut queue = Queue {
        probe: &mut early,
        every: Duration::ZERO,
        max,
        looked: None,
        seen: None,
        failed: None,
    };
    let slot = env.worktree.as_ref().map(|l| {
        let mut pause = |d: Duration| queue.pause(clock, d);
        // Said at once: the line is the start event of the waiting (ER-27), read while it goes on.
        crate::wait_lock::acquire_worktree_waiting(l, &target, max.as_secs(), &accepts, &mut pause, &mut |s| {
            let line = match s {
                crate::wait_lock::Said::Joining(h) => format!(
                    "wait: joining this worktree's running wait: {}; this wait shares its result (ER-32: one look at the event)",
                    describe_holder(h, l.now_unix)
                ),
                crate::wait_lock::Said::Waiting(h) => format!(
                    "wait: waiting for this worktree's running wait to end first: {} (ER-32: one wait at a time)",
                    describe_holder(h, l.now_unix)
                ),
                crate::wait_lock::Said::WaitingForSomebody(unread) => format!(
                    "wait: waiting for this worktree's running wait to end first; which one it is, is not known: {} (ER-32: one wait at a time)",
                    unread.map_or_else(
                        || "it has not said so".to_string(),
                        |why| format!("what it wrote about itself can't be read ({why})")
                    )
                ),
                crate::wait_lock::Said::OldEvent(h) => format!(
                    "wait: the joined wait (pid {}) ended on an event from before this wait began, so it is no answer to this wait; this wait looks itself",
                    h.id.pid()
                ),
                crate::wait_lock::Said::ResultUnread(h, why) => format!(
                    "wait: the joined wait (pid {}) ended, but its result can't be read ({why}); this wait looks itself",
                    h.id.pid()
                ),
                crate::wait_lock::Said::NothingShared(h) => format!(
                    "wait: the joined wait (pid {}) ended with no result to share (it told of a red while the run goes on, its own --max came, or it was stopped); this wait looks itself",
                    h.id.pid()
                ),
            };
            paddock_cli::note(log, &line);
        })
    });
    if let Some(outcome) = queue.end(clock.elapsed(), "this worktree's running wait", log) {
        return finish(kind_of(args), (outcome, String::new()), log);
    }
    let _worktree = match slot {
        Some(Err(crate::wait_lock::WaitingError::GaveUp { holder, path })) => {
            let who = holder.map_or_else(
                || "another wait in this worktree".to_string(),
                |h| format!("pid {} (waiting for {})", h.id.pid(), h.target),
            );
            let msg = format!(
                "::error::wait: gave up after {} (--max) waiting for this worktree's running wait, {who}, to end (ER-32){}.",
                fmt_duration(max),
                queue.unread()
            );
            // Not also written to the log: the error is printed once by the caller (one `::error::` line, not two).
            return Err(CliError::failure(msg).with_hint(format!(
                "Next: let it finish (it ends at its own --max) and run `./dev wait` again with a longer --max, or wait for the same target to share its result. Lock file: {}.",
                path.display()
            )));
        }
        Some(Err(crate::wait_lock::WaitingError::Io(e))) => {
            paddock_cli::note(log, &format!("wait: no worktree lock ({e}); waiting without one"));
            None
        }
        Some(Ok(crate::wait_lock::Slot::Joined { holder, result })) => {
            let elapsed = clock.elapsed();
            let detail = format!("{} (shared by the joined wait, pid {})", result.detail, holder.id.pid());
            let outcome = if result.ok {
                paddock_cli::note(log, &format!("wait: done after {}: {detail}", fmt_duration(elapsed)));
                Outcome::Done { detail, elapsed }
            } else {
                paddock_cli::note(log, &format!("wait: ended after {}, not well: {detail}", fmt_duration(elapsed)));
                Outcome::Failed { detail, elapsed }
            };
            // The kind is the wait's own, as for a line seen while queued: how it ended (shared, seen while queued, looked itself) is in the
            // detail, and a reader of the report asks what was waited for, not who looked.
            return finish(kind_of(args), (outcome, "read the joined wait's log".into()), log);
        }
        Some(Ok(crate::wait_lock::Slot::Taken { lock, .. })) => Some(lock),
        None => None,
    };
    if let Some(run) = args.ci_run {
        let token = (env.var)("GITEA_TOKEN")
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| usage("GITEA_TOKEN is not set; --ci-run needs it to ask the Gitea API (run `source ~/.zshenv`).".into()))?;
        let probe = CiRunProbe::new(env.http, &args.server, &args.repo, run, token.trim().to_string());
        early = Some(Box::new(if args.to_end { probe } else { probe.telling(env.run_look) }));
    }
    // One wait per event in the whole repository (ER-32). A clock time is read, not asked for: two waits for it disturb nobody.
    let _lock = match env.locks.as_ref().filter(|_| !target.is_empty() && args.until.is_none()) {
        None => None,
        Some(locks) => {
            let queue = Queue {
                probe: &mut early,
                every: if args.ci_run.is_some() { OWN_LOOK } else { Duration::ZERO },
                max,
                looked: None,
                seen: None,
                failed: None,
            };
            match queue_for_target(locks, &target, queue, clock, log) {
                Ok(lock) => lock,
                Err(outcome) => {
                    share(_worktree.as_ref(), &outcome, early.as_ref().and_then(|p| p.matched_end()), log);
                    let next = early.as_ref().map_or_else(String::new, |p| p.next_step());
                    return finish(kind_of(args), (outcome, next), log);
                }
            }
        }
    };
    let mut health = env.health;
    let kind;
    // Where the line wait saw its event, for the waits that joined it.
    let mut matched_end: Option<u64> = None;
    let outcome = if args.pid.is_some() {
        kind = "pid";
        let Some(mut probe) = early.take() else {
            // Running (or not known) but without a readable start time: it cannot be told from a recycled pid later.
            let pid = args.pid.unwrap_or_default();
            let why = format!(
                "pid {pid} cannot be identified because its start time cannot be read; wait on something else (a log line with --file, a CI run)"
            );
            paddock_cli::note(log, &format!("::error::wait: {why}"));
            return Err(CliError::failure(format!("{why}.")));
        };
        run_probe(&mut *probe, &mut health, clock, max, interval, log)
    } else if args.file.is_some() {
        kind = "file";
        let Some(mut probe) = early.take() else {
            return Err(CliError::failure(
                "the file probe was not made at the start (a bug of this command).",
            ));
        };
        let o = run_probe(&mut *probe, &mut health, clock, max, interval, log);
        matched_end = probe.matched_end();
        o
    } else if args.run.is_some() {
        kind = "run";
        let Some(mut probe) = early.take() else {
            return Err(CliError::failure(
                "the run probe was not made at the start (a bug of this command).",
            ));
        };
        run_probe(&mut *probe, &mut health, clock, max, interval, log)
    } else if args.ci_run.is_some() {
        kind = "ci-run";
        let Some(mut probe) = early.take() else {
            return Err(CliError::failure(
                "the CI probe was not made before the wait (a bug of this command).",
            ));
        };
        run_probe(&mut *probe, &mut health, clock, max, interval, log)
    } else if let Some(text) = &args.until {
        kind = "until";
        let ms = crate::rfc3339::parse_ms(text).ok_or_else(|| {
            usage(format!(
                "--until {text} is not an RFC 3339 time with a zone (for example 2026-12-14T22:30:00Z or 2026-12-15T06:30:00+08:00)."
            ))
        })?;
        let until = if ms < 0.0 { 0 } else { (ms / 1000.0).floor() as u64 };
        let mut probe = UntilProbe { text: text.clone() };
        wait_until(&mut probe, until, clock, max, interval, log)
    } else {
        return Err(usage(
            "say what to wait for: --pid, --file with --line, --run, --ci-run, or --until.".into(),
        ));
    };
    let (outcome, next) = outcome?;
    share(_worktree.as_ref(), &outcome, matched_end, log);
    finish(kind, (outcome, next), log)
}

fn run_probe(
    probe: &mut dyn Probe,
    health: &mut Option<Health<'_>>,
    clock: &mut dyn Clock,
    max: Duration,
    interval: Duration,
    log: &mut dyn Write,
) -> Result<(Outcome, String), CliError> {
    let outcome = wait_held(probe, health.as_mut(), clock, max, interval, log);
    // A service that is down at the end names its own next step; otherwise the probe's.
    let next = health.as_ref().and_then(Health::next_step).unwrap_or_else(|| probe.next_step());
    Ok((outcome, next))
}

/// What a wait waits for, as the report names it (`kind`): the same for every way it ends.
fn kind_of(args: &WaitArgs) -> &'static str {
    if args.pid.is_some() {
        "pid"
    } else if args.file.is_some() {
        "file"
    } else if args.run.is_some() {
        "run"
    } else if args.ci_run.is_some() {
        "ci-run"
    } else {
        "until"
    }
}

fn finish(kind: &str, (outcome, next): (Outcome, String), log: &mut dyn Write) -> Result<Report, CliError> {
    match outcome {
        Outcome::Told { detail, .. } => {
            paddock_cli::note(log, &format!("::error::wait: {detail}"));
            Err(CliError::new(paddock_cli::Exit::Findings, format!("{detail}.")).with_hint(
                "The run goes on and may find more. Next: repair this one now; `./dev wait --ci-run <run> --to-end --max 2h` waits for the rest, \
                 and the next push of a trial cancels the old run by itself.",
            ))
        }
        Outcome::Done { detail, elapsed } => Ok(Report::new(
            json!({"kind": kind, "result": "done", "detail": detail, "elapsedMs": elapsed.as_millis() as u64}),
            format!("Done after {}: {detail}", fmt_duration(elapsed)),
        )),
        Outcome::Failed { detail, .. } => {
            paddock_cli::note(log, &format!("::error::wait: {detail}"));
            Err(CliError::failure(format!("{detail}.")).with_hint("Read the run's log for the failing step."))
        }
        Outcome::TimedOut { last, max } => {
            // --max counts from this waiter's start, never from the start of what it waits for: the line names the waiter, so an
            // older waiter's ending is not read as this one's (2026-11-24).
            let msg = format!(
                "::error::wait: gave up after {} (--max) of this wait (waiter pid {}); last seen: {last}.",
                fmt_duration(max),
                std::process::id()
            );
            paddock_cli::note(log, &format!("{msg} Next: {next}"));
            Err(CliError::failure(msg).with_hint(format!("Next: {next}.")))
        }
        Outcome::Broken { error, elapsed, looks } => {
            let msg = format!(
                "::error::wait: the look failed ({looks} looks in a row) (the wait is {} old): {error}.",
                fmt_duration(elapsed)
            );
            paddock_cli::note(log, &msg);
            Err(CliError::failure(msg).with_hint("Fix the cause above, then run the wait again."))
        }
    }
}

#[cfg(test)]
mod tests {
    /// Run 9265's class: every value of the request config goes through the shared writer (`curl_config`), so a backslash or quote in the
    /// URL, the token or the body reaches curl as written.
    #[test]
    fn the_request_config_is_written_by_the_shared_curl_writer() {
        let c = CurlOnce::config(
            "POST",
            "https://h/a\\b?x=\"1\"",
            "t\\k\"n",
            "application/json",
            Some("{\"a\":\"b\\c\"}\n"),
        );
        for (k, v) in [
            ("url", "https://h/a\\b?x=\"1\""),
            ("header", "Authorization: token t\\k\"n"),
            ("header", "Accept: application/json"),
            ("request", "POST"),
            ("data-binary", "{\"a\":\"b\\c\"}\n"),
        ] {
            assert!(c.contains(&curl_config::line(k, v)), "{k}: {c}");
        }
        assert!(
            !CurlOnce::config("GET", "u", "", "a", None).contains("Authorization"),
            "an empty token is anonymous"
        );
        // An artifact download follows the server's redirect to its signed URL; a JSON request does not.
        assert!(CurlOnce::config("GET", "u", "t", ACCEPT_ZIP, None).contains("location\nmax-redirs = 3\n"));
        assert!(!c.contains("location"), "{c}");
    }

    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// A clock that only moves when the wait sleeps.
    #[derive(Default)]
    struct FakeClock {
        now: Duration,
        sleeps: Vec<Duration>,
        /// The wall clock at the start, in Unix seconds; `None`: this clock cannot say the time of day.
        wall: Option<u64>,
    }
    impl Clock for FakeClock {
        fn elapsed(&self) -> Duration {
            self.now
        }
        fn sleep(&mut self, d: Duration) {
            self.sleeps.push(d);
            self.now += d;
        }
        fn now_unix(&self) -> Option<u64> {
            self.wall.map(|w| w + self.now.as_secs())
        }
    }

    struct Never;
    impl Probe for Never {
        fn policy(&self) -> Policy {
            Policy::count()
        }
        fn describe(&self) -> String {
            "nothing".into()
        }
        fn poll(&mut self) -> Result<Poll, String> {
            Ok(Poll::Pending("still".into()))
        }
        fn next_step(&self) -> String {
            "none".into()
        }
        fn take_notes(&mut self) -> Vec<String> {
            Vec::new()
        }
    }

    #[test]
    fn a_stop_flag_ends_a_wait_at_once_and_an_unset_one_changes_nothing() {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let mut inner = FakeClock::default();
        {
            let mut c = StopClock::new(&mut inner, &stop);
            c.sleep(Duration::from_secs(5));
            assert_eq!(c.elapsed(), Duration::from_secs(5), "an unset flag is the inner clock");
        }
        assert_eq!(inner.sleeps.len(), 5, "sleeps go on in slices of a second");
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let mut c = StopClock::new(&mut inner, &stop);
        let mut out = Vec::new();
        // conformance: expiry-under-test — the stop flag must end a wait that would otherwise run for an hour
        let ended = wait_for(&mut Never, &mut c, Duration::from_secs(3600), Duration::from_secs(15), &mut out);
        assert!(matches!(ended, Outcome::TimedOut { .. }), "a stopped wait ends: {ended:?}");
    }

    /// Files in memory; `on_read` lets a test append to a file as time passes.
    #[derive(Default)]
    struct FakeFiles {
        files: RefCell<HashMap<PathBuf, Vec<u8>>>,
    }
    impl FakeFiles {
        fn put(&self, p: &str, text: &str) {
            self.files.borrow_mut().insert(PathBuf::from(p), text.as_bytes().to_vec());
        }
        fn append(&self, p: &str, text: &str) {
            self.files
                .borrow_mut()
                .entry(PathBuf::from(p))
                .or_default()
                .extend_from_slice(text.as_bytes());
        }
    }
    impl Files for FakeFiles {
        fn len(&self, p: &Path) -> std::io::Result<Option<u64>> {
            Ok(self.files.borrow().get(p).map(|b| b.len() as u64))
        }
        fn read_from(&self, p: &Path, offset: u64, max: u64) -> std::io::Result<Vec<u8>> {
            let f = self.files.borrow();
            let b = f.get(p).ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
            Ok(b.iter().skip(offset as usize).take(max as usize).copied().collect())
        }
    }

    /// A probe that answers from a script, one answer per poll (the last repeats), and can act on the fake clock's polls.
    struct Scripted {
        answers: Vec<Result<Poll, String>>,
        polls: usize,
    }
    impl Probe for Scripted {
        fn policy(&self) -> Policy {
            Policy::count()
        }
        fn describe(&self) -> String {
            "a scripted thing".into()
        }
        fn poll(&mut self) -> Result<Poll, String> {
            let i = self.polls.min(self.answers.len() - 1);
            self.polls += 1;
            self.answers[i].clone()
        }
        fn next_step(&self) -> String {
            "do the next thing".into()
        }
        fn take_notes(&mut self) -> Vec<String> {
            Vec::new()
        }
    }

    fn pending(t: &str) -> Result<Poll, String> {
        Ok(Poll::Pending(t.into()))
    }

    fn go(p: &mut dyn Probe, max: u64, interval: u64) -> (Outcome, String, FakeClock) {
        let mut clock = FakeClock::default();
        let mut log = Vec::new();
        let o = wait_for(p, &mut clock, Duration::from_secs(max), Duration::from_secs(interval), &mut log);
        (o, String::from_utf8(log).unwrap(), clock)
    }

    #[test]
    fn durations_print() {
        assert_eq!(fmt_duration(Duration::from_secs(5430)), "1h30m30s");
        assert_eq!(fmt_duration(Duration::from_secs(120)), "2m");
        assert_eq!(fmt_duration(Duration::from_millis(40)), "40ms");
    }

    #[test]
    fn done_ends_the_wait_with_phase_lines_and_no_extra_sleep() {
        let mut p = Scripted {
            answers: vec![pending("a"), pending("b"), Ok(Poll::Done("it happened".into()))],
            polls: 0,
        };
        let (o, log, clock) = go(&mut p, 600, 2);
        assert_eq!(
            o,
            Outcome::Done {
                detail: "it happened".into(),
                elapsed: Duration::from_secs(4)
            }
        );
        assert_eq!(clock.sleeps, [Duration::from_secs(2), Duration::from_secs(2)]);
        let first = format!(
            "wait: waiting for a scripted thing (max 10m from now, every 2s; waiter pid {})\n",
            std::process::id()
        );
        assert!(log.starts_with(&first), "{log}");
        assert!(log.contains("wait: done after 4s: it happened"), "{log}");
    }

    #[test]
    fn a_wait_that_never_ends_is_cut_at_max_not_one_interval_later() {
        let mut p = Scripted {
            answers: vec![pending("still nothing")],
            polls: 0,
        };
        let (o, log, clock) = go(&mut p, 70, 20);
        assert_eq!(
            o,
            Outcome::TimedOut {
                last: "still nothing".into(),
                max: Duration::from_secs(70)
            }
        );
        assert_eq!(clock.now, Duration::from_secs(70));
        assert_eq!(
            clock.sleeps.last(),
            Some(&Duration::from_secs(10)),
            "the last sleep is clipped to the limit"
        );
        assert_eq!(log.matches("still waiting after").count(), 1, "{log}");
        assert!(log.contains("limit 1m10s reached; last seen: still nothing"), "{log}");
    }

    #[test]
    fn failed_looks_are_tolerated_a_few_times_then_end_the_wait() {
        let mut p = Scripted {
            answers: vec![Err("HTTP 502".into()), Err("HTTP 502".into()), pending("back"), Err("x".into())],
            polls: 0,
        };
        let (o, _, _) = go(&mut p, 600, 2);
        // 2 errors, then a good poll resets the count, then errors forever.
        assert!(matches!(o, Outcome::Broken { ref error, .. } if error == "x"), "{o:?}");
        assert_eq!(p.polls, 3 + MAX_CONSECUTIVE_ERRORS as usize);
    }

    #[test]
    fn a_failed_ending_is_reported_as_failed() {
        let mut p = Scripted {
            answers: vec![Ok(Poll::Failed("run 9 finished: failure".into()))],
            polls: 0,
        };
        let (o, log, _) = go(&mut p, 60, 2);
        assert!(matches!(o, Outcome::Failed { .. }));
        assert!(log.contains("not well"), "{log}");
    }

    fn line_probe<'a>(files: &'a FakeFiles, re: &str, past: bool) -> LineProbe<'a> {
        LineProbe::new(files, PathBuf::from("/log"), Regex::new(re).unwrap(), "x".into(), past).unwrap()
    }

    #[test]
    fn a_line_probe_sees_only_new_lines_unless_past_is_asked_for() {
        let files = FakeFiles::default();
        files.put("/log", "old: ready\n");
        let mut p = line_probe(&files, "ready", false);
        assert!(matches!(p.poll().unwrap(), Poll::Pending(_)), "the old line is ignored");
        files.append("/log", "noise\nnew: re");
        assert!(matches!(p.poll().unwrap(), Poll::Pending(_)), "a partial line is not a line yet");
        files.append("/log", "ady\n");
        assert_eq!(p.poll().unwrap(), Poll::Done("line matched: new: ready".into()));
        let mut past = line_probe(&files, "old: ready", true);
        assert!(matches!(past.poll().unwrap(), Poll::Done(_)));
    }

    #[test]
    fn a_line_probe_waits_for_a_file_that_does_not_exist_yet_and_survives_rotation() {
        let files = FakeFiles::default();
        let mut p = line_probe(&files, "go", false);
        assert!(matches!(p.poll().unwrap(), Poll::Pending(t) if t.contains("does not exist")));
        files.put("/log", "a long first line of text\n");
        assert!(matches!(p.poll().unwrap(), Poll::Pending(_)));
        files.put("/log", "go\n"); // shorter than the offset: rotated
        assert!(matches!(p.poll().unwrap(), Poll::Done(_)));
    }

    #[test]
    fn a_pid_wait_follows_the_process_identity_not_the_number() {
        let id = ProcessId::of(std::process::id()).unwrap();
        let alive = std::rc::Rc::new(std::cell::Cell::new(3));
        let a = alive.clone();
        let mut p = PidProbe::new(
            id,
            Box::new(move |_| {
                a.set(a.get() - 1);
                if a.get() > 0 { Presence::Running } else { Presence::Gone }
            }),
        );
        let (o, log, _) = go(&mut p, 60, 1);
        assert!(
            matches!(o, Outcome::Done { elapsed, .. } if elapsed == Duration::from_secs(2)),
            "{o:?}"
        );
        assert!(log.contains("has exited"), "{log}");
    }

    /// The v4 artifact download answers 302 to a signed URL (Gitea 28.4, trial run 9272): get_bytes follows it, and a JSON GET does not.
    #[test]
    fn get_bytes_follows_the_redirect_of_an_artifact_download() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut c, _) = listener.accept().unwrap();
                let mut buf = [0u8; 2048];
                let n = c.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let reply = if req.starts_with("GET /zip ") {
                    format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/raw\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nPK!".to_string()
                };
                c.write_all(reply.as_bytes()).unwrap();
            }
        });
        let got = CurlHttp.get_bytes(&format!("http://127.0.0.1:{port}/zip"), "", 1024).unwrap();
        assert_eq!(got, b"PK!");
        server.join().unwrap();
    }

    /// A server that takes the connection and says nothing holds each try as long as curl waits; the moment is kept all the same.
    #[test]
    fn a_read_with_a_last_moment_ends_with_it() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/", listener.local_addr().unwrap().port());
        let begun = Instant::now();
        let e = CurlUntil::after(Duration::from_secs(1)).get_json(&url, "").unwrap_err();
        assert!(is_down(&e) && e.contains("kept failing"), "{e}");
        assert!(begun.elapsed() < paddock_proc::STALL, "{:?}", begun.elapsed());
        // A command's `--max` ends its writes and its other questions as well. The answer to a write is lost then, not the write.
        let mut command = begin(Duration::from_secs(1));
        let e = command.http.post_json(&url, "", &json!({})).unwrap_err();
        assert!(!surely_not_done(&e), "{e}");
        command.http.get_redirect(&url, "").unwrap_err();
        assert!(begun.elapsed() < paddock_proc::STALL, "{:?}", begun.elapsed());
    }

    /// The end of a command only ever comes nearer.
    #[test]
    fn a_last_moment_is_the_commands_and_can_only_come_sooner() {
        let s = Duration::from_secs;
        let mut clock = FakeClock::default();
        clock.sleep(s(40));
        let until = Until::test(s(60));
        assert_eq!(until.left(&clock), s(20));
        assert_eq!(until.sooner(&clock, s(5)).on_clock(), s(45));
        assert_eq!(until.sooner(&clock, s(500)), until);
        clock.sleep(s(100));
        assert_eq!(until.left(&clock), Duration::ZERO);
        assert_eq!(until.sooner(&clock, s(5)), until, "no time comes back");
    }

    /// Nothing listens for a moment, or curl can't start: five looks a second apart would end a wait of hours after four seconds.
    #[test]
    fn a_look_that_is_counted_is_not_repeated_at_once() {
        let mut http = FakeHttp {
            answers: vec![Err("cannot start curl: too many open files".into())],
            urls: vec![],
        };
        let mut probe = CiRunProbe::new(&mut http, "https://ci.example", "o/r", 77, "tok".into());
        let (o, log, clock) = go(&mut probe, 3600, 1);
        assert!(matches!(o, Outcome::Broken { .. }), "{o:?}\n{log}");
        assert_eq!(clock.sleeps, [Duration::from_secs(5); 4], "20 seconds in all");
    }

    /// The real bulk reader (`get_json_many`) asks together: three requests are held by the server until all three have arrived, so a
    /// reader that asked one after the other would never get its first answer. A failed url fails only its own slot.
    #[test]
    fn the_real_bulk_reader_asks_all_urls_at_once_and_keeps_the_order_and_each_error() {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let arrived = std::sync::Arc::new(AtomicUsize::new(0));
        let gate = std::sync::Arc::new((std::sync::Mutex::new(0usize), std::sync::Condvar::new()));
        let held_too_long = std::sync::Arc::new(AtomicUsize::new(0));
        let server = std::thread::spawn({
            let (arrived, held_too_long, gate) = (arrived.clone(), held_too_long.clone(), gate.clone());
            move || {
                let mut handlers = Vec::new();
                for _ in 0..3 {
                    let (mut c, _) = listener.accept().unwrap();
                    let (arrived, held_too_long, gate) = (arrived.clone(), held_too_long.clone(), gate.clone());
                    handlers.push(std::thread::spawn(move || {
                        let mut buf = [0u8; 2048];
                        let n = c.read(&mut buf).unwrap();
                        let req = String::from_utf8_lossy(&buf[..n]).to_string();
                        arrived.fetch_add(1, Ordering::SeqCst);
                        // Held until all three have arrived (a condition variable, never a sleep); a reader that asks one after the
                        // other never gets here: the test then hangs and nextest's one hang guard fails it (ER-12).
                        {
                            let (count, cv) = &*gate;
                            let mut n = count.lock().unwrap();
                            *n += 1;
                            cv.notify_all();
                            let _held = cv.wait_while(n, |n| *n < 3).unwrap();
                        }
                        if arrived.load(Ordering::SeqCst) < 3 {
                            held_too_long.fetch_add(1, Ordering::SeqCst);
                        }
                        let reply = if req.starts_with("GET /bad ") {
                            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                        } else {
                            let page = req.split(' ').nth(1).unwrap_or("").trim_start_matches('/').to_string();
                            let body = format!("{{\"page\":\"{page}\"}}");
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            )
                        };
                        c.write_all(reply.as_bytes()).unwrap();
                    }));
                }
                for h in handlers {
                    h.join().unwrap();
                }
            }
        });
        let urls: Vec<String> = ["a", "bad", "c"].iter().map(|p| format!("http://127.0.0.1:{port}/{p}")).collect();
        let got = CurlHttp.get_json_many(&urls, "");
        server.join().unwrap();
        assert_eq!(arrived.load(Ordering::SeqCst), 3);
        assert_eq!(
            held_too_long.load(Ordering::SeqCst),
            0,
            "the three requests were not in flight together"
        );
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].as_ref().unwrap()["page"], "a", "{got:?}");
        assert!(got[1].as_ref().unwrap_err().contains("404"), "{got:?}");
        assert_eq!(got[2].as_ref().unwrap()["page"], "c", "{got:?}");
    }

    #[test]
    fn a_pid_wait_that_cannot_read_the_process_table_never_reports_done() {
        let id = ProcessId::of(std::process::id()).unwrap();
        let mut p = PidProbe::new(id, Box::new(|_| Presence::Unknown));
        let (o, log, _) = go(&mut p, 10, 1);
        assert!(!matches!(o, Outcome::Done { .. }), "{o:?}");
        assert!(log.contains("cannot be read"), "{log}");
    }

    struct FakeHttp {
        answers: Vec<Result<Value, String>>,
        urls: Vec<String>,
    }
    impl Http for FakeHttp {
        fn get_json(&mut self, url: &str, _token: &str) -> Result<Value, String> {
            self.urls.push(url.to_string());
            let i = self.urls.len().min(self.answers.len()) - 1;
            self.answers[i].clone()
        }
    }

    #[test]
    fn a_ci_run_wait_polls_the_run_until_it_completes() {
        let mut http = FakeHttp {
            answers: vec![
                Ok(json!({"status": "queued"})),
                Ok(json!({"status": "in_progress"})),
                Ok(json!({"status": "completed", "conclusion": "success"})),
            ],
            urls: vec![],
        };
        let mut probe = CiRunProbe::new(&mut http, "https://ci.example/", "o/r", 77, "tok".into());
        let (o, _, _) = go(&mut probe, 600, 15);
        assert!(
            matches!(o, Outcome::Done { elapsed, .. } if elapsed == Duration::from_secs(30)),
            "{o:?}"
        );
        assert_eq!(http.urls[0], "https://ci.example/api/v1/repos/o/r/actions/runs/77");
        let mut http = FakeHttp {
            answers: vec![Ok(json!({"status": "completed", "conclusion": "failure"}))],
            urls: vec![],
        };
        let mut probe = CiRunProbe::new(&mut http, "https://ci.example", "o/r", 77, "tok".into());
        let (o, _, _) = go(&mut probe, 600, 15);
        assert!(
            matches!(o, Outcome::Failed { ref detail, .. } if detail.contains("failure")),
            "{o:?}"
        );
    }

    const REFUSED: &str = "curl exited with exit status: 22: curl: (22) The requested URL returned error: 401 {\"message\":\"invalid username, password or token\"}";

    /// A 401 that follows good looks in the same wait is not a wrong token (it worked): the wait holds through it, says so once
    /// and goes on when the server answers again (2026-11-27/28: five waiters ended on a 401 their own token had not earned).
    #[test]
    fn a_401_after_good_looks_is_held_through_and_named_once() {
        let mut answers = vec![Ok(json!({"status": "in_progress"})); 3];
        answers.extend(vec![Err(REFUSED.to_string()); 12]);
        answers.push(Ok(json!({"status": "completed", "conclusion": "success"})));
        let mut http = FakeHttp { answers, urls: vec![] };
        let mut probe = CiRunProbe::new(&mut http, "https://ci.example", "o/r", 77, "tok".into());
        let (o, log, _) = go(&mut probe, 3600, 15);
        assert!(matches!(o, Outcome::Done { .. }), "{o:?}\n{log}");
        assert_eq!(log.matches("::warning::wait: Gitea answered 401").count(), 1, "{log}");
        assert!(log.contains("answers the token again"), "{log}");
        assert!(!log.contains("look failed"), "a held 401 is not a failed look: {log}");
    }

    /// A 401 that never ends is still an end: one `::error::` that names the likely cause, not just "invalid token".
    #[test]
    fn a_401_that_outlasts_the_hold_ends_with_one_error_naming_the_cause() {
        let mut answers = vec![Ok(json!({"status": "in_progress"})); 2];
        answers.push(Err(REFUSED.to_string()));
        let mut http = FakeHttp { answers, urls: vec![] };
        let mut probe = CiRunProbe::new(&mut http, "https://ci.example", "o/r", 77, "tok".into());
        let (o, log, _) = go(&mut probe, 36000, 15);
        let Outcome::Broken { error, .. } = &o else {
            panic!("{o:?}\n{log}")
        };
        assert!(error.contains("worked 2 looks earlier"), "{error}");
        assert!(error.contains("/api/v1/user") && error.contains("revoked"), "{error}");
        assert!(!error.contains("tok\""), "no token: {error}");
        assert_eq!(log.matches("::warning::wait: Gitea answered 401").count(), 1, "{log}");
    }

    /// A 401 on the first look is a wrong token: no hold, the plain error (the existing five strikes).
    #[test]
    fn a_401_on_the_first_look_is_not_held() {
        let mut http = FakeHttp {
            answers: vec![Err(REFUSED.to_string())],
            urls: vec![],
        };
        let mut probe = CiRunProbe::new(&mut http, "https://ci.example", "o/r", 77, "tok".into());
        let (o, log, _) = go(&mut probe, 3600, 15);
        assert!(matches!(o, Outcome::Broken { .. }), "{o:?}");
        assert_eq!(
            http.urls.len(),
            MAX_CONSECUTIVE_ERRORS as usize,
            "a 401 before any good look keeps a few looks (Gitea refused valid tokens for 2.5 minutes), never the outage bound: {log}"
        );
    }

    const TIMED_OUT: &str =
        "curl exited with exit status: 28: curl: (28) Operation timed out after 20003 milliseconds with 0 bytes received ";
    const BAD_GATEWAY: &str = "curl exited with exit status: 22: curl: (22) The requested URL returned error: 502 ";
    const REFUSED_CONN: &str = "curl exited with exit status: 7: curl: (7) Failed to connect to ci.example port 443: Connection refused ";

    /// Answers by address: the run look follows `run` (the last repeats), the liveness address answers `health`.
    struct ByUrl {
        run: Vec<Result<Value, String>>,
        health: Result<Value, String>,
        run_calls: usize,
        health_calls: usize,
    }
    impl ByUrl {
        fn new(run: Vec<Result<Value, String>>, health: Result<Value, String>) -> ByUrl {
            ByUrl {
                run,
                health,
                run_calls: 0,
                health_calls: 0,
            }
        }
    }
    impl Http for ByUrl {
        fn get_json(&mut self, url: &str, _token: &str) -> Result<Value, String> {
            if url.ends_with("/api/healthz") {
                self.health_calls += 1;
                return self.health.clone();
            }
            let i = self.run_calls.min(self.run.len() - 1);
            self.run_calls += 1;
            self.run[i].clone()
        }
    }
    fn run_going() -> Result<Value, String> {
        Ok(json!({"status": "in_progress"}))
    }
    fn run_done() -> Result<Value, String> {
        Ok(json!({"status": "completed", "conclusion": "success"}))
    }
    fn outage_of(n: usize, error: &str) -> Vec<Result<Value, String>> {
        let mut v = vec![run_going(); 3];
        v.extend(vec![Err(error.to_string()); n]);
        v.push(run_done());
        v
    }

    /// 2026-12-21, landing 53: five timed-out looks ended a wait on a server that answered again two minutes later. The count is
    /// gone for a CI run: a silent server is waited out by time, and the wait ends green when the run does.
    #[test]
    fn a_server_that_stays_silent_for_a_while_is_waited_out_and_the_run_is_still_seen_to_finish() {
        let mut http = ByUrl::new(outage_of(20, TIMED_OUT), Ok(json!({"status": "pass"})));
        let mut probe = CiRunProbe::new(&mut http, "https://ci.example", "o/r", 77, "tok".into());
        let (o, log, _) = go(&mut probe, 36000, 15);
        assert!(
            matches!(o, Outcome::Done { .. }),
            "20 failed looks are not the end of a wait: {o:?}\n{log}"
        );
        assert!(log.contains("the server answers again after"), "{log}");
        assert!(log.contains("20 looks"), "the line says how many looks it was gone: {log}");
    }

    #[test]
    fn timeouts_refused_connections_and_5xx_are_all_waited_out() {
        for error in [TIMED_OUT, BAD_GATEWAY, REFUSED_CONN] {
            let mut http = ByUrl::new(outage_of(12, error), Err("down".into()));
            let mut probe = CiRunProbe::new(&mut http, "https://ci.example", "o/r", 77, "tok".into());
            let (o, log, _) = go(&mut probe, 36000, 15);
            assert!(matches!(o, Outcome::Done { .. }), "{error}: {o:?}\n{log}");
        }
    }

    /// However long the server is away, and whatever its silence looks like: the run goes on without us, so only `--max` ends the wait.
    #[test]
    fn only_max_ends_a_wait_on_a_server_that_does_not_answer() {
        const TOO_MANY: &str = "curl exited with exit status: 22: curl: (22) The requested URL returned error: 429 ";
        const A_PAGE: &str = "the server's answer is not JSON: expected value at line 1 column 1";
        for error in [TIMED_OUT, BAD_GATEWAY, REFUSED_CONN, TOO_MANY, A_PAGE] {
            // One look a minute at the longest pause: at once, under and over the former 30 minutes, and ten times that.
            for looks in [1, 25, 40, 300] {
                let mut http = ByUrl::new(outage_of(looks, error), Err("down".into()));
                let mut probe = CiRunProbe::new(&mut http, "https://ci.example", "o/r", 77, "tok".into());
                let (o, log, _) = go(&mut probe, 36000, 15);
                assert!(matches!(o, Outcome::Done { .. }), "{error}, {looks} looks: {o:?}\n{log}");
            }
            let mut http = ByUrl::new(vec![run_going(), Err(error.to_string())], Err("down".into()));
            let mut probe = CiRunProbe::new(&mut http, "https://ci.example", "o/r", 77, "tok".into());
            let (o, _, clock) = go(&mut probe, 36000, 15);
            assert_eq!(clock.now, Duration::from_secs(36000), "{error}: ends exactly at --max");
            let msg = finish("--ci-run", (o, "next".into()), &mut Vec::new()).unwrap_err().message;
            assert!(
                msg.contains("(--max)") && msg.contains("in a row, for 9h"),
                "it names the silence: {msg}"
            );
        }
    }

    /// What no later look can change gets a few looks: curl isn't there, or it doesn't take what we tell it.
    #[test]
    fn a_question_that_never_left_this_machine_is_not_asked_until_max() {
        for error in [
            "cannot start curl: not found",
            "curl exited with exit status: 3: curl: (3) URL rejected ",
        ] {
            let mut http = ByUrl::new(vec![Err(error.to_string())], Err("down".into()));
            let mut probe = CiRunProbe::new(&mut http, "https://ci.example", "o/r", 77, "tok".into());
            let (o, log, _) = go(&mut probe, 36000, 15);
            assert!(matches!(o, Outcome::Broken { looks: 5, .. }), "{error}: {o:?}\n{log}");
        }
    }

    #[test]
    fn an_outage_never_passes_max() {
        let mut http = ByUrl::new(vec![run_going(), Err(TIMED_OUT.to_string())], Ok(json!({"status": "pass"})));
        let mut probe = CiRunProbe::new(&mut http, "https://ci.example", "o/r", 77, "tok".into());
        let (o, log, clock) = go(&mut probe, 600, 15);
        assert!(matches!(o, Outcome::TimedOut { .. }), "{o:?}\n{log}");
        assert_eq!(clock.now, Duration::from_secs(600), "ends exactly at --max");
    }

    #[test]
    fn the_pauses_between_failed_looks_grow_to_a_cap_and_start_over_after_an_answer() {
        let mut answers = vec![run_going()];
        answers.extend(vec![Err(TIMED_OUT.to_string()); 8]);
        answers.push(run_going());
        answers.push(Err(TIMED_OUT.to_string()));
        answers.push(run_done());
        let mut http = ByUrl::new(answers, Ok(json!({"status": "pass"})));
        let mut probe = CiRunProbe::new(&mut http, "https://ci.example", "o/r", 77, "tok".into());
        let (o, log, clock) = go(&mut probe, 36000, 15);
        assert!(matches!(o, Outcome::Done { .. }), "{o:?}\n{log}");
        let s = |n: u64| Duration::from_secs(n);
        // pending: 15; failures: 15, 30, 60, 60 ...; after an answer: 15; one failure: 15
        assert_eq!(
            &clock.sleeps[..6],
            &[s(15), s(15), s(30), s(60), s(60), s(60)],
            "{:?}",
            clock.sleeps
        );
        assert_eq!(
            &clock.sleeps[9..],
            &[s(15), s(15)],
            "the pause starts over after an answer: {:?}",
            clock.sleeps
        );
    }

    #[test]
    fn a_forbidden_token_and_a_missing_run_end_at_once() {
        for code in ["403", "404"] {
            let error = format!("curl exited with exit status: 22: curl: (22) The requested URL returned error: {code} ");
            let mut http = ByUrl::new(vec![Err(error)], Ok(json!({"status": "pass"})));
            let mut probe = CiRunProbe::new(&mut http, "https://ci.example", "o/r", 77, "tok".into());
            let (o, log, clock) = go(&mut probe, 36000, 15);
            assert!(matches!(o, Outcome::Broken { .. }), "{code}: {o:?}\n{log}");
            assert_eq!(http.run_calls, 1, "{code}: one look");
            assert!(clock.sleeps.is_empty(), "{code}: no pause");
        }
    }

    /// Test the way the command runs (2026-12-21, the second time tonight): a real `--ci-run` wait runs inside the health gate
    /// (`health::Held`), so the policy of the CI probe has to pass through it. Gitea's version address answers 200 the whole time and
    /// the run read times out twenty times, as in landing 53.
    #[test]
    fn through_the_health_gate_a_silent_run_read_is_waited_out_and_the_run_is_still_seen_to_finish() {
        use crate::health::Reach;
        let mut answers = vec![Ok(json!({"status": "in_progress"})); 3];
        answers.extend(vec![Err(TIMED_OUT.to_string()); 20]);
        answers.push(Ok(json!({"status": "completed", "conclusion": "success"})));
        let mut http = FakeHttp { answers, urls: vec![] };
        let mut reach = crate::health::tests::Scripted::new().script("api/v1/version", vec![Reach::Answered(200)]);
        let (r, log) = run_held(&args(&["--ci-run", "77", "--max", "3h"]), &mut http, &mut reach);
        assert!(r.is_ok(), "{:?}\n{log}", r.err().map(|e| e.message));
        assert_eq!(http.urls.len(), 24, "every look was made: {log}");
        assert!(
            log.contains("server slow"),
            "the version address answered while the read failed: {log}"
        );
        assert_eq!(log.matches("server slow").count(), 1, "once per outage: {log}");
    }

    #[test]
    fn through_the_health_gate_a_missing_run_is_one_look_and_a_wrong_token_a_few() {
        use crate::health::Reach;
        let missing = "curl exited with exit status: 22: curl: (22) The requested URL returned error: 404 ";
        let mut http = FakeHttp {
            answers: vec![Err(missing.to_string())],
            urls: vec![],
        };
        let mut reach = crate::health::tests::Scripted::new().script("api/v1/version", vec![Reach::Answered(200)]);
        let (r, log) = run_held(&args(&["--ci-run", "77", "--max", "3h"]), &mut http, &mut reach);
        assert!(r.is_err(), "{log}");
        assert_eq!(http.urls.len(), 1, "a missing run does not appear by looking again: {log}");
        // A 401 before any good look keeps a few looks (Gitea refused valid tokens for 2.5 minutes, runs 9284 to 9321), never half an hour.
        let mut http = FakeHttp {
            answers: vec![Err(REFUSED.to_string())],
            urls: vec![],
        };
        let mut reach = crate::health::tests::Scripted::new().script("api/v1/version", vec![Reach::Answered(200)]);
        let (r, log) = run_held(&args(&["--ci-run", "77", "--max", "3h"]), &mut http, &mut reach);
        assert!(r.is_err(), "{log}");
        assert_eq!(http.urls.len(), MAX_CONSECUTIVE_ERRORS as usize, "{log}");
        assert!(!log.contains("server slow"), "a wrong token is not a slow server: {log}");
    }

    /// A: one 401 after several timeouts is one refused look, not five: the wait goes on and ends green.
    #[test]
    fn one_401_after_timeouts_does_not_end_a_fresh_wait() {
        let mut answers = vec![run_going()];
        answers.extend(vec![Err(TIMED_OUT.to_string()); 4]);
        answers.push(Err(REFUSED.to_string()));
        answers.push(run_done());
        let mut http = ByUrl::new(answers, Ok(json!({"status": "pass"})));
        let mut probe = CiRunProbe::new(&mut http, "https://ci.example", "o/r", 77, "tok".into());
        let (o, log, _) = go(&mut probe, 36000, 15);
        assert!(matches!(o, Outcome::Done { .. }), "{o:?}\n{log}");
    }

    /// A: a probe that counts looks starts again after a hold (the looks before it are not the looks after it).
    #[test]
    fn a_counting_probe_starts_its_count_again_after_a_hold() {
        let err = || Err("unreadable".to_string());
        let mut p = Scripted {
            answers: vec![
                err(),
                err(),
                err(),
                err(),
                Ok(Poll::Held("down".into())),
                err(),
                err(),
                err(),
                err(),
                Ok(Poll::Done("ok".into())),
            ],
            polls: 0,
        };
        let (o, log, _) = go(&mut p, 36000, 15);
        assert!(
            matches!(o, Outcome::Done { .. }),
            "four, a hold, four: no five in a row: {o:?}\n{log}"
        );
    }

    /// B and C, through the gate as the command runs it: the inner probe's note (the held 401) reaches the log, and a wrong token is
    /// not called "server slow".
    #[test]
    fn through_the_health_gate_the_inner_notes_reach_the_log_and_a_wrong_token_is_not_slow() {
        use crate::health::Reach;
        let mut answers = vec![Ok(json!({"status": "in_progress"})); 2];
        answers.extend(vec![Err(REFUSED.to_string()); 3]);
        answers.push(Ok(json!({"status": "completed", "conclusion": "success"})));
        let mut http = FakeHttp { answers, urls: vec![] };
        let mut reach = crate::health::tests::Scripted::new().script("api/v1/version", vec![Reach::Answered(200)]);
        let (r, log) = run_held(&args(&["--ci-run", "77", "--max", "3h"]), &mut http, &mut reach);
        assert!(r.is_ok(), "{:?}\n{log}", r.err().map(|e| e.message));
        assert!(log.contains("Gitea answered 401"), "the held 401 is in the real log: {log}");
        assert!(!log.contains("server slow"), "a refused token is not a slow server: {log}");
    }

    /// The review's P1 of 8843097e18: Gitea down for 35 minutes (held), then ONE 502 while the proxy warms up. The error clock ran through
    /// the hold, so that one look ended the wait with "the looks failed for 35m in a row".
    #[test]
    fn one_failed_look_after_a_long_hold_does_not_end_the_wait() {
        use crate::health::Reach;
        let bad_gateway = "curl exited with exit status: 22: curl: (22) The requested URL returned error: 502 ";
        let answers = vec![
            Ok(json!({"status": "in_progress"})),
            Err(TIMED_OUT.to_string()),
            Err(bad_gateway.to_string()),
            Ok(json!({"status": "completed", "conclusion": "success"})),
        ];
        let mut http = FakeHttp { answers, urls: vec![] };
        let mut version = vec![Reach::Answered(200), Reach::Answered(200)];
        version.extend(vec![Reach::Down("connection refused".into()); 140]);
        version.push(Reach::Answered(200));
        let mut reach = crate::health::tests::Scripted::new().script("api/v1/version", version);
        let (r, log) = run_held(&args(&["--ci-run", "77", "--max", "3h"]), &mut http, &mut reach);
        assert!(
            r.is_ok(),
            "one 502 after a 35-minute hold is one look: {:?}\n{log}",
            r.err().map(|e| e.message)
        );
        assert_eq!(http.urls.len(), 4, "{log}");
    }

    /// A wait until a time has no notes of its own (the mutant `vec![String::new()]` wrote an empty "wait: " line).
    #[test]
    fn a_wait_until_a_time_writes_no_notes_of_its_own() {
        let mut p = UntilProbe { text: "10:00".into() };
        assert!(p.take_notes().is_empty());
    }

    /// An ending by count says how many looks.
    #[test]
    fn an_ending_by_count_says_how_many_looks_failed() {
        let o = Outcome::Broken {
            error: "unreadable".into(),
            elapsed: Duration::from_secs(60),
            looks: 5,
        };
        let msg = finish("--ci-run", (o, "next".into()), &mut Vec::new()).unwrap_err().message;
        assert!(msg.contains("the look failed (5 looks in a row)"), "{msg}");
    }

    /// The other probes keep the count: a file that cannot be read five times in a row is not waited out for half an hour.
    #[test]
    fn a_probe_that_does_not_wait_a_server_out_ends_after_five_failed_looks() {
        struct Broke;
        impl Probe for Broke {
            fn policy(&self) -> Policy {
                Policy::count()
            }
            fn describe(&self) -> String {
                "x".into()
            }
            fn poll(&mut self) -> Result<Poll, String> {
                Err("unreadable".into())
            }
            fn next_step(&self) -> String {
                "none".into()
            }
            fn take_notes(&mut self) -> Vec<String> {
                Vec::new()
            }
        }
        let (o, log, clock) = go(&mut Broke, 36000, 15);
        assert!(matches!(o, Outcome::Broken { .. }), "{o:?}\n{log}");
        assert_eq!(clock.sleeps.len(), (MAX_CONSECUTIVE_ERRORS - 1) as usize);
    }

    /// RetryScript answers for the shared retry layer: reads pop `gets` (the last repeats), writes are counted.
    struct RetryScript {
        gets: Vec<Result<Value, String>>,
        get_calls: usize,
        sends: usize,
        send_answer: Result<Value, String>,
    }
    impl RetryScript {
        fn new(gets: Vec<Result<Value, String>>) -> RetryScript {
            RetryScript {
                gets,
                get_calls: 0,
                sends: 0,
                send_answer: Err("curl exited with exit status: 22: curl: (22) The requested URL returned error: 503".into()),
            }
        }
    }
    impl Http for RetryScript {
        fn get_json(&mut self, _url: &str, _token: &str) -> Result<Value, String> {
            self.get_calls += 1;
            self.gets[self.get_calls.min(self.gets.len()) - 1].clone()
        }
        fn send_json(&mut self, _m: &str, _url: &str, _token: &str, _body: Option<&Value>) -> Result<Value, String> {
            self.sends += 1;
            self.send_answer.clone()
        }
    }

    const UNAVAILABLE: &str = "curl exited with exit status: 22: curl: (22) The requested URL returned error: 503 upstream down";

    /// Runs `f` over a [`Retrying`] with `good` answers already counted; returns the result, the pauses and the log lines.
    fn through<T>(inner: &mut RetryScript, good: u32, f: impl FnOnce(&mut dyn Http) -> T) -> (T, Vec<Duration>, Vec<String>) {
        let counter = std::sync::atomic::AtomicU32::new(good);
        let (sleeps, lines) = (RefCell::new(Vec::<Duration>::new()), RefCell::new(Vec::new()));
        let out = {
            let mut r = Retrying::new(
                inner,
                &counter,
                Box::new(|d| sleeps.borrow_mut().push(d)),
                Box::new(|l| lines.borrow_mut().push(l.to_string())),
                Box::new(|| sleeps.borrow().iter().sum()),
            );
            f(&mut r)
        };
        (out, sleeps.into_inner(), lines.into_inner())
    }

    impl Http for &mut RetryScript {
        fn get_json(&mut self, url: &str, token: &str) -> Result<Value, String> {
            (**self).get_json(url, token)
        }
        fn send_json(&mut self, m: &str, url: &str, token: &str, body: Option<&Value>) -> Result<Value, String> {
            (**self).send_json(m, url, token, body)
        }
    }

    #[test]
    fn a_read_after_a_good_answer_rides_out_a_401_and_a_5xx_with_backoff() {
        let mut http = RetryScript::new(vec![
            Err(REFUSED.into()),
            Err(UNAVAILABLE.into()),
            Err(REFUSED.into()),
            Ok(json!({"a": 1})),
        ]);
        let (r, sleeps, lines) = through(&mut http, 1, |h| h.get_json("u", "t"));
        assert_eq!(r.unwrap(), json!({"a": 1}));
        assert_eq!(sleeps, [2, 4, 8].map(Duration::from_secs));
        assert_eq!(lines.iter().filter(|l| l.starts_with("::warning::")).count(), 1, "{lines:?}");
        assert!(lines.last().unwrap().contains("answers again after 3 retries"), "{lines:?}");
    }

    #[test]
    fn a_first_call_5xx_or_connect_failure_is_retried_but_a_first_call_401_is_not() {
        const CONNECT: &str = "curl exited with exit status: 7: curl: (7) Failed to connect to host port 443";
        for blip in [UNAVAILABLE, CONNECT] {
            let mut http = RetryScript::new(vec![Err(blip.into()), Err(blip.into()), Ok(json!({"a": 1}))]);
            let (r, sleeps, lines) = through(&mut http, 0, |h| h.get_json("u", "t"));
            assert_eq!(r.unwrap(), json!({"a": 1}), "{blip}");
            assert_eq!(sleeps, [2, 4].map(Duration::from_secs), "{blip}");
            assert_eq!(lines.iter().filter(|l| l.starts_with("::warning::")).count(), 1, "{lines:?}");
        }
        let mut http = RetryScript::new(vec![Err(REFUSED.into())]);
        let (r, sleeps, _) = through(&mut http, 0, |h| h.get_json("u", "t"));
        assert!(
            r.is_err() && sleeps.is_empty() && http.get_calls == 1,
            "a first-call 401 is a wrong token"
        );
    }

    #[test]
    fn a_read_before_any_good_answer_is_a_wrong_token_and_is_not_retried() {
        let mut http = RetryScript::new(vec![Err(REFUSED.into())]);
        let (r, sleeps, lines) = through(&mut http, 0, |h| h.get_json("u", "t"));
        assert!(r.unwrap_err().contains("401"));
        assert!(sleeps.is_empty() && lines.is_empty(), "{sleeps:?} {lines:?}");
        assert_eq!(http.get_calls, 1);
    }

    #[test]
    fn a_read_that_keeps_failing_ends_within_the_hold_with_one_error_naming_the_causes() {
        let mut http = RetryScript::new(vec![Err(UNAVAILABLE.into())]);
        let (r, sleeps, lines) = through(&mut http, 1, |h| h.get_json("u", "tok-secret"));
        let e = r.unwrap_err();
        assert!(
            e.contains("503") && e.contains("overloaded or down") && e.contains("revoked"),
            "{e}"
        );
        assert!(!e.contains("tok-secret"));
        assert!(sleeps.iter().sum::<Duration>() <= READ_HOLD && sleeps.iter().sum::<Duration>() > READ_HOLD - Duration::from_secs(31));
        assert_eq!(lines.iter().filter(|l| l.starts_with("::warning::")).count(), 1, "{lines:?}");
    }

    /// Curl gives up a silent server after five minutes. That was its time: fourteen such tries would be over an hour for one read.
    #[test]
    fn a_try_that_took_the_whole_hold_is_not_followed_by_another() {
        for (took, calls) in [(READ_HOLD, 1), (READ_HOLD / 2, 2), (Duration::ZERO, 2)] {
            let mut http = RetryScript::new(vec![Err(TIMED_OUT.into()), Ok(json!(1))]);
            let tries = std::cell::Cell::new(0);
            let good = std::sync::atomic::AtomicU32::new(1);
            let now = || {
                tries.set(tries.get() + 1);
                took * (tries.get() - 1)
            };
            let mut layer = Retrying::new(&mut http, &good, Box::new(|_| {}), Box::new(|_| {}), Box::new(now));
            assert_eq!(layer.get_json("u", "t").is_ok(), calls == 2, "{took:?}");
            drop(layer);
            assert_eq!(http.get_calls, calls, "{took:?}");
        }
    }

    /// A slow server that still sends is never cut off, except at the caller's own last moment.
    #[test]
    fn curl_is_told_a_whole_time_only_by_a_caller_with_a_last_moment() {
        let told = |until| CurlOnce::limits(7, CurlOnce { until }.most()).join(" ");
        let silent = "-q -sS --fail-with-body -K - --connect-timeout 20 --speed-limit 1 --speed-time 300 --max-filesize 7";
        assert_eq!(told(None), silent);
        // The moment has passed: curl takes 0 for "no limit".
        assert_eq!(told(Some(Instant::now())), format!("{silent} --max-time 1"));
        assert_eq!(SILENT_SERVER[3], paddock_proc::STALL.as_secs().to_string());
    }

    #[test]
    fn a_404_is_an_answer_and_is_not_retried() {
        let mut http = RetryScript::new(vec![Err("curl: (22) The requested URL returned error: 404".into())]);
        let (r, sleeps, _) = through(&mut http, 1, |h| h.get_json("u", "t"));
        assert!(r.is_err() && sleeps.is_empty());
        assert_eq!(http.get_calls, 1);
    }

    #[test]
    fn a_write_is_never_retried_even_after_a_good_answer_and_a_503() {
        let mut http = RetryScript::new(vec![Ok(json!(1))]);
        let (r, sleeps, lines) = through(&mut http, 5, |h| h.post_json("https://x/dispatch", "t", &json!({})));
        assert!(r.unwrap_err().contains("503"));
        assert_eq!(http.sends, 1, "a retried dispatch could start two runs");
        let (_, sleeps2, _) = through(&mut http, 5, |h| h.send_json("DELETE", "u", "t", None));
        let (_, sleeps3, _) = through(&mut http, 5, |h| h.send_json("PUT", "u", "t", None));
        assert_eq!(http.sends, 3);
        assert!(sleeps.is_empty() && sleeps2.is_empty() && sleeps3.is_empty() && lines.is_empty());
    }

    fn args(rest: &[&str]) -> WaitArgs {
        use clap::Parser;
        #[derive(Parser)]
        struct W {
            #[command(flatten)]
            a: WaitArgs,
        }
        let argv = std::iter::once("wait").chain(rest.iter().copied());
        W::try_parse_from(argv).unwrap_or_else(|e| panic!("{e}")).a
    }

    fn run(
        a: &WaitArgs,
        files: &FakeFiles,
        http: &mut FakeHttp,
        vars: &'static [(&'static str, &'static str)],
    ) -> (Result<Report, CliError>, String) {
        run_looking(a, files, http, vars, &paddock_proc::presence)
    }

    /// A look that finds nothing.
    struct NoLook;
    impl RunLook for NoLook {
        fn look(&mut self, _: OnServer<'_>, _: &Value) -> Seen {
            Seen::default()
        }
    }

    fn run_looking(
        a: &WaitArgs,
        files: &FakeFiles,
        http: &mut FakeHttp,
        vars: &'static [(&'static str, &'static str)],
        look: &dyn Fn(u32) -> Presence,
    ) -> (Result<Report, CliError>, String) {
        let var = move |k: &str| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        let process = |pid: u32| (pid == 1).then(|| ProcessId::of(std::process::id()).unwrap());
        let env = Env {
            var: &var,
            files,
            http,
            run_look: &mut NoLook,
            alive: Box::new(|_| Presence::Running),
            process: &process,
            look,
            locks: None,
            worktree: None,
            health: None,
        };
        let mut clock = FakeClock::default();
        let mut log = Vec::new();
        let r = run_with(a, env, &mut clock, &mut log);
        (r, String::from_utf8(log).unwrap())
    }

    /// An `--until` wait on `clock`.
    fn run_until(rest: &[&str], clock: &mut FakeClock) -> (Result<Report, CliError>, String) {
        let a = args(rest);
        let process = |_: u32| None;
        let files = FakeFiles::default();
        let mut http = FakeHttp {
            answers: vec![],
            urls: vec![],
        };
        let env = Env {
            var: &|_| None,
            files: &files,
            http: &mut http,
            run_look: &mut NoLook,
            alive: Box::new(|_| Presence::Running),
            process: &process,
            look: &|_| Presence::Running,
            locks: None,
            worktree: None,
            health: None,
        };
        let mut log = Vec::new();
        let r = run_with(&a, env, clock, &mut log);
        (r, String::from_utf8(log).unwrap())
    }

    /// 2026-12-14T22:30:00Z in Unix seconds (a time given in advance).
    const WINDOW_END: u64 = 1_797_287_400;

    #[test]
    fn until_waits_for_the_clock_time_through_the_clock_port_and_not_longer() {
        let mut clock = FakeClock {
            wall: Some(WINDOW_END - 95),
            ..FakeClock::default()
        };
        let (r, log) = run_until(&["--until", "2026-12-14T22:30:00Z", "--max", "10m"], &mut clock);
        let report = r.unwrap_or_else(|e| panic!("{}: {log}", e.message));
        assert_eq!(report.json()["result"], "done", "{log}");
        assert_eq!(clock.sleeps.iter().sum::<Duration>(), Duration::from_secs(95), "{log}");
        assert_eq!(clock.now_unix(), Some(WINDOW_END), "it ends at the time, not after it");
        // A zone offset names the same instant.
        let mut clock = FakeClock {
            wall: Some(WINDOW_END - 10),
            ..FakeClock::default()
        };
        let (r, log) = run_until(&["--until", "2026-12-15T06:30:00+08:00", "--max", "1m"], &mut clock);
        assert!(r.is_ok(), "{log}");
        assert_eq!(clock.now_unix(), Some(WINDOW_END));
    }

    #[test]
    fn until_a_time_already_past_is_done_at_once() {
        let mut clock = FakeClock {
            wall: Some(WINDOW_END + 5),
            ..FakeClock::default()
        };
        let (r, _) = run_until(&["--until", "2026-12-14T22:30:00Z", "--max", "1m"], &mut clock);
        assert!(r.is_ok());
        assert!(clock.sleeps.is_empty());
    }

    #[test]
    fn until_a_time_beyond_max_gives_up_at_max_with_the_error_line() {
        let mut clock = FakeClock {
            wall: Some(WINDOW_END - 3600),
            ..FakeClock::default()
        };
        let (r, log) = run_until(&["--until", "2026-12-14T22:30:00Z", "--max", "5m"], &mut clock);
        let e = r.unwrap_err();
        assert!(e.message.contains("::error::wait: gave up after 5m"), "{}", e.message);
        assert_eq!(clock.sleeps.iter().sum::<Duration>(), Duration::from_secs(300), "{log}");
    }

    /// Positive control (ER-33): a clock that cannot say the time is not a pass, and a bad time is a usage error.
    #[test]
    fn until_without_a_readable_clock_is_not_measured_and_a_bad_time_is_refused() {
        let mut clock = FakeClock::default();
        let e = run_until(&["--until", "2026-12-14T22:30:00Z", "--max", "1m"], &mut clock)
            .0
            .unwrap_err();
        assert!(e.message.contains("NOT MEASURED"), "{}", e.message);
        assert_eq!(e.exit, paddock_cli::Exit::NotMeasured);
        let mut clock = FakeClock {
            wall: Some(0),
            ..FakeClock::default()
        };
        let e = run_until(&["--until", "tomorrow", "--max", "1m"], &mut clock).0.unwrap_err();
        assert!(e.message.contains("not an RFC 3339 time"), "{}", e.message);
        assert_eq!(e.exit, paddock_cli::Exit::Usage);
    }

    /// `run_looking` for a `--ci-run` wait with the health gate over `reach` (both services of the test environment).
    fn run_held(a: &WaitArgs, http: &mut FakeHttp, reach: &mut crate::health::tests::Scripted) -> (Result<Report, CliError>, String) {
        let var = |k: &str| (k == "GITEA_TOKEN").then(|| "tok".to_string());
        let process = |_: u32| None;
        let files = FakeFiles::default();
        let env = Env {
            var: &var,
            files: &files,
            http,
            run_look: &mut NoLook,
            alive: Box::new(|_| Presence::Running),
            process: &process,
            look: &|_| Presence::Running,
            locks: None,
            worktree: None,
            health: Some(Health::new(crate::health::tests::both(), reach)),
        };
        let mut clock = FakeClock::default();
        let mut log = Vec::new();
        let r = run_with(a, env, &mut clock, &mut log);
        (r, String::from_utf8(log).unwrap())
    }

    fn finished() -> FakeHttp {
        FakeHttp {
            answers: vec![Ok(json!({"status": "completed", "conclusion": "success"}))],
            urls: vec![],
        }
    }

    #[test]
    fn a_ci_run_wait_holds_while_gitea_is_down_then_goes_on_when_it_answers() {
        use crate::health::Reach;
        let mut reach = crate::health::tests::Scripted::new().script(
            "api/v1/version",
            vec![
                Reach::Answered(502),
                Reach::Answered(502),
                Reach::Down("connection refused".into()),
                Reach::Answered(200),
            ],
        );
        let mut http = finished();
        let (r, log) = run_held(&args(&["--ci-run", "5", "--max", "10m"]), &mut http, &mut reach);
        assert!(r.is_ok(), "{log}");
        assert_eq!(http.urls.len(), 1, "the run is asked about only after Gitea answered: {log}");
        assert_eq!(
            log.matches("holding until it answers").count(),
            1,
            "one line per state change: {log}"
        );
        assert!(log.contains("Gitea answers again"), "{log}");
    }

    #[test]
    fn a_hold_that_reaches_max_ends_with_an_error_naming_the_service_and_the_next_step() {
        use crate::health::Reach;
        // Positive control first: without the gate, the same outage (the run list answers 502) is looked at again and again until --max
        // (it was five looks until 2026-12-21), so the hold below, which never asks the run list, is the gate's doing.
        let files = FakeFiles::default();
        let mut broken = FakeHttp {
            answers: vec![Err("curl: (22) The requested URL returned error: 502".into())],
            urls: vec![],
        };
        let (r, _) = run(
            &args(&["--ci-run", "5", "--max", "10m"]),
            &files,
            &mut broken,
            &[("GITEA_TOKEN", "tok")],
        );
        assert!(r.unwrap_err().message.contains("error: 502"));
        assert!(
            broken.urls.len() > 5,
            "the outage is waited out by time, not ended after five looks"
        );

        let mut reach = crate::health::tests::Scripted::new().script("api/v1/version", vec![Reach::Answered(502)]);
        let mut http = FakeHttp {
            answers: vec![Err("HTTP 502".into())],
            urls: vec![],
        };
        let (r, log) = run_held(&args(&["--ci-run", "5", "--max", "2m"]), &mut http, &mut reach);
        let e = r.unwrap_err();
        assert!(http.urls.is_empty(), "never asked the run list while down");
        for text in [&e.message, &log] {
            assert!(
                text.contains("::error::wait: gave up after 2m") && text.contains("Gitea") && text.contains("HTTP 502"),
                "{text}"
            );
        }
        assert!(
            log.contains("Next: Gitea runs on the NAS") && log.contains("then run the command again"),
            "{log}"
        );
    }

    #[test]
    fn a_run_that_already_failed_is_reported_at_once_whatever_rustfs_does() {
        use crate::health::Reach;
        // The wait's own service list (Gitea only), with RustFS down in the scripted look and configured in the environment.
        let env: std::collections::HashMap<String, String> = [
            ("PADDOCK_SCCACHE_BACKEND", "s3"),
            ("PADDOCK_SCCACHE_S3_BUCKET", "bucket-x"),
            ("PADDOCK_SCCACHE_S3_ENDPOINT", "10.9.9.9:1234"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let failed = || FakeHttp {
            answers: vec![Ok(json!({"status": "completed", "conclusion": "failure"}))],
            urls: vec![],
        };
        let run_with_services = |services: Vec<crate::health::Service>| {
            let mut reach = crate::health::tests::Scripted::new().script("bucket-x", vec![Reach::Down("connection refused".into())]);
            let mut http = failed();
            let var = |k: &str| (k == "GITEA_TOKEN").then(|| "tok".to_string());
            let process = |_: u32| None;
            let files = FakeFiles::default();
            let env = Env {
                var: &var,
                files: &files,
                http: &mut http,
                run_look: &mut NoLook,
                alive: Box::new(|_| Presence::Running),
                process: &process,
                look: &|_| Presence::Running,
                locks: None,
                worktree: None,
                health: Some(Health::new(services, &mut reach)),
            };
            let mut log = Vec::new();
            let r = run_with(&args(&["--ci-run", "5", "--max", "2m"]), env, &mut FakeClock::default(), &mut log);
            (r, String::from_utf8(log).unwrap())
        };
        let (r, log) = run_with_services(wait_services("https://g", &env));
        let e = r.unwrap_err();
        assert!(
            e.message.contains("run 5 finished: failure") && !log.contains("RustFS") && !log.contains("gave up"),
            "{log}"
        );
        // Positive control: had RustFS been in the list, the same failed run would have been held to --max and named RustFS.
        let (r, log) = run_with_services(crate::health::services("https://g", &env, true).0);
        assert!(r.unwrap_err().message.contains("RustFS"), "{log}");
    }

    #[test]
    fn a_wait_for_the_queue_that_is_gone_names_what_to_use() {
        let mut http = FakeHttp {
            answers: vec![],
            urls: vec![],
        };
        let (r, _) = run(&args(&["--plock", "job", "--max", "5s"]), &FakeFiles::default(), &mut http, &[]);
        let said = r.unwrap_err().text();
        assert!(said.contains("--run <log>"), "{said}");
    }

    #[test]
    fn the_command_requires_a_limit_and_exactly_one_condition() {
        use clap::Parser;
        #[derive(Parser)]
        struct W {
            #[command(flatten)]
            _a: WaitArgs,
        }
        for bad in [
            &["wait", "--pid", "5"][..],
            &["wait", "--max", "5s"],
            &["wait", "--pid", "5", "--run", "x", "--max", "5s"],
            &["wait", "--file", "/f", "--max", "5s"],
        ] {
            assert!(W::try_parse_from(bad.iter().copied()).is_err(), "{bad:?}");
        }
    }

    /// User decision 422: `--run` ends only on `run`'s final record, never on queue lines that look like an ending.
    #[test]
    fn a_run_wait_ends_on_the_final_record_and_never_on_queue_lines_that_look_like_one() {
        let log_path = paddock_testkit::path::abs(["runs", "agent", "20261215T000000.000Z-cargo-test.log"]);
        let text = log_path.to_string_lossy().into_owned();
        let chatter = format!(
            "{}\nthrottle: pre-push waiting 62s: waiting behind train work\n\
             throttle: pre-push summary: exit 0, 20.9 s, ran; log {text}\n\
             throttle: pre-push done rc=0 at 02:26:34Z, ran 21s (held 21s, waited 1515s), releasing\n",
            paddock_run::capture::LOG_HEADER
        );
        let mut http = FakeHttp {
            answers: vec![],
            urls: vec![],
        };
        let a = args(&["--run", &text, "--max", "5s", "--interval", "1s"]);
        // Only chatter: the wait goes on to its limit (a timeout, never a pass).
        let files = FakeFiles::default();
        files.put(&text, &chatter);
        let (r, _) = run(&a, &files, &mut http, &[]);
        let e = r.unwrap_err();
        assert!(e.message.starts_with("::error::wait: gave up after 5s"), "{}", e.message);
        // Positive control: the same log with the record as its last line ends the wait, and says how the command ended.
        let end = paddock_run::capture::RunEnd {
            exit: 7,
            seconds: 3.2,
            hung: false,
            class: None,
            quiet_max_secs: None,
            held_secs: None,
        };
        files.put(&text, &format!("{chatter}{}\n", end.record(&log_path)));
        let (r, _) = run(&a, &files, &mut http, &[]);
        let report = r.unwrap();
        assert_eq!(report.data["kind"], "run");
        assert!(
            report.data["detail"].as_str().unwrap().contains("exit 7, 3.2 s, ran"),
            "{}",
            report.data["detail"]
        );
        // A log that does not exist yet is pending, not an error.
        let (r, _) = run(&a, &FakeFiles::default(), &mut http, &[]);
        assert!(r.unwrap_err().message.contains("does not exist yet"));
    }

    /// A log an older `run` wrote has no header and never gets a record: `--run` stops at once with the way out, not at `--max`; a log
    /// that is still empty (just created) is only pending.
    #[test]
    fn a_run_wait_on_a_log_without_the_header_stops_at_once_and_an_empty_log_is_pending() {
        let mut http = FakeHttp {
            answers: vec![],
            urls: vec![],
        };
        let a = args(&["--run", "/old.log", "--max", "5s", "--interval", "1s"]);
        let files = FakeFiles::default();
        files.put("/old.log", "throttle: pre-push summary: exit 0, 1.0 s, ran; log /old.log\n");
        let (r, log) = run(&a, &files, &mut http, &[]);
        let e = r.unwrap_err();
        assert!(
            e.message.contains("this log has no run record") && e.message.contains("use --file --line"),
            "{}",
            e.message
        );
        assert!(!log.contains("gave up after"), "it must not run to --max: {log}");
        // Control: the same log with the header (and no record yet) goes on to its limit; an empty log too.
        files.put("/old.log", &format!("{}\nstill running\n", paddock_run::capture::LOG_HEADER));
        let (r, _) = run(&a, &files, &mut http, &[]);
        assert!(r.unwrap_err().message.starts_with("::error::wait: gave up after 5s"));
        files.put("/old.log", "");
        let (r, _) = run(&a, &files, &mut http, &[]);
        assert!(r.unwrap_err().message.starts_with("::error::wait: gave up after 5s"));
    }

    #[test]
    fn a_timeout_prints_one_error_annotation_with_the_next_step_and_exits_nonzero() {
        let files = FakeFiles::default();
        files.put("l", "");
        let mut http = FakeHttp {
            answers: vec![],
            urls: vec![],
        };
        let a = args(&["--file", "l", "--line", "never", "--max", "10s", "--interval", "1s"]);
        let (r, log) = run(&a, &files, &mut http, &[]);
        let e = r.unwrap_err();
        assert!(e.message.starts_with("::error::wait: gave up after 10s (--max)"), "{}", e.message);
        assert!(e.hint.contains("--include-past"), "{}", e.hint);
        // 2026-11-24: a `--max 2h` wait on a gate that had run 1 h 51 min was read as ending 8 minutes later. --max counts from this
        // waiter's own start (the clock starts in `command`); the line says so and names the waiter, so a second waiter's or an older
        // waiter's ending is not taken for this one's.
        let me = std::process::id();
        assert!(
            e.message.contains("of this wait") && e.message.contains(&format!("waiter pid {me}")),
            "{}",
            e.message
        );
        assert!(
            log.contains(&format!("waiter pid {me}")) && log.starts_with("wait: waiting for"),
            "{log}"
        );
        assert!(log.contains("::error::wait: gave up"), "{log}");
        assert_eq!(log.matches("::error::").count(), 1, "{log}");
    }

    #[test]
    fn a_pid_that_is_not_running_is_done_at_once() {
        let files = FakeFiles::default();
        let mut http = FakeHttp {
            answers: vec![],
            urls: vec![],
        };
        let (r, _) = run(
            &args(&["--pid", &paddock_testkit::process::NOBODY.to_string(), "--max", "5s"]),
            &files,
            &mut http,
            &[],
        );
        assert_eq!(r.unwrap().data["detail"], "not running at the start");
    }

    #[test]
    fn a_pid_that_cannot_be_identified_is_an_error_unless_it_is_proven_gone() {
        let files = FakeFiles::default();
        let mut http = FakeHttp {
            answers: vec![],
            urls: vec![],
        };
        // The identity lookup finds nothing (pid 5 is not the fake's pid 1): only a proven Gone is "done".
        let a = args(&["--pid", "5", "--max", "5s"]);
        let (r, _) = run_looking(&a, &files, &mut http, &[], &|_| Presence::Gone);
        assert_eq!(r.unwrap().data["detail"], "not running at the start");
        for look in [Presence::Running, Presence::Unknown] {
            let (r, log) = run_looking(&a, &files, &mut http, &[], &move |_| look);
            let e = r.unwrap_err();
            assert!(e.to_string().contains("start time"), "{look:?}: {e}");
            assert!(log.contains("::error::wait: pid 5 cannot be identified"), "{log}");
        }
    }

    #[test]
    fn ci_run_needs_the_token_and_never_prints_it() {
        let files = FakeFiles::default();
        let mut http = FakeHttp {
            answers: vec![Err("HTTP 401".into())],
            urls: vec![],
        };
        let a = args(&["--ci-run", "5", "--max", "30s"]);
        let (r, _) = run(&a, &files, &mut http, &[]);
        assert!(r.unwrap_err().message.contains("GITEA_TOKEN is not set"));
        let (r, log) = run(&a, &files, &mut http, &[("GITEA_TOKEN", "s3cr3t-token")]);
        let e = r.unwrap_err();
        assert!(e.message.contains("::error::") && e.message.contains("HTTP 401"), "{}", e.message);
        assert!(!log.contains("s3cr3t") && !e.text().contains("s3cr3t"));
    }

    /// A wait in a worktree of its own (`root`), beside the waits of other worktrees whose locks are in the same `dir`.
    fn run_beside(
        argv: &[&str],
        files: &dyn Files,
        http: &mut FakeHttp,
        dir: &Path,
        root: &str,
        clock: &mut dyn Clock,
    ) -> (Result<Report, CliError>, String) {
        run_beside_looking(argv, files, http, dir, root, clock, &mut NoLook)
    }

    fn run_beside_looking(
        argv: &[&str],
        files: &dyn Files,
        http: &mut FakeHttp,
        dir: &Path,
        root: &str,
        clock: &mut dyn Clock,
        run_look: &mut dyn RunLook,
    ) -> (Result<Report, CliError>, String) {
        use crate::wait_lock::{Locks, WorktreeLocks};
        use paddock_proc::StartTime;
        let me = ProcessId::new(5, StartTime::from_micros(9));
        let running = |_: ProcessId| Presence::Running;
        let env = Env {
            var: &|name| (name == "GITEA_TOKEN").then(|| "tok".to_string()),
            files,
            http,
            run_look,
            alive: Box::new(|_| Presence::Running),
            process: &|_| None,
            look: &|_| Presence::Running,
            locks: Some(Locks {
                dir: dir.into(),
                me,
                presence: &running,
            }),
            worktree: Some(WorktreeLocks {
                dir: dir.into(),
                root: PathBuf::from(root),
                me,
                now_unix: 1_100,
                owner: String::new(),
                presence: &running,
            }),
            health: None,
        };
        let mut log = Vec::new();
        let r = run_with(&args(argv), env, clock, &mut log);
        (r, String::from_utf8(log).unwrap())
    }

    /// The running wait of another worktree (pid 4242) on `target`.
    fn other_wait(dir: &Path, target: &str) -> crate::wait_lock::WaitLock {
        use crate::wait_lock::{Locks, acquire};
        use paddock_proc::StartTime;
        let running = |_: ProcessId| Presence::Running;
        let locks = Locks {
            dir: dir.into(),
            me: ProcessId::new(4242, StartTime::from_micros(7)),
            presence: &running,
        };
        acquire(&locks, target).unwrap()
    }

    fn runs(statuses: &[&str]) -> FakeHttp {
        let of = |s: &&str| match *s {
            "in_progress" => Ok(json!({"status": "in_progress"})),
            end => Ok(json!({"status": "completed", "conclusion": end})),
        };
        FakeHttp {
            answers: statuses.iter().map(of).collect(),
            urls: vec![],
        }
    }

    const CI_WAIT: [&str; 9] = [
        "--ci-run",
        "77",
        "--server",
        "https://ci.example",
        "--repo",
        "o/r",
        "--max",
        "2h",
        "--to-end",
    ];
    const CI_TARGET: &str = "ci-run:https://ci.example/o/r/77";

    /// Who is told of a red ends before the run does. So such a wait never stands for one that waits for the end, and its end says so by a code of its own.
    #[test]
    fn a_wait_that_is_told_of_a_red_is_no_wait_for_the_end_of_the_run() {
        let dir = tempfile::tempdir().unwrap();
        let _watcher = other_wait(dir.path(), CI_TARGET);
        let mut http = runs(&["in_progress", "success"]);
        let mut clock = FakeClock::default();
        let (r, log) = run_beside(
            &CI_WAIT[..8],
            &FakeFiles::default(),
            &mut http,
            dir.path(),
            "/wt/land-1",
            &mut clock,
        );
        assert!(r.is_ok() && !log.contains("already waits"), "{log}");

        let told = Outcome::Told {
            detail: "run 77 has its first real red: job \"crate\"".into(),
            elapsed: Duration::ZERO,
        };
        let e = finish("ci-run", (told, String::new()), &mut Vec::new()).unwrap_err();
        assert_eq!(e.exit, paddock_cli::Exit::Findings);
        assert!(e.text().contains("--to-end") && !e.text().contains("finished"), "{}", e.text());
    }

    /// The command itself tells of a red while the run goes on; with `--to-end` it asks nothing and ends with the run.
    #[test]
    fn a_wait_ends_when_its_look_tells_of_a_red_and_with_to_end_only_with_the_run() {
        struct Tells;
        impl RunLook for Tells {
            fn look(&mut self, on: OnServer<'_>, run: &Value) -> Seen {
                assert_eq!((on.token, run["status"].as_str()), ("tok", Some("in_progress")));
                Seen {
                    told: Some("run 77 has its first real red: job \"crate\"".into()),
                    notes: vec!["a note".into()],
                }
            }
        }
        let ask = |argv: &[&str]| {
            let dir = tempfile::tempdir().unwrap();
            let mut http = runs(&["in_progress", "in_progress", "success"]);
            run_beside_looking(
                argv,
                &FakeFiles::default(),
                &mut http,
                dir.path(),
                "/wt/a",
                &mut FakeClock::default(),
                &mut Tells,
            )
        };
        let (told, log) = ask(&CI_WAIT[..8]);
        let e = told.unwrap_err();
        assert!(
            e.exit == paddock_cli::Exit::Findings && e.text().contains("first real red"),
            "{}",
            e.text()
        );
        assert!(log.contains("a note"), "{log}");
        let (end, log) = ask(&CI_WAIT);
        assert!(end.is_ok() && !log.contains("a note"), "{log}");
    }

    /// 28 December 2026: a landing stopped because an agent in another worktree watched its CI run. `./dev land` waits with this command and reads
    /// "run <id> finished:" in what it prints.
    #[test]
    fn a_wait_on_a_ci_run_that_another_worktree_watches_joins_it_and_ends_with_the_run() {
        for (end, ok) in [("success", true), ("failure", false)] {
            let dir = tempfile::tempdir().unwrap();
            let mut watcher = Some(other_wait(dir.path(), CI_TARGET));
            // The run ends after 40 s, and the other wait with it.
            let mut sleeps = 0;
            let mut clock = HookClock {
                inner: FakeClock::default(),
                on_sleep: &mut || {
                    sleeps += 1;
                    if sleeps == 8 {
                        watcher = None;
                    }
                },
            };
            let mut http = runs(&["in_progress", end]);
            let (r, log) = run_beside(&CI_WAIT, &FakeFiles::default(), &mut http, dir.path(), "/wt/land-1", &mut clock);
            assert_eq!(r.is_ok(), ok, "{log}");
            let said = format!("{log}{}", r.map_or_else(|e| e.message, |r| r.text));
            assert!(said.contains(&format!("run 77 finished: {end}")), "{said}");
            assert!(
                log.contains(&format!("pid 4242 already waits for {CI_TARGET}; this wait joins it")),
                "{log}"
            );
            assert_eq!(log.matches("already waits").count(), 1, "said once: {log}");
            assert_eq!(clock.elapsed(), Duration::from_secs(40), "it ends as soon as the other one does");
            assert_eq!(http.urls.len(), 2, "one look at the start and one at the end");
            assert!(!dir.path().join(crate::wait_lock::file_name(CI_TARGET)).try_exists().unwrap());
        }
    }

    /// The other wait was stopped with Ctrl-Z: it holds its lock and never ends. This one sees the run end by itself, and a wait of its own
    /// worktree that joined it gets the end too.
    #[test]
    fn a_watcher_that_never_ends_does_not_hold_a_wait() {
        let dir = tempfile::tempdir().unwrap();
        let _watcher = other_wait(dir.path(), CI_TARGET);
        for (end, ok, shared) in [("success", true, "done"), ("failure", false, "failed")] {
            let mut clock = FakeClock::default();
            let mut http = runs(&["in_progress", "in_progress", end]);
            let (r, log) = run_beside(&CI_WAIT, &FakeFiles::default(), &mut http, dir.path(), "/wt/land-1", &mut clock);
            assert_eq!(r.is_ok(), ok, "{log}");
            let detail = r.map_or_else(|e| e.message, |r| r.data["detail"].to_string());
            let seen = format!("run 77 finished: {end} (seen while queued for the wait of pid 4242");
            assert!(detail.contains(&seen), "{detail}");
            assert_eq!((clock.elapsed(), http.urls.len()), (OWN_LOOK * 2, 3), "{log}");
            let files = std::fs::read_dir(dir.path().join("worktrees")).unwrap().map(|f| f.unwrap().path());
            let results: Vec<PathBuf> = files.filter(|p| p.extension().is_some_and(|e| e == "result")).collect();
            let [result] = &results[..] else { panic!("{results:?}") };
            let result = std::fs::read_to_string(result).unwrap();
            assert!(result.contains(&format!("\n{shared}\n")) && result.contains(&seen), "{result}");
        }
        // A run that goes on: the wait ends at its own `--max`, after a last look, and says who still waits.
        let mut http = runs(&["in_progress"]);
        let mut short = CI_WAIT;
        short[7] = "90s";
        let mut clock = FakeClock::default();
        let (r, _) = run_beside(&short, &FakeFiles::default(), &mut http, dir.path(), "/wt/land-1", &mut clock);
        let e = r.unwrap_err();
        assert!(
            e.message.contains("gave up after 1m30s (--max)") && e.message.contains("pid 4242 still waited"),
            "{}",
            e.message
        );
        assert_eq!((clock.elapsed(), http.urls.len()), (Duration::from_secs(90), 2));
    }

    /// The server does not answer the look of a wait that queues: that is no end, and no error of the queue.
    #[test]
    fn a_failed_look_in_the_queue_ends_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut watcher = Some(other_wait(dir.path(), CI_TARGET));
        let mut clock = HookClock {
            inner: FakeClock::default(),
            on_sleep: &mut || watcher = None,
        };
        let mut http = runs(&["in_progress", "success"]);
        http.answers[0] = Err("curl exited with 22: The requested URL returned error: 502".into());
        let (r, log) = run_beside(&CI_WAIT, &FakeFiles::default(), &mut http, dir.path(), "/wt/land-1", &mut clock);
        assert_eq!(r.unwrap().data["result"], "done", "{log}");
    }

    /// The looks of a queued wait that fail are named when it gives up, and a run that isn't there ends it at once, as it ends any other wait.
    #[test]
    fn a_queued_wait_names_its_failed_looks_and_ends_on_a_run_that_is_not_there() {
        let ask = |error: &str| {
            let dir = tempfile::tempdir().unwrap();
            let _watcher = other_wait(dir.path(), CI_TARGET);
            let mut http = runs(&["in_progress"]);
            http.answers[0] = Err(format!("curl exited with 22: The requested URL returned error: {error}"));
            let mut clock = FakeClock::default();
            let (r, _) = run_beside(&CI_WAIT, &FakeFiles::default(), &mut http, dir.path(), "/wt/land-1", &mut clock);
            (r.unwrap_err().message, clock.elapsed(), http.urls.len())
        };
        let (said, after, looks) = ask("502");
        assert_eq!((after, looks), (Duration::from_secs(7200), 61));
        assert!(
            said.contains("pid 4242 still waited") && said.contains("own look failed (61 in a row)") && said.contains("502"),
            "{said}"
        );
        let (said, after, looks) = ask("404");
        assert_eq!((after, looks), (Duration::ZERO, 1), "{said}");
        assert!(
            said.contains("the look failed (1 looks in a row)") && said.contains("404"),
            "{said}"
        );
    }

    /// A clock time is read, not asked for: a wait for it never queues behind another one.
    #[test]
    fn a_wait_until_a_time_takes_no_lock() {
        let time = "2026-12-14T22:30:00Z";
        let dir = tempfile::tempdir().unwrap();
        let _other = other_wait(dir.path(), &format!("until:{time}"));
        let mut clock = FakeClock {
            wall: Some(WINDOW_END - 95),
            ..FakeClock::default()
        };
        let argv = ["--until", time, "--max", "10m"];
        let (r, log) = run_beside(
            &argv,
            &FakeFiles::default(),
            &mut runs(&["success"]),
            dir.path(),
            "/wt/a",
            &mut clock,
        );
        assert_eq!(r.unwrap().data["result"], "done", "{log}");
        assert!(
            !log.contains("already waits") && clock.elapsed() == Duration::from_secs(95),
            "{log}"
        );
    }

    /// A lock file that can't be read: the wait says so and looks without the lock. It only asks the server twice then.
    #[test]
    fn a_target_lock_that_cannot_be_read_stops_no_wait() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(crate::wait_lock::file_name(CI_TARGET));
        std::fs::write(&file, b"\xff").unwrap();
        let mut http = runs(&["success"]);
        let (r, log) = run_beside(
            &CI_WAIT,
            &FakeFiles::default(),
            &mut http,
            dir.path(),
            "/wt/a",
            &mut FakeClock::default(),
        );
        assert_eq!(r.unwrap().data["result"], "done", "{log}");
        assert!(
            log.contains("::warning::wait: ") && log.contains("goes on without the lock") && !log.contains("delete it"),
            "{log}"
        );
        assert_eq!(std::fs::read(&file).unwrap(), b"\xff", "it stays");
    }

    /// Waits on another line, or on another file, are other targets: neither queues.
    #[test]
    fn waits_on_another_line_or_another_file_are_other_targets_and_take_their_own_locks() {
        let dir = tempfile::tempdir().unwrap();
        let _held = other_wait(dir.path(), &format!("file:{} line:ready include-past", absolute(Path::new("l"))));
        let files = FakeFiles::default();
        files.put("l", "ready\ngo\n");
        files.put("m", "ready\n");
        let try_wait = |file: &str, line: &str| {
            let argv = ["--file", file, "--line", line, "--include-past", "--max", "5s"];
            let (r, log) = run_beside(
                &argv,
                &files,
                &mut runs(&["success"]),
                dir.path(),
                "/wt/a",
                &mut FakeClock::default(),
            );
            assert_eq!(r.unwrap().data["result"], "done", "{log}");
            log.contains("already waits")
        };
        // The line is there: the wait that queues sees it itself.
        assert!(try_wait("l", "ready"));
        assert!(!try_wait("l", "go"), "another line of the same file is another wait");
        assert!(!try_wait("m", "ready"), "another file (another worktree's) is another wait");
    }

    /// Runs `argv` with only the worktree lock faked: `root` and `me` say which worktree and which waiter.
    fn run_in_worktree(argv: &[&str], files: &dyn Files, dir: &Path, root: &str, pid: u32) -> (Result<Report, CliError>, String) {
        run_owned(argv, files, dir, root, pid, "")
    }

    /// [`run_in_worktree`] for the owner `owner` (what `PADDOCK_AGENT_ID` says).
    fn run_owned(argv: &[&str], files: &dyn Files, dir: &Path, root: &str, pid: u32, owner: &str) -> (Result<Report, CliError>, String) {
        run_clocked(argv, files, dir, root, pid, owner, &mut FakeClock::default())
    }

    /// A fake clock that runs `on_sleep` before each sleep: what another process does while this wait pauses.
    struct HookClock<'a> {
        inner: FakeClock,
        on_sleep: &'a mut dyn FnMut(),
    }
    impl Clock for HookClock<'_> {
        fn elapsed(&self) -> Duration {
            self.inner.elapsed()
        }
        fn sleep(&mut self, d: Duration) {
            (self.on_sleep)();
            self.inner.sleep(d);
        }
    }

    /// [`run_owned`] with the clock given.
    fn run_clocked(
        argv: &[&str],
        files: &dyn Files,
        dir: &Path,
        root: &str,
        pid: u32,
        owner: &str,
        clock: &mut dyn Clock,
    ) -> (Result<Report, CliError>, String) {
        run_world(
            argv,
            files,
            dir,
            root,
            pid,
            owner,
            clock,
            Presence::Running,
            &|_| None,
            Box::new(|_| Presence::Running),
        )
    }

    /// [`run_clocked`] with the lock folder `run` resolves (`throttle_dir`) and the look at a pid (`look`) given.
    #[allow(clippy::too_many_arguments)]
    fn run_world(
        argv: &[&str],
        files: &dyn Files,
        dir: &Path,
        root: &str,
        pid: u32,
        owner: &str,
        clock: &mut dyn Clock,
        look: Presence,
        process: &dyn Fn(u32) -> Option<ProcessId>,
        alive: Box<dyn Fn(ProcessId) -> Presence>,
    ) -> (Result<Report, CliError>, String) {
        use crate::wait_lock::WorktreeLocks;
        use paddock_proc::StartTime;
        let a = args(argv);
        let running = |_: ProcessId| Presence::Running;
        let var = |_: &str| None;
        let mut http = FakeHttp {
            answers: vec![],
            urls: vec![],
        };
        let env = Env {
            var: &var,
            files,
            http: &mut http,
            run_look: &mut NoLook,
            alive,
            process,
            look: &|_| look,
            locks: None,
            worktree: Some(WorktreeLocks {
                dir: dir.into(),
                root: PathBuf::from(root),
                me: ProcessId::new(pid, StartTime::from_micros(9)),
                now_unix: 1_100,
                owner: owner.into(),
                presence: &running,
            }),
            health: None,
        };
        let mut log = Vec::new();
        let r = run_with(&a, env, clock, &mut log);
        (r, String::from_utf8(log).unwrap())
    }

    /// The running wait of a worktree, taken in this test process: pid 4242, waiting for `pid:99`, owner `owner`.
    fn holder(dir: &Path, root: &str, owner: &str) -> crate::wait_lock::WorktreeLock {
        use paddock_proc::StartTime;
        let running = |_: ProcessId| Presence::Running;
        crate::wait_lock::acquire_worktree(
            &crate::wait_lock::WorktreeLocks {
                dir: dir.into(),
                root: PathBuf::from(root),
                me: ProcessId::new(4242, StartTime::from_micros(7)),
                now_unix: 1_000,
                owner: owner.into(),
                presence: &running,
            },
            "pid:99",
            300,
        )
        .unwrap()
    }

    /// User decision 738 (2026-12-18: three agents' waits ended "superseded by pid"): a second wait in one worktree for another target
    /// waits for the running one, says so in one line naming it, then runs its own wait; it is never refused.
    #[test]
    fn a_second_wait_for_another_target_waits_for_the_running_one_naming_it_once_then_runs() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one").display().to_string();
        let two = dir.path().join("two").display().to_string();
        let first = RefCell::new(Some(holder(dir.path(), &one, "agent-first")));
        let files = FakeFiles::default();
        files.put("l", "ready\n");
        let argv = ["--file", "l", "--line", "ready", "--include-past", "--max", "1h"];
        let (other, _) = run_in_worktree(&argv, &files, dir.path(), &two, 5);
        assert_eq!(other.unwrap().data["result"], "done", "a wait in another worktree is unaffected");
        let mut looks = 0;
        let mut on_sleep = || {
            looks += 1;
            if looks == 3 {
                first.borrow_mut().take();
            }
        };
        let mut clock = HookClock {
            inner: FakeClock::default(),
            on_sleep: &mut on_sleep,
        };
        let (r, log) = run_clocked(&argv, &files, dir.path(), &one, 5, "agent-second", &mut clock);
        assert_eq!(r.unwrap().data["result"], "done", "{log}");
        assert_eq!(log.matches("wait: waiting for this worktree's running wait").count(), 1, "{log}");
        let line = log.lines().find(|l| l.contains("running wait")).unwrap();
        assert!(
            line.contains("pid 4242") && line.contains("pid:99") && line.contains("3m20s left"),
            "{line}"
        );
    }

    /// A wait that queues for the worktree's lock starts reading the file when it STARTS, not when it gets the lock: a line written while
    /// it queued is the signal (2026-12-20: three waits on finished commands ran to their --max). An older matching line is named at once
    /// and never counts.
    #[test]
    fn a_line_written_while_a_wait_queues_for_the_worktree_lock_is_seen_and_an_older_one_is_named_not_counted() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one").display().to_string();
        let first = RefCell::new(Some(holder(dir.path(), &one, "agent-first")));
        let files = FakeFiles::default();
        files.put("l", "ready: an earlier run\n");
        let argv = ["--file", "l", "--line", "^ready", "--max", "1h"];
        let mut looks = 0;
        let mut on_sleep = || {
            looks += 1;
            // While queued behind the holder: the line this wait is for is written, then the holder ends.
            if looks == 2 {
                files.append("l", "ready: this run\n");
            }
            if looks == 3 {
                first.borrow_mut().take();
            }
        };
        let mut clock = HookClock {
            inner: FakeClock::default(),
            on_sleep: &mut on_sleep,
        };
        let (r, log) = run_clocked(&argv, &files, dir.path(), &one, 5, "agent-second", &mut clock);
        let done = r.unwrap_or_else(|e| panic!("{}\n{log}", e.message));
        assert_eq!(done.data["result"], "done", "{log}");
        assert!(
            done.data["detail"].as_str().unwrap().contains("ready: this run"),
            "the line written while it queued ended it, not the older one: {log}"
        );
        let said = log
            .lines()
            .find(|l| l.contains("already in"))
            .unwrap_or_else(|| panic!("the old line is named: {log}"));
        assert!(
            said.contains("ready: an earlier run") && said.contains("--include-past") && said.contains("does not count"),
            "{said}"
        );
        assert_eq!(log.matches("already in").count(), 1, "said once: {log}");
    }

    /// The same for a pid: its identity is read when the command starts, before the queue (a pid that another process reuses meanwhile is
    /// not the one waited for).
    #[test]
    fn a_pid_wait_reads_the_identity_before_it_queues_for_the_worktree_lock() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one").display().to_string();
        let first = RefCell::new(Some(holder(dir.path(), &one, "agent-first")));
        let files = FakeFiles::default();
        let asked = std::cell::Cell::new(0);
        let mut looks = 0;
        let mut on_sleep = || {
            looks += 1;
            if looks == 2 {
                first.borrow_mut().take();
            }
            // How often the pid was identified so far: only the start of the command may have asked.
            assert_eq!(asked.get(), 1, "the identity is read once, before the queue");
        };
        let mut clock = HookClock {
            inner: FakeClock::default(),
            on_sleep: &mut on_sleep,
        };
        use paddock_proc::StartTime;
        let a = args(&["--pid", "99", "--max", "1h"]);
        let running = |_: ProcessId| Presence::Running;
        let var = |_: &str| None;
        let process = |_: u32| {
            asked.set(asked.get() + 1);
            Some(ProcessId::new(99, StartTime::from_micros(3)))
        };
        let gone = std::cell::Cell::new(false);
        let mut http = FakeHttp {
            answers: vec![],
            urls: vec![],
        };
        let env = Env {
            var: &var,
            files: &files,
            http: &mut http,
            run_look: &mut NoLook,
            alive: Box::new(move |_| if gone.replace(true) { Presence::Gone } else { Presence::Running }),
            process: &process,
            look: &|_| Presence::Running,
            locks: None,
            worktree: Some(crate::wait_lock::WorktreeLocks {
                dir: dir.path().into(),
                root: PathBuf::from(&one),
                me: ProcessId::new(5, StartTime::from_micros(9)),
                now_unix: 1_100,
                owner: "agent-second".into(),
                presence: &running,
            }),
            health: None,
        };
        let mut log = Vec::new();
        let r = run_with(&a, env, &mut clock, &mut log);
        assert!(r.is_ok(), "{r:?}\n{}", String::from_utf8_lossy(&log));
        assert_eq!(asked.get(), 1, "the identity was read once");
    }

    /// The signal comes while the wait queues and the holder never ends: the wait ends as done at the next look of the queue.
    #[test]
    fn a_signal_that_comes_while_the_wait_queues_ends_it_even_when_the_holder_never_ends() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one").display().to_string();
        let _first = holder(dir.path(), &one, "agent-first");
        let files = FakeFiles::default();
        files.put("l", "ready: old\n");
        let mut looks = 0;
        let mut on_sleep = || {
            looks += 1;
            if looks == 2 {
                files.append("l", "ready: new\n");
            }
        };
        let mut clock = HookClock {
            inner: FakeClock::default(),
            on_sleep: &mut on_sleep,
        };
        let argv = ["--file", "l", "--line", "^ready", "--max", "30s"];
        let (r, log) = run_clocked(&argv, &files, dir.path(), &one, 5, "agent-second", &mut clock);
        let done = r.unwrap_or_else(|e| panic!("{}\n{log}", e.message));
        assert!(done.data["detail"].as_str().unwrap().contains("ready: new"), "{log}");
        assert!(log.contains("seen while queued"), "{log}");
    }

    /// `--include-past` is part of the join key (the hint of the old-line message must work), and an old line then ends the queueing wait.
    #[test]
    fn include_past_is_another_wait_than_the_same_line_without_it() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one").display().to_string();
        let running = |_: ProcessId| Presence::Running;
        let _first = crate::wait_lock::acquire_worktree(
            &crate::wait_lock::WorktreeLocks {
                dir: dir.path().into(),
                root: PathBuf::from(&one),
                me: ProcessId::new(4242, paddock_proc::StartTime::from_micros(7)),
                now_unix: 1_000,
                owner: "agent-first".into(),
                presence: &running,
            },
            &format!("file:{} line:^ready", absolute(Path::new("l"))),
            300,
        )
        .unwrap();
        let files = FakeFiles::default();
        files.put("l", "ready: old\n");
        let argv = ["--file", "l", "--line", "^ready", "--include-past", "--max", "30s"];
        let (r, log) = run_clocked(&argv, &files, dir.path(), &one, 5, "agent-second", &mut FakeClock::default());
        let done = r.unwrap_or_else(|e| panic!("{}\n{log}", e.message));
        assert!(done.data["detail"].as_str().unwrap().contains("ready: old"), "{log}");
        assert!(!log.contains("joining"), "{log}");
    }

    /// A pid that is already gone is said before the queueing.
    #[test]
    fn a_pid_that_is_already_gone_ends_the_wait_before_it_could_queue() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one").display().to_string();
        let first = RefCell::new(Some(holder(dir.path(), &one, "agent-first")));
        let mut on_sleep = || {
            first.borrow_mut().take();
        };
        let mut clock = HookClock {
            inner: FakeClock::default(),
            on_sleep: &mut on_sleep,
        };
        let files = FakeFiles::default();
        let (r, log) = run_world(
            &["--pid", "77", "--max", "1h"],
            &files,
            dir.path(),
            &one,
            5,
            "agent-second",
            &mut clock,
            Presence::Gone,
            &|_| None,
            Box::new(|_| Presence::Running),
        );
        let done = r.unwrap_or_else(|e| panic!("{}\n{log}", e.message));
        assert_eq!(done.data["detail"], "not running at the start", "{log}");
        assert!(log.contains("pid 77 is not running"), "{log}");
        assert!(!log.contains("waiting for this worktree"), "it ends before it could queue: {log}");
    }

    /// A process that ends while the wait queues ends it as done (the same cause as a line: the look comes only after the lock).
    #[test]
    fn a_process_that_ends_while_the_wait_queues_ends_it() {
        use paddock_proc::StartTime;
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one").display().to_string();
        let _first = holder(dir.path(), &one, "agent-first");
        let ended = std::rc::Rc::new(std::cell::Cell::new(false));
        let flag = ended.clone();
        let mut looks = 0;
        let mut on_sleep = || {
            looks += 1;
            if looks == 2 {
                ended.set(true);
            }
        };
        let mut clock = HookClock {
            inner: FakeClock::default(),
            on_sleep: &mut on_sleep,
        };
        let files = FakeFiles::default();
        let (r, log) = run_world(
            &["--pid", "77", "--max", "30s"],
            &files,
            dir.path(),
            &one,
            5,
            "agent-second",
            &mut clock,
            Presence::Running,
            &|_| Some(ProcessId::new(77, StartTime::from_micros(3))),
            Box::new(move |_| if flag.get() { Presence::Gone } else { Presence::Running }),
        );
        let done = r.unwrap_or_else(|e| panic!("{}\n{log}", e.message));
        assert!(done.text.contains("seen while queued"), "{log}");
    }

    /// A run that writes its end record while the wait queues ends it as done.
    #[test]
    fn a_run_that_writes_its_end_record_while_the_wait_queues_ends_it() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one").display().to_string();
        let _first = holder(dir.path(), &one, "agent-first");
        let log_path = paddock_testkit::path::abs(["runs", "agent", "20261215T000000.000Z-cargo-test.log"]);
        let text = log_path.to_string_lossy().into_owned();
        let files = FakeFiles::default();
        files.put(&text, &format!("{}\n", paddock_run::capture::LOG_HEADER));
        let end = paddock_run::capture::RunEnd {
            exit: 0,
            seconds: 1.0,
            hung: false,
            class: None,
            quiet_max_secs: None,
            held_secs: None,
        };
        let mut looks = 0;
        let mut on_sleep = || {
            looks += 1;
            if looks == 2 {
                files.append(&text, &format!("{}\n", end.record(&log_path)));
            }
        };
        let mut clock = HookClock {
            inner: FakeClock::default(),
            on_sleep: &mut on_sleep,
        };
        let (r, log) = run_clocked(
            &["--run", &text, "--max", "30s"],
            &files,
            dir.path(),
            &one,
            5,
            "agent-second",
            &mut clock,
        );
        let done = r.unwrap_or_else(|e| panic!("{}\n{log}", e.message));
        assert!(done.text.contains("seen while queued"), "{log}");
    }

    /// The start is the start of the last unfinished line: a half line is read whole, never matched in pieces; control characters of a
    /// line never reach the terminal.
    #[test]
    fn a_half_written_line_is_read_whole_and_control_characters_are_replaced() {
        let files = FakeFiles::default();
        files.put("l", "old\nxrc");
        let re = Regex::new("^rc=").unwrap();
        let start = read_start(&files, Path::new("l"), &re, false).unwrap();
        assert_eq!(start.offset, 4, "after the last line end, before the half line");
        let mut probe = LineProbe::at(&files, "l".into(), re, "x".into(), start.offset);
        files.append("l", "=1\n");
        assert!(
            matches!(probe.poll().unwrap(), Poll::Pending(_)),
            "xrc=1 is one line and does not match ^rc="
        );
        assert_eq!(truncate("a\u{1b}[31mb\n", 80), "a [31mb ");
    }

    /// The running wait of a worktree for the file wait `line` in `file`: the target `--file <file> --line <line>` gives.
    fn file_holder(dir: &Path, root: &str, file: &str, line: &str) -> crate::wait_lock::WorktreeLock {
        use paddock_proc::StartTime;
        let running = |_: ProcessId| Presence::Running;
        crate::wait_lock::acquire_worktree(
            &crate::wait_lock::WorktreeLocks {
                dir: dir.into(),
                root: PathBuf::from(root),
                me: ProcessId::new(4242, StartTime::from_micros(7)),
                now_unix: 1_000,
                owner: "agent-first".into(),
                presence: &running,
            },
            &format!("file:{} line:{line}", absolute(Path::new(file))),
            300,
        )
        .unwrap()
    }

    /// Run 11339 (landing 7), both orders without a race: a joined file wait also reads the line itself while it queues, so when the line
    /// is written it ends as done in one of two ways, each correct and each naming how it saw the line. The line is seen at a look of
    /// the queue before the running wait shares its result:
    #[test]
    fn a_joined_file_wait_that_sees_the_line_before_the_shared_result_ends_done_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one").display().to_string();
        let _first = file_holder(dir.path(), &one, "l", "^go");
        let files = FakeFiles::default();
        files.put("l", "old\n");
        let mut looks = 0;
        let mut on_sleep = || {
            looks += 1;
            if looks == 2 {
                files.append("l", "go\n");
            }
        };
        let mut clock = HookClock {
            inner: FakeClock::default(),
            on_sleep: &mut on_sleep,
        };
        let argv = ["--file", "l", "--line", "^go", "--max", "30s"];
        let (r, log) = run_clocked(&argv, &files, dir.path(), &one, 5, "agent-second", &mut clock);
        let done = r.unwrap_or_else(|e| panic!("{}\n{log}", e.message));
        assert_eq!(done.data["result"], "done", "{log}");
        assert!(done.data["detail"].as_str().unwrap().contains("seen while queued"), "{}", done.data);
        assert!(log.contains("joining this worktree's running wait"), "{log}");
    }

    /// The other order: the running wait shares its result (it saw the line first) while the joined wait's own look has not met the line.
    #[test]
    fn a_joined_file_wait_ends_with_the_shared_result_when_the_running_wait_saw_the_line_first() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one").display().to_string();
        let first = RefCell::new(Some(file_holder(dir.path(), &one, "l", "^go")));
        let files = FakeFiles::default();
        files.put("l", "old\n");
        let mut looks = 0;
        let mut on_sleep = || {
            looks += 1;
            if looks == 2
                && let Some(f) = first.borrow_mut().take()
            {
                f.share(&crate::wait_lock::Shared {
                    ok: true,
                    detail: "line matched: go".into(),
                    position: None,
                })
                .unwrap();
            }
        };
        let mut clock = HookClock {
            inner: FakeClock::default(),
            on_sleep: &mut on_sleep,
        };
        let argv = ["--file", "l", "--line", "^go", "--max", "30s"];
        let (r, log) = run_clocked(&argv, &files, dir.path(), &one, 5, "agent-second", &mut clock);
        let done = r.unwrap_or_else(|e| panic!("{}\n{log}", e.message));
        assert_eq!(done.data["result"], "done", "{log}");
        assert!(
            done.data["detail"]
                .as_str()
                .unwrap()
                .contains("shared by the joined wait, pid 4242"),
            "{}",
            done.data
        );
    }

    /// A joined line wait must not end on a line that was written before it began: wait A waits for `^ready`, the service writes "ready", B
    /// restarts the service and joins A (B's start is after that line), and A shares `done` at its end. B's answer is the next "ready".
    #[test]
    fn a_joined_line_wait_does_not_end_on_a_line_written_before_it_began() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one").display().to_string();
        let files = FakeFiles::default();
        files.put("l", "old\nready\n");
        let first = RefCell::new(Some(file_holder(dir.path(), &one, "l", "^ready")));
        let mut looks = 0;
        let mut on_sleep = || {
            looks += 1;
            if looks == 2
                && let Some(f) = first.borrow_mut().take()
            {
                // A saw the old "ready" (it ends at byte 10) and shares it; B began at byte 10.
                f.share(&crate::wait_lock::Shared {
                    ok: true,
                    detail: "line matched: ready".into(),
                    position: Some(10),
                })
                .unwrap();
            }
            if looks == 4 {
                files.append("l", "ready\n");
            }
        };
        let mut clock = HookClock {
            inner: FakeClock::default(),
            on_sleep: &mut on_sleep,
        };
        let argv = ["--file", "l", "--line", "^ready", "--max", "1h"];
        let (r, log) = run_clocked(&argv, &files, dir.path(), &one, 5, "agent-second", &mut clock);
        let done = r.unwrap_or_else(|e| panic!("{}\n{log}", e.message));
        assert_eq!(done.data["result"], "done", "{log}");
        let detail = done.data["detail"].as_str().unwrap();
        assert!(
            !detail.contains("shared by the joined wait"),
            "ended on the old line: {detail}\n{log}"
        );
        assert!(log.contains("before this wait began"), "{log}");
    }

    /// User decision 738: a second wait for the running wait's target joins it and ends with its result, done or failed, without a look
    /// of its own (the joiner's `--pid 99` here could not even be identified).
    #[test]
    fn a_second_wait_for_the_same_target_joins_the_running_one_and_shares_its_result() {
        for ok in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let one = dir.path().join("one").display().to_string();
            let first = RefCell::new(Some(holder(dir.path(), &one, "agent-first")));
            let mut looks = 0;
            let mut on_sleep = || {
                looks += 1;
                if looks == 2
                    && let Some(f) = first.borrow_mut().take()
                {
                    f.share(&crate::wait_lock::Shared {
                        ok,
                        detail: "pid 99 exited".into(),
                        position: None,
                    })
                    .unwrap();
                }
            };
            let mut clock = HookClock {
                inner: FakeClock::default(),
                on_sleep: &mut on_sleep,
            };
            let files = FakeFiles::default();
            let (r, log) = run_clocked(
                &["--pid", "99", "--max", "1h"],
                &files,
                dir.path(),
                &one,
                5,
                "agent-first",
                &mut clock,
            );
            assert_eq!(log.matches("wait: joining this worktree's running wait").count(), 1, "{log}");
            assert!(!log.contains("superseded"), "{log}");
            if ok {
                let r = r.unwrap();
                assert_eq!(r.data["result"], "done", "{log}");
                assert!(r.data["detail"].as_str().unwrap().contains("pid 99 exited"), "{}", r.data);
            } else {
                let e = r.unwrap_err();
                assert!(
                    e.message.contains("pid 99 exited") && e.message.contains("pid 4242"),
                    "{}",
                    e.message
                );
            }
        }
    }

    /// User decision 738: a wait never ends the running wait of its own owner (the old "superseded by" broke three agents' waits); with a
    /// running wait that does not end, the second one gives up at its own --max (ER-32: never unbounded), naming it.
    #[test]
    fn a_wait_never_ends_the_running_wait_of_its_owner_and_gives_up_at_its_own_max() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one").display().to_string();
        let first = holder(dir.path(), &one, "agent-a");
        let files = FakeFiles::default();
        files.put("l", "nothing\n");
        let argv = ["--file", "l", "--line", "ready", "--max", "10s"];
        let (r, log) = run_owned(&argv, &files, dir.path(), &one, 5, "agent-a");
        let e = r.unwrap_err();
        assert!(e.message.starts_with("::error::wait: gave up after 10s (--max)"), "{}", e.message);
        assert!(e.message.contains("pid 4242") && e.message.contains("pid:99"), "{}", e.message);
        assert!(!log.contains("superseded"), "{log}");
        let base = dir.path().join("worktrees").join(crate::wait_lock::file_name(&one));
        assert!(
            !base.with_extension("supersede").try_exists().unwrap(),
            "the running wait is never asked to end"
        );
        assert!(std::fs::read_to_string(base.with_extension("info")).unwrap().starts_with("4242 "));
        drop(first);
    }

    #[test]
    fn the_worktree_lock_is_released_when_a_wait_ends_at_max() {
        let dir = tempfile::tempdir().unwrap();
        let one = dir.path().join("one").display().to_string();
        let files = FakeFiles::default();
        files.put("l", "nothing\n");
        let argv = [
            "--file",
            "l",
            "--line",
            "ready",
            "--include-past",
            "--max",
            "3s",
            "--interval",
            "1s",
        ];
        let (r, _) = run_in_worktree(&argv, &files, dir.path(), &one, 5);
        assert!(r.is_err(), "the wait ends at --max");
        files.put("l", "ready\n");
        let (r, _) = run_in_worktree(&argv, &files, dir.path(), &one, 6);
        assert_eq!(r.unwrap().data["result"], "done", "the next wait in the worktree is not refused");
    }
}
