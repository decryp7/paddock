//! The trial queue of `./dev ci dispatch --trial` (user decision 390, 2026-12-12): one shared queue in front of the runners.
//!
//! **Why.** Train bk's rule 54 took about 12 h because builder trials took the runners between its apps, and four trials gave up after 2
//! to 3 h of `--max` spent waiting. A wait for a turn is not run time.
//!
//! **Order.** Runs that go first ([`super::dispatch::goes_first`]: a landing run, the throwaway ref of rule 54) are never queued. A
//! builder's trial (`trial/<branch>`) is admitted only when
//! 1. no run that goes first is queued or running, on any workflow (the shared runners are one machine each),
//! 2. it is first in line among the trials of this machine, and
//! 3. fewer than [`TRIAL_CAP`] trials run: the unfinished `trial/*` runs on the server plus the trials this machine admitted whose run
//!    is not on the server yet.
//!
//! **Max.** The wait for a turn is bounded by no `--max`: it ends only at [`TURN_BACKSTOP`] (ER-32) or when the CI server cannot be read.
//! `--max` counts from the admission: the runner-busy wait, the health hold and the search for the run all start their clock when the
//! turn is given.
//!
//! **A second line, for the single test runs on Linux** (`./dev ci run-test`, roadmap 2163): the same order and the same tickets, in a folder
//! of its own ([`Line::SingleRuns`]). On 2 January 2027 six of them held all six places of the Linux machine, and a landing's run waited.
//! At most [`SINGLE_CAP`] run at once, and none starts while a landing or a run of rule 54 still needs a place there ([`still_needs`]).
//! Once all its Linux jobs have one, the single runs go on. The wait ends with the command's `--max`. A run that is there already isn't
//! stopped.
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
//! dropped. A landing ranks above it, as a merge queue ranks above ordinary pull requests.

use super::client::{Client, RunInfo, WholeJob};
use super::dispatch::{Dispatched, Target, class_of, goes_first, unfinished_runs};
use super::role::Role;
use super::run_test::Os;
use crate::health::{Health, wait_held};
use crate::http::Http;
use crate::wait::{Clock, Outcome, Poll, Probe, fmt_duration};
use paddock_ci_config::settings::declared::PADDOCK_CI_QUEUE_ROOT;
use paddock_ci_config::settings::{EnvFn, Settings};
use paddock_cli::CliError;
use paddock_env::held_lock::{HeldLock, Mode};
use paddock_env::{There, there};
use paddock_proc::{ProcessId, StartTime};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How many builder trials run at once (user decision 390).
pub const TRIAL_CAP: usize = 2;

/// How many single test runs are on the Linux machine at once. It has six places (2 January 2027), so two stay free.
pub const SINGLE_CAP: usize = 4;

/// The ending of a ticket's file name.
const SUFFIX: &str = ".ticket";

/// What `PADDOCK_CI_QUEUE_ROOT` names, else `ci-dispatch-queue` beside the test machines' lock folder (`./dev places --get lock-root`).
///
/// # Errors
/// The current folder, or the lock folder from there, is not known.
pub fn queue_root() -> Result<PathBuf, CliError> {
    queue_root_from(&crate::process_env::var, &crate::repo_root::here)
}

/// [`queue_root`] over an environment and a current folder.
pub(super) fn queue_root_from(
    env: &dyn Fn(&str) -> Option<String>,
    here: &dyn Fn() -> Result<PathBuf, CliError>,
) -> Result<PathBuf, CliError> {
    if let Some(p) = Settings::new(&EnvFn(env)).get(PADDOCK_CI_QUEUE_ROOT) {
        return Ok(PathBuf::from(p));
    }
    let locks = here()
        .and_then(|here| crate::places::Layout::derive(&here, env, false).lock_root)
        .map_err(|e| e.with_another_hint("Or set PADDOCK_CI_QUEUE_ROOT to the queue's folder."))?;
    let beside = locks.parent().map(|p| p.join("ci-dispatch-queue"));
    beside.ok_or_else(|| CliError::failure(format!("The lock folder {} has no folder around it.", locks.display())))
}

/// Which runs wait here for each other. The two lines know nothing of each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    /// The trials of `./dev ci dispatch --trial`.
    Trials,
    /// The runs of `./dev ci run-test` on Linux.
    SingleRuns,
}

impl Line {
    fn cap(self) -> usize {
        match self {
            Line::Trials => TRIAL_CAP,
            Line::SingleRuns => SINGLE_CAP,
        }
    }

    /// What one of them is called.
    fn one(self) -> &'static str {
        match self {
            Line::Trials => "trial",
            Line::SingleRuns => "single test run",
        }
    }

    /// The command that holds its tickets while it runs.
    fn command(self) -> &'static str {
        match self {
            Line::Trials => "./dev ci dispatch",
            Line::SingleRuns => "./dev ci run-test",
        }
    }

    /// The folder of its tickets, in or below the queue's.
    fn folder(self, root: PathBuf) -> PathBuf {
        match self {
            Line::Trials => root,
            Line::SingleRuns => root.join("single-runs"),
        }
    }

    /// Whether an unfinished run on the server takes one of its places; `None` when only the jobs of the run say that.
    fn holds_a_place(self, r: &RunInfo) -> Option<bool> {
        match self {
            Line::Trials => Some(is_trial(r.git_ref())),
            Line::SingleRuns if r.workflow() != super::run_test::WORKFLOW => Some(false),
            Line::SingleRuns => super::run_test::os_of_title(&r.title).map(|os| os == Os::Linux),
        }
    }
}

/// Whether a single run tests on Linux, from its jobs. One whose jobs name no system may do so.
fn is_on_linux(jobs: &[WholeJob]) -> bool {
    !jobs.iter().flat_map(|j| &j.timed.labels).any(|l| class_of(l).is_some())
}

/// What a landing or a run of rule 54 still needs on the Linux machine, from its jobs; `None` when every Linux job has its place.
///
/// A job has one when the server says `in_progress` or `completed`, and no other word counts as one. A job that waits for another is
/// `requested`: in a landing all of them wait only for the plan, so what they need isn't known before it has ended, whatever their system.
/// In rule 54 they wait for each other to the very end, so there it holds nothing.
pub(super) fn still_needs(role: Role, jobs: &[WholeJob]) -> Option<String> {
    if jobs.is_empty() {
        return Some("has no jobs yet".into());
    }
    let waits = jobs.iter().find(|j| match j.times.status.as_str() {
        "in_progress" | "completed" => false,
        "requested" => role != Role::Rule54,
        _ => j.timed.labels.iter().all(|l| class_of(l).is_none()),
    })?;
    Some(format!(
        "still needs a place on Linux: job {:?} is {}",
        waits.times.name, waits.times.status
    ))
}

/// Whether a ref is a trial: `trial/<branch>`.
pub fn is_trial(git_ref: &str) -> bool {
    git_ref.strip_prefix("refs/heads/").unwrap_or(git_ref).starts_with("trial/")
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

/// One line of the queue and the folder of its tickets.
#[derive(Debug, Clone)]
pub struct Queue {
    line: Line,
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
    /// The queue of `line` below `root` ([`queue_root`]).
    pub fn new(line: Line, root: PathBuf) -> Queue {
        Queue {
            line,
            dir: line.folder(root),
        }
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
            let file = match there(File::options().write(true).open(&path)) {
                There::Yes(file) => file,
                // Removed by its holder between the listing and now.
                There::No => continue,
                There::NotKnown(e) => {
                    return Err(format!(
                        "{}: whether its holder still waits is not known: {e}. Next: look at this file; when no `{}` runs here, delete it",
                        path.display(),
                        self.line.command()
                    ));
                }
            };
            match HeldLock::try_lock(file, Mode::Exclusive) {
                Ok(Some(_held)) => {
                    // Nobody holds it: its holder ended. We hold the lock now, so no one else acts on this file.
                    crate::look::done_with(&path);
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
            crate::look::done_with(&self.path);
        }
    }
}

/// What the probe sees at one look.
#[derive(Debug, Default)]
pub struct View {
    /// Unfinished runs that go first, as text.
    pub first_runs: Vec<String>,
    /// Unfinished runs of this line on the server, but not the ones that this trial replaces: `(id, text)`.
    pub running: Vec<(u64, String)>,
    /// Live tickets other than this one's.
    pub others: Vec<Seen>,
}

/// What the look decides.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The turn is given.
    Go,
    /// Not yet: the place among those that wait (1 is next), how many wait, and what holds it up.
    Wait {
        /// Its place, 1 first.
        place: usize,
        /// How many wait, this one included.
        of: usize,
        /// What it waits behind, in the order of the rules.
        behind: Vec<String>,
    },
}

/// The pure decision for a ticket of arrival `seq`.
pub fn decide(line: Line, view: &View, seq: u64) -> Verdict {
    let one = line.one();
    let ahead: Vec<&Seen> = view.others.iter().filter(|s| !s.admitted && s.seq < seq).collect();
    let waiting = view.others.iter().filter(|s| !s.admitted).count() + 1;
    let admitted: Vec<&Seen> = view.others.iter().filter(|s| s.admitted).collect();
    let mut behind = Vec::new();
    for r in &view.first_runs {
        behind.push(format!("{r} goes first"));
    }
    for s in &ahead {
        behind.push(format!("{one} {} is ahead in the queue", s.describe()));
    }
    let running = view.running.len() + admitted.len();
    if running >= line.cap() {
        let mut who: Vec<String> = view.running.iter().map(|(_, t)| t.clone()).collect();
        who.extend(admitted.iter().map(|s| format!("{one} {} being sent", s.describe())));
        behind.push(format!("{running} {one}s run (at most {} at once): {}", line.cap(), who.join(", ")));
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
    /// The workflow and the ref of the trial that waits. The server cancels an older run of both as soon as this one is dispatched (the
    /// workflow's `concurrency`), so that run holds no place against it: a repaired trial would else wait behind its own red run.
    replaces: (&'a str, &'a str),
    notes: Vec<String>,
    said: String,
    /// The single runs whose title names no system, and whether their jobs are on Linux. A job never moves to another system.
    on_linux: BTreeMap<u64, bool>,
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

impl TurnProbe<'_, '_> {
    /// The runs that hold this one, whatever its place in the line is.
    fn first_runs(&mut self, runs: &[RunInfo]) -> Result<Vec<String>, String> {
        let first = runs.iter().filter(|r| goes_first(r));
        if self.queue.line == Line::Trials {
            return Ok(first.map(run_text).collect());
        }
        let mut out = Vec::new();
        // per-item: the jobs of a run have no bulk question; at most a landing and a run of rule 54 go at once
        for r in first {
            let jobs = self.client.run_jobs(r.id).map_err(|e| format!("the jobs of run {}: {e}", r.id))?;
            let why = match jobs {
                Some(jobs) => still_needs(super::role::of_run(r), &jobs),
                None => Some("has no list of jobs on the server".into()),
            };
            out.extend(why.map(|why| format!("{}, which {why},", run_text(r))));
        }
        Ok(out)
    }

    /// The unfinished runs that take a place of this line.
    fn running(&mut self, runs: &[RunInfo]) -> Result<Vec<(u64, String)>, String> {
        let mut out = Vec::new();
        for r in runs {
            let known = self.queue.line.holds_a_place(r).or_else(|| self.on_linux.get(&r.id).copied());
            let holds = match known {
                Some(holds) => holds,
                // per-item: the jobs of a run have no bulk question; each run without a system in its title is asked about once
                None => match self.client.run_jobs(r.id).map_err(|e| format!("the jobs of run {}: {e}", r.id))? {
                    Some(jobs) if !jobs.is_empty() => *self.on_linux.entry(r.id).or_insert(is_on_linux(&jobs)),
                    // Sent a moment ago, or its jobs aren't listed: it may be one for Linux.
                    _ => true,
                },
            };
            if holds && !self.is_replaced(r) {
                out.push((r.id, run_text(r)));
            }
        }
        Ok(out)
    }

    fn is_replaced(&self, r: &RunInfo) -> bool {
        // Two single runs of one branch stand side by side.
        if self.queue.line == Line::SingleRuns {
            return false;
        }
        let branch = |git_ref: &str| git_ref.strip_prefix("refs/heads/").unwrap_or(git_ref).to_string();
        r.event == "workflow_dispatch" && r.workflow() == self.replaces.0 && branch(r.git_ref()) == branch(self.replaces.1)
    }
}

impl Probe for TurnProbe<'_, '_> {
    fn policy(&self) -> crate::wait::Policy {
        match self.queue.line {
            Line::Trials => crate::wait::Policy::count(),
            Line::SingleRuns => crate::wait::Policy::server(),
        }
    }
    fn describe(&self) -> String {
        match self.queue.line {
            Line::Trials => "its turn in the trial queue (no --max counts here; it counts from the dispatch)".into(),
            Line::SingleRuns => "a place on the Linux machine (landings first, then in the order of arrival)".into(),
        }
    }

    fn poll(&mut self) -> Result<Poll, String> {
        let runs = unfinished_runs(self.client)?;
        let scan = self.queue.scan(&self.ticket.path)?;
        for gone in &scan.taken_over {
            self.notes
                .push(format!("queue: took over the turn of {} (its holder ended)", gone.describe()));
        }
        let line = self.queue.line;
        let view = View {
            first_runs: self.first_runs(&runs)?,
            running: self.running(&runs)?,
            others: scan.live,
        };
        Ok(match decide(line, &view, self.ticket.seen.seq) {
            Verdict::Go => {
                self.ticket.admit()?;
                Poll::Done(format!(
                    "admitted ({} {}(s) run, {} wait)",
                    view.running.len(),
                    line.one(),
                    view.others.iter().filter(|s| !s.admitted).count()
                ))
            }
            Verdict::Wait { place, of, behind } => {
                let said = format!("place {place} of {of}; waits behind: {}", behind.join("; "));
                if said != self.said {
                    self.notes.push(format!("queue: {said}"));
                    self.said.clone_from(&said);
                }
                Poll::Pending(said)
            }
        })
    }

    fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    fn next_step(&self) -> String {
        next_step(self.queue.line).into()
    }
}

fn next_step(line: Line) -> &'static str {
    match line {
        Line::Trials => {
            "The queue moves when a trial or a landing run finishes: wait for those (`./dev wait --ci-run <id> --to-end --max <duration>`), then dispatch again"
        }
        Line::SingleRuns => {
            "Start it again with a longer --max; a place gets free when a single test run ends, or when all Linux jobs of the landing have theirs"
        }
    }
}

/// Waits for the turn of `ticket`: `Ok(Ok(waited))` once it is admitted; `Ok(Err(ended))` when the wait ended without a turn (the
/// backstop `limit`, or Gitea down for all of it), the `::error::` already logged; `Err` when the run list or the folder could not be read.
/// `limit` is the last moment on `clock`: for a trial a backstop (ER-32), never `--max`, which counts from the admission; for a single test
/// run its `--max`. `run` is its workflow and its ref.
#[allow(clippy::too_many_arguments)]
pub fn wait_turn(
    http: &mut dyn Http,
    target: &Target<'_>,
    queue: &Queue,
    ticket: &mut Ticket,
    run: (&str, &str),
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
        replaces: run,
        notes: Vec::new(),
        said: String::new(),
        on_linux: BTreeMap::new(),
    };
    match wait_held(&mut probe, health, clock, limit, interval, log) {
        Outcome::Done { .. } => Ok(Ok(clock.elapsed() - before)),
        Outcome::TimedOut { last, max } => {
            let line = queue.line;
            let limit = match line {
                Line::Trials => "the backstop of a wait, not --max",
                Line::SingleRuns => "--max",
            };
            paddock_cli::note(
                log,
                &format!(
                    "::error::dispatch: the {} queue gave no turn within {} ({limit}): {last}. Next: {}.",
                    line.one(),
                    fmt_duration(max),
                    next_step(line)
                ),
            );
            Ok(Err(Dispatched::StillBusy { last }))
        }
        Outcome::Broken { error, .. } => Err(format!("the run list or the queue folder could not be read: {error}")),
        Outcome::Failed { detail, .. } | Outcome::Told { detail, .. } => Err(detail),
    }
}

/// What a command asks and waits with while it takes its turn.
pub struct Asks<'a, 'h, 'r> {
    /// The questions to the server.
    pub http: &'a mut dyn Http,
    /// The server, the repository and the token.
    pub target: &'a Target<'a>,
    /// The command's clock.
    pub clock: &'a mut dyn Clock,
    /// The last moment of the wait on that clock.
    pub limit: Duration,
    /// How often to look.
    pub interval: Duration,
    /// Where it says what it waits for.
    pub log: &'a mut dyn Write,
    /// The services that hold the wait while they are down.
    pub health: Option<&'h mut Health<'r>>,
}

/// Takes the turn of a run (its workflow and its ref) in `queue`: joins as `label`, waits (and says its place and what it waits behind), and
/// gives the admitted ticket. The place is held until the ticket is dropped.
///
/// # Errors
/// No turn came in time, or the queue's folder or the server could not be read.
pub fn take_turn(queue: &Queue, label: &str, run: (&str, &str), asks: Asks<'_, '_, '_>) -> Result<Ticket, CliError> {
    let hint = "Set PADDOCK_CI_QUEUE_ROOT, or check `./dev places`.";
    let me = ProcessId::of(std::process::id())
        .ok_or_else(|| CliError::failure("this process's start time cannot be read, so it cannot hold a place in the queue."))?;
    let seq = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_micros() as u64);
    let mut ticket = queue.join(label, seq, me).map_err(|e| CliError::failure(e).with_hint(hint))?;
    let log = asks.log;
    match wait_turn(
        asks.http,
        asks.target,
        queue,
        &mut ticket,
        run,
        asks.clock,
        asks.limit,
        asks.interval,
        log,
        asks.health,
    ) {
        Ok(Ok(waited)) => {
            paddock_cli::note(log, &format!("dispatch: {label} has its turn after {}", fmt_duration(waited)));
            Ok(ticket)
        }
        Ok(Err(Dispatched::StillBusy { last } | Dispatched::ServiceDown { last })) => {
            Err(CliError::failure(format!("not dispatched: {last}.")).with_hint(format!("{}.", next_step(queue.line))))
        }
        Ok(Err(Dispatched::Yes { .. })) => unreachable!("wait_turn never sends"),
        Err(e) => {
            paddock_cli::note(log, &format!("::error::dispatch: {e}"));
            Err(CliError::failure(format!("not dispatched: {e}."))
                .with_hint("Check the workflow name, GITEA_TOKEN's scope and the network."))
        }
    }
}

/// The longest the wait for a turn runs, whatever `--max` says (ER-32): the longest queue seen on this machine, 13 steps, times the slowest
/// healthy one, 1,122 s, doubled (docs/benchmarks.md, "Pre-push heavy queue progress gaps"). `--max` counts from the admission, never here.
pub const TURN_BACKSTOP: Duration = Duration::from_secs(2 * 13 * 1122);

/// [`TURN_BACKSTOP`].
pub fn turn_limit(_max: Duration) -> Duration {
    TURN_BACKSTOP
}

#[cfg(test)]
mod tests;
