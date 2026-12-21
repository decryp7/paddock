//! The trial queue of `./dev ci dispatch --trial` (user decision 390, 2026-12-12): one shared queue in front of the runners.
//!
//! **Why.** Train bk's rule 54 took about 12 h because builder trials took the runners between its apps, and four trials gave up after 2
//! to 3 h of `--max` spent waiting in `yield_to_trains` and the reservation wait. A wait for a turn is not run time.
//!
//! **Order.** Runs that go first ([`super::dispatch::goes_first`]: a landing run, the throwaway ref of rule 54) are never queued. A
//! builder's trial (`trial/<branch>`) is admitted only when
//! 1. no run that goes first is queued or running, on any workflow (the shared runners are one machine each),
//! 2. no train CI sequence holds the local reservation ([`super::reservation::Held`], which covers the gaps between the workflows of a
//!    sequence, when no train run exists yet),
//! 3. it is first in line among the trials of this machine, and
//! 4. fewer than [`TRIAL_CAP`] trials run: the unfinished `trial/*` runs on the server plus the trials this machine admitted whose run
//!    is not on the server yet.
//!
//! A trial under `trial/sync/` is an integrator's member trial (train work, decision 390 names builder trials): it is neither queued nor
//! counted.
//!
//! **Max.** The wait for a turn is bounded by no `--max`: it ends only at [`crate::throttle::WAIT_BACKSTOP`] (ER-32, the shared
//! backstop of the throttle queue, whose judgement is a queue that makes no progress, not its length) or when the CI server cannot be read.
//! `--max` counts from the admission: the runner-busy wait, the health hold and the search for the run all start their clock when the
//! turn is given, as `./dev gen check` counts a generator's hang guard from its slot and not from its queue (212f0d293).
//!
//! **State (ER-51).** One *ticket* per queued or admitted trial, a file `<seq>.<pid>.<started>.<w|a>.<label>.ticket` under the queue
//! folder. The dispatcher holds a kernel file lock on its ticket for its whole life (queued, admitted, until its run is on the server) and
//! drops it with the file at the end. The kernel frees the lock when the holder ends however it ends, so a ticket nobody holds is a dead
//! holder's: whoever finds it takes the lock and removes the file, never judging a pid. The holder's identity (pid and start time,
//! [`ProcessId`]) is in the name for the lines that say whom a trial waits behind; nothing acts on it. A ticket is made under a name no
//! scan reads, locked, and only then renamed into place, so a scan never sees a ticket that is not yet locked. The state flips by
//! a rename (the lock follows the file), so a reader never needs to read a locked file.
//!
//! **Common practice (ER-37).** GitHub's merge queue and Bors both queue in order of arrival, run a bounded number of groups at once
//! (GitHub: `max_entries_to_build`, Bors: one batch) and let a failing or departed entry leave the queue without blocking the ones
//! behind. This is the same shape on the machine's lock files: first in, first out; a cap of two builds; a departed holder's entry is
//! dropped. Trains rank above it, as a merge queue ranks above ordinary pull requests.

use super::client::{Client, RunInfo};
use super::dispatch::{Dispatched, Target, goes_first, unfinished_runs};
use super::reservation::Held;
use super::rule54::window::{self, Quiet};
use crate::health::{Health, wait_held};
use crate::http::Http;
use crate::wait::{Clock, Outcome, Poll, Probe, fmt_duration, wait_for};
use paddock_ci_config::settings::declared::PADDOCK_CI_QUEUE_ROOT;
use paddock_ci_config::settings::{EnvFn, Settings};
use paddock_env::held_lock::{HeldLock, Mode};
use paddock_proc::{ProcessId, StartTime};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How many builder trials run at once (user decision 390).
pub const TRIAL_CAP: usize = 2;

/// The ending of a ticket's file name.
const SUFFIX: &str = ".ticket";

/// What `PADDOCK_CI_QUEUE_ROOT` names, else `ci-dispatch-queue` beside the train reservation's folder.
pub fn queue_root() -> Option<PathBuf> {
    let env = |k: &str| std::env::var(k).ok();
    if let Some(p) = Settings::new(&EnvFn(&env)).get(PADDOCK_CI_QUEUE_ROOT) {
        return Some(PathBuf::from(p));
    }
    super::reservation::lock_root()?.parent().map(|p| p.join("ci-dispatch-queue"))
}

/// Whether a ref is a builder's trial: `trial/<branch>`, not an integrator's `trial/sync/...` member trial.
pub fn is_builder_trial(git_ref: &str) -> bool {
    let r = git_ref.strip_prefix("refs/heads/").unwrap_or(git_ref);
    r.starts_with("trial/") && !r.starts_with("trial/sync/")
}

/// One ticket as its name says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    /// Arrival order: microseconds since the epoch when the ticket was made.
    pub seq: u64,
    /// The dispatcher: pid and start time.
    pub holder: ProcessId,
    /// Admitted (its trial is being pushed and dispatched) as against waiting for its turn.
    pub admitted: bool,
    /// The branch (characters outside `A-Za-z0-9_-` shown as `_`).
    pub label: String,
}

impl Seen {
    fn file_name(&self) -> String {
        format!(
            "{:020}.{}.{}.{}.{}{SUFFIX}",
            self.seq,
            self.holder.pid(),
            self.holder.started().as_micros(),
            if self.admitted { 'a' } else { 'w' },
            self.label
        )
    }

    fn parse(name: &str) -> Option<Seen> {
        let stem = name.strip_suffix(SUFFIX)?;
        let mut parts = stem.splitn(5, '.');
        let seq = parts.next()?.parse().ok()?;
        let pid = parts.next()?.parse().ok()?;
        let started = parts.next()?.parse().ok()?;
        let admitted = match parts.next()? {
            "a" => true,
            "w" => false,
            _ => return None,
        };
        let label = parts.next()?.to_string();
        Some(Seen {
            seq,
            holder: ProcessId::new(pid, StartTime::from_micros(started)),
            admitted,
            label,
        })
    }

    fn describe(&self) -> String {
        format!(
            "{} ({}, {})",
            self.label,
            self.holder,
            if self.admitted { "admitted" } else { "waiting" }
        )
    }
}

/// The label of a branch in a ticket name.
fn label_of(branch: &str) -> String {
    branch
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(60)
        .collect()
}

/// The queue folder.
#[derive(Debug, Clone)]
pub struct Queue {
    dir: PathBuf,
}

/// What a scan of the folder found.
#[derive(Debug, Default)]
pub struct Scan {
    /// Tickets whose holders are alive (their lock is held), other than the scanner's own, oldest first.
    pub live: Vec<Seen>,
    /// Tickets of holders that are gone: the lock was free, the scanner took it and removed the file.
    pub taken_over: Vec<Seen>,
}

impl Queue {
    /// The queue in `dir`.
    pub fn new(dir: PathBuf) -> Queue {
        Queue { dir }
    }

    /// Joins the queue: a locked ticket for `branch` with arrival `seq`, held by `me`, waiting.
    pub fn join(&self, branch: &str, seq: u64, me: ProcessId) -> Result<Ticket, String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        let seen = Seen {
            seq,
            holder: me,
            admitted: false,
            label: label_of(branch),
        };
        // Made under a name no scan reads, locked, then renamed into place: a scan never meets a ticket that is not locked yet.
        let made = self.dir.join(format!("making.{}.{}.tmp", me.pid(), seq));
        let file = File::options()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&made)
            .map_err(|e| format!("{}: {e}", made.display()))?;
        let lock = HeldLock::try_lock(file, Mode::Exclusive)
            .map_err(|e| format!("{}: cannot be locked ({e})", made.display()))?
            .ok_or_else(|| format!("{}: cannot be locked (another handle holds it)", made.display()))?;
        let path = self.dir.join(seen.file_name());
        std::fs::rename(&made, &path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Ticket {
            _lock: Some(lock),
            path,
            seen,
            kept: false,
        })
    }

    /// The tickets in the folder except `own`: those whose lock is held are live; one whose lock is free belongs to a holder that ended
    /// (the kernel dropped the lock), so the scanner now holds it and removes the file (the dead holder's turn is taken over).
    pub fn scan(&self, own: &Path) -> Result<Scan, String> {
        let mut scan = Scan::default();
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(scan),
            Err(e) => return Err(format!("{}: {e}", self.dir.display())),
        };
        for entry in entries {
            let path = entry.map_err(|e| format!("{}: {e}", self.dir.display()))?.path();
            let Some(seen) = path.file_name().and_then(|n| n.to_str()).and_then(Seen::parse) else {
                continue;
            };
            if path == own {
                continue;
            }
            // Opened to be locked, never read or written.
            let Ok(file) = File::options().write(true).open(&path) else {
                // Removed by its holder between the listing and now.
                continue;
            };
            match HeldLock::try_lock(file, Mode::Exclusive) {
                Ok(Some(_held)) => {
                    // Nobody holds it: its holder ended. We hold the lock now, so no one else acts on this file.
                    let _ = std::fs::remove_file(&path);
                    scan.taken_over.push(seen);
                }
                Ok(None) => scan.live.push(seen),
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        scan.live.sort_by_key(|s| (s.seq, s.holder.pid()));
        Ok(scan)
    }
}

/// A place in the queue, held while this value lives. Dropping it ends the turn: the file goes, then the lock.
#[derive(Debug)]
pub struct Ticket {
    /// Holds the kernel lock for as long as it is open (never read: closing it is its use).
    _lock: Option<HeldLock>,
    path: PathBuf,
    seen: Seen,
    /// Set by a test that stands in for a killed holder: its file stays.
    kept: bool,
}

impl Ticket {
    /// This ticket as its name says it.
    pub fn seen(&self) -> &Seen {
        &self.seen
    }

    /// Flips the ticket to admitted, by renaming it (the lock stays with the file).
    fn admit(&mut self) -> Result<(), String> {
        let mut seen = self.seen.clone();
        seen.admitted = true;
        let to = self.path.with_file_name(seen.file_name());
        std::fs::rename(&self.path, &to).map_err(|e| format!("{}: {e}", to.display()))?;
        self.path = to;
        self.seen = seen;
        Ok(())
    }

    /// The holder ended without its drop running (a killed process): the kernel frees the lock and the file stays. For tests.
    #[cfg(test)]
    pub(crate) fn abandon(mut self) -> PathBuf {
        self.kept = true;
        self._lock = None;
        self.path.clone()
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if !self.kept {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// What the probe sees at one look.
#[derive(Debug, Default)]
pub struct View {
    /// Unfinished runs that go first, as text.
    pub first_runs: Vec<String>,
    /// Unfinished builder trials on the server: `(id, text)`.
    pub trial_runs: Vec<(u64, String)>,
    /// The holder of the train CI reservation, when held.
    pub reservation: Option<String>,
    /// Live tickets other than this one's.
    pub others: Vec<Seen>,
}

/// What the look decides.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The turn is given.
    Go,
    /// Not yet: the place among the waiting trials (1 is next), how many wait, and what holds it up.
    Wait {
        /// This trial's place, 1 first.
        place: usize,
        /// How many trials wait, this one included.
        of: usize,
        /// What it waits behind, in the order of the rules.
        behind: Vec<String>,
    },
}

/// The pure decision for a ticket of arrival `seq`.
pub fn decide(view: &View, seq: u64) -> Verdict {
    let ahead: Vec<&Seen> = view.others.iter().filter(|s| !s.admitted && s.seq < seq).collect();
    let waiting = view.others.iter().filter(|s| !s.admitted).count() + 1;
    let admitted: Vec<&Seen> = view.others.iter().filter(|s| s.admitted).collect();
    let mut behind = Vec::new();
    if let Some(holder) = &view.reservation {
        behind.push(format!("a train's CI sequence holds the runners ({holder})"));
    }
    for r in &view.first_runs {
        behind.push(format!("{r} goes first"));
    }
    for s in &ahead {
        behind.push(format!("trial {} is ahead in the queue", s.describe()));
    }
    let running = view.trial_runs.len() + admitted.len();
    if running >= TRIAL_CAP {
        let mut who: Vec<String> = view.trial_runs.iter().map(|(_, t)| t.clone()).collect();
        who.extend(admitted.iter().map(|s| format!("trial {} being sent", s.describe())));
        behind.push(format!("{running} trials run (at most {TRIAL_CAP} at once): {}", who.join(", ")));
    }
    if behind.is_empty() {
        Verdict::Go
    } else {
        Verdict::Wait {
            place: ahead.len() + 1,
            of: waiting,
            behind,
        }
    }
}

/// The look at the server and the folder, until [`decide`] says go; then the ticket flips to admitted.
struct TurnProbe<'a, 'b> {
    client: &'a mut Client<'b>,
    queue: &'a Queue,
    ticket: &'a mut Ticket,
    reservation: &'a mut dyn Held,
    notes: Vec<String>,
    said: String,
}

fn run_text(r: &RunInfo) -> String {
    format!(
        "run {} ({}, {}) on {}",
        r.id,
        r.workflow(),
        r.status,
        r.git_ref().strip_prefix("refs/heads/").unwrap_or(r.git_ref())
    )
}

impl Probe for TurnProbe<'_, '_> {
    fn policy(&self) -> crate::wait::Policy {
        crate::wait::Policy::count()
    }
    fn describe(&self) -> String {
        "its turn in the trial queue (no --max counts here; it counts from the dispatch)".into()
    }

    fn poll(&mut self) -> Result<Poll, String> {
        let runs = unfinished_runs(self.client)?;
        let scan = self.queue.scan(&self.ticket.path)?;
        for gone in &scan.taken_over {
            self.notes
                .push(format!("queue: took over the turn of {} (its holder ended)", gone.describe()));
        }
        let view = View {
            first_runs: runs.iter().filter(|r| goes_first(r)).map(run_text).collect(),
            trial_runs: runs
                .iter()
                .filter(|r| is_builder_trial(r.git_ref()))
                .map(|r| (r.id, run_text(r)))
                .collect(),
            reservation: self.reservation.holder()?,
            others: scan.live,
        };
        Ok(match decide(&view, self.ticket.seen.seq) {
            Verdict::Go => {
                self.ticket.admit()?;
                Poll::Done(format!(
                    "admitted ({} trial(s) run, {} wait)",
                    view.trial_runs.len(),
                    view.others.iter().filter(|s| !s.admitted).count()
                ))
            }
            Verdict::Wait { place, of, behind } => {
                let line = format!("place {place} of {of}; waits behind: {}", behind.join("; "));
                if line != self.said {
                    self.notes.push(format!("queue: {line}"));
                    self.said.clone_from(&line);
                }
                Poll::Pending(line)
            }
        })
    }

    fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    fn next_step(&self) -> String {
        "the queue moves when a trial or a train run finishes: wait for those (`./dev wait --ci-run <id> --max <duration>`), then dispatch again".into()
    }
}

/// Waits for the turn of `ticket`: `Ok(Ok(waited))` once it is admitted; `Ok(Err(ended))` when the wait ended without a turn (the
/// backstop `limit`, or Gitea down for all of it), the `::error::` already logged; `Err` when the run list or the folder could not be read.
/// `limit` is a backstop (ER-32), never `--max`: the caller's `--max` counts from the admission.
#[allow(clippy::too_many_arguments)]
pub fn wait_turn(
    http: &mut dyn Http,
    target: &Target<'_>,
    queue: &Queue,
    ticket: &mut Ticket,
    reservation: &mut dyn Held,
    clock: &mut dyn Clock,
    limit: Duration,
    interval: Duration,
    log: &mut dyn Write,
    health: Option<&mut Health<'_>>,
) -> Result<Result<Duration, Dispatched>, String> {
    let before = clock.elapsed();
    let mut client = Client::new(http, target.server, target.repo, target.token);
    let mut probe = TurnProbe {
        client: &mut client,
        queue,
        ticket,
        reservation,
        notes: Vec::new(),
        said: String::new(),
    };
    match wait_held(&mut probe, health, clock, limit, interval, log) {
        Outcome::Done { .. } => Ok(Ok(clock.elapsed() - before)),
        Outcome::TimedOut { last, max } => {
            let _ = writeln!(
                log,
                "::error::dispatch: the trial queue gave no turn within {} (the backstop of a wait, not --max): {last}. Next: {}.",
                fmt_duration(max),
                probe.next_step()
            );
            Ok(Err(Dispatched::StillBusy { last }))
        }
        Outcome::Broken { error, .. } => Err(format!("the run list or the queue folder could not be read: {error}")),
        Outcome::Failed { detail, .. } => Err(detail),
    }
}

/// A clock that counts from the moment it was made, so a wait with its own limit does not inherit the time already spent: the
/// quiet-window wait is not run time of `--max`, and `--max` is not spent on it.
struct Since<'a> {
    inner: &'a mut dyn Clock,
    from: Duration,
}

impl Clock for Since<'_> {
    fn elapsed(&self) -> Duration {
        self.inner.elapsed().saturating_sub(self.from)
    }
    fn sleep(&mut self, d: Duration) {
        self.inner.sleep(d);
    }
}

/// Waits while the nightly's quiet window forbids the start ([`Quiet::refusal`]).
struct QuietProbe<'a> {
    quiet: &'a Quiet,
    said: bool,
    notes: Vec<String>,
}

impl Probe for QuietProbe<'_> {
    fn policy(&self) -> crate::wait::Policy {
        crate::wait::Policy::count()
    }
    fn describe(&self) -> String {
        "the nightly's quiet window to end (no --max counts here; it counts from the dispatch)".into()
    }
    fn poll(&mut self) -> Result<Poll, String> {
        Ok(match self.quiet.refusal() {
            None => Poll::Done("outside the quiet window".into()),
            Some(_) => {
                let line = format!("waiting: quiet window until {} UTC", window::ends_at());
                if !self.said {
                    self.said = true;
                    self.notes.push(format!("queue: {line}"));
                }
                Poll::Pending(line)
            }
        })
    }
    fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }
    fn next_step(&self) -> String {
        "dispatch again after the window ends".into()
    }
}

/// Waits until the quiet window lets the start go (user decision 390, 2026-12-12: a dispatch that falls in it queues until it ends and
/// says so, instead of being refused). `Ok(waited)`: the start may go now (`ZERO` when it could at once, or when the run can never fit
/// outside the window: the last look before the POST refuses it as before). The wait is not `--max` (that counts from the dispatch):
/// it is bounded by `limit`, a backstop (ER-32), on a clock of its own.
pub fn wait_quiet_window(
    quiet: &Quiet,
    clock: &mut dyn Clock,
    limit: Duration,
    interval: Duration,
    log: &mut dyn Write,
) -> Result<Duration, String> {
    if !window::fits_outside(quiet.expected) {
        return Ok(Duration::ZERO);
    }
    let from = clock.elapsed();
    let mut own = Since { inner: clock, from };
    let mut probe = QuietProbe {
        quiet,
        said: false,
        notes: Vec::new(),
    };
    match wait_for(&mut probe, &mut own, limit, interval, log) {
        Outcome::Done { elapsed, .. } => Ok(elapsed),
        Outcome::TimedOut { last, max } => Err(format!("{last} after {} (the backstop of a wait, not --max)", fmt_duration(max))),
        Outcome::Broken { error, .. } | Outcome::Failed { detail: error, .. } => Err(error),
    }
}

/// The longest the wait for a turn runs, whatever `--max` says: the shared backstop of a queue wait ([`crate::throttle::WAIT_BACKSTOP`],
/// ER-32). `--max` counts from the admission, never here.
pub fn turn_limit(_max: Duration) -> Duration {
    crate::throttle::WAIT_BACKSTOP
}

#[cfg(test)]
mod tests;
