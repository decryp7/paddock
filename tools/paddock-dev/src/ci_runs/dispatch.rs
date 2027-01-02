// ci-runs-reader: ci dispatch: lists unfinished runs on a shared runner class to log them before dispatching; no verdict
//! `ci dispatch <workflow> --ref <ref>`: start a workflow, at once, whatever else is running.
//!
//! Each runner queues its own jobs by its own capacity (build decision 783 removed the runner-busy guard of user decision
//! 2026-11-15, D-1, and with it the `runner-wait` action): dispatch waits for no run on a runner class. For visibility it logs, before
//! it sends, which other unfinished runs were in flight on a single-machine class (macOS, Windows) the workflow uses, so a slow
//! start can be read from the dispatch log ([`in_flight`]); a run list that cannot be read is a warning and the dispatch goes on.
//!
//! A class is read from the jobs' `runs-on` labels (a matrix expression stands for the job's matrix values), following job-level
//! `uses: ./.gitea/workflows/<file>` calls; other text of the file (steps, `runner.os` tests) does not count. The token is read
//! from `GITEA_TOKEN`, travels in a header only and is printed nowhere.
//!
//! **Trials yield to landings** (2026-11-27, the "landings first" rule): a dispatch that is not a landing's (a trial, a member, a manual run,
//! a `run-test` stress run) first waits while a landing is coming, bounded by `--max`, in two ways:
//! - **a landing on this machine, from its first second** ([`crate::land_hold`]): `./dev land` holds a kernel lock for the whole landing,
//!   and the dispatch probes it without blocking. A landing's own CI run exists only after its local checks and its push, and the run
//!   list cannot show what has not been sent (2026-12-22: a stress run was dispatched at 22:52, during a landing's local check, and its
//!   own run came at 22:53). A lock that cannot be read counts as a landing (fail closed). The wait is logged as
//!   `behind landing <branches> (local)`.
//! - **a run that goes first** (a landing's, a rule 54 throwaway) queued or running on the server ([`LandingFirstProbe`]): one of the same
//!   workflow (trial 9247 took all six Linux slots of d-gtr9 while train run 9248 queued), or of ANY workflow that uses a single-machine
//!   runner class (macOS, Windows) this workflow uses too (two stress runs held one machine for 35 minutes while a landing's jobs
//!   queued, 2026-12-22). A workflow file of such a run that cannot be read holds the dispatch too (fail closed, logged).
//!
//! A landing has no job on Windows ([`taken_by_a_landing`]), so neither its lock nor its run holds a dispatch for Windows only; a rule 54
//! run does, because its workflow has such jobs.
//!
//! The classes are the ones [`classes_of`] reads, the same reader that [`log_in_flight`] uses (one reader, ER-22), narrowed by the
//! request's `os` input only for a job whose `runs-on` or matrix reads `inputs.os` ([`classes_for`]); they are computed once in [`run`].
//!
//! **Single test runs on Linux** have a limit and a line of their own before this wait ([`super::dispatch_queue::Line::SingleRuns`], roadmap 2163):
//! the classes above say nothing of Linux.
//!
//! **What this does not do:** a run that is already on the runner is not stopped, and a dispatch that was sent before the landing began
//! keeps its place; the guard keeps later dispatches off the runner while a landing is coming or running. A landing never waits for a
//! trial or a stress run. The wait covers the whole landing, its local checks and its CI run, up to `--max`, and is logged with the
//! first and the last run it waited behind and for how long.

use super::client::{Client, RunInfo, RunnerInfo};
use crate::health::{Health, Ready, wait_held};
use crate::http::Http;
use crate::land_hold::Landing;
use crate::wait::{Clock, MAX_LIMIT, MIN_INTERVAL, Outcome, Poll, Probe, SystemClock, Until, fmt_duration, parse_duration, wait_for};
use paddock_ci_config::jobs::{MatrixValues, runner_jobs, triggers};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::Write;
use std::time::Duration;

/// A runner class with a single machine behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RunnerClass {
    /// The Mac runner.
    Macos,
    /// The Windows runner.
    Windows,
}

impl RunnerClass {
    fn name(self) -> &'static str {
        match self {
            RunnerClass::Macos => "macOS",
            RunnerClass::Windows => "Windows",
        }
    }
}

/// Why a runner class of a dispatch may have nobody to run its jobs.
enum Nobody {
    /// The server calls every runner of the class offline; their names.
    Offline(String),
    /// No runner of the class is known to be there, and why that is not "offline".
    NotKnown(String),
}

/// Each runner class of `wanted` of which no runner is known to be there. `Err` says why the list of the runners cannot be read.
fn nobody_for(http: &mut dyn Http, target: &Target<'_>, wanted: &BTreeSet<RunnerClass>) -> Result<Vec<(RunnerClass, Nobody)>, String> {
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let runners = Client::new(http, target.server, target.repo, target.token).runners()?;
    let runners = runners.ok_or("the server does not list its runners")?;
    let missing = wanted.iter().filter_map(|class| {
        let key = match class {
            RunnerClass::Macos => "macos",
            RunnerClass::Windows => "windows",
        };
        let of: Vec<&RunnerInfo> = runners
            .iter()
            .filter(|r| r.labels.iter().any(|l| l.to_ascii_lowercase().contains(key)))
            .collect();
        let names = |of: &[&RunnerInfo]| of.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ");
        let silent: Vec<&RunnerInfo> = of.iter().copied().filter(|r| r.status.is_empty()).collect();
        let nobody = if of.is_empty() {
            Nobody::NotKnown(format!("the server lists no {} runner", class.name()))
        } else if of.iter().all(|r| r.offline()) {
            Nobody::Offline(names(&of))
        } else if of.iter().all(|r| r.offline() || r.status.is_empty()) {
            Nobody::NotKnown(format!("the server gives no state for {}", names(&silent)))
        } else {
            return None;
        };
        Some((*class, nobody))
    });
    Ok(missing.collect())
}

/// Reads a workflow file of the repository by its file name (`dyno.yml`); `None` when it is not there.
pub type ReadWorkflow<'a> = &'a dyn Fn(&str) -> Option<String>;

/// The single-machine classes `workflow` can run on, including the workflows it calls. They come from each job's `runs-on`
/// labels as the ADR 0123 job model reads them (a `${{ matrix.x }}` label stands for every value of the job's matrix; a planned
/// matrix, written by the planner or a caller at run time, stands for every runner the planner can emit, [`crate::plan_ci::OS_LEGS`]: fail closed) and
/// never from other text of the file: a step that mentions macOS does not make a Linux job a Mac job. `Err` when the file cannot
/// be read or the model cannot read it.
pub fn classes_of(workflow: &str, read: ReadWorkflow<'_>) -> Result<BTreeSet<RunnerClass>, String> {
    classes_for(workflow, read, None)
}

/// [`classes_of`] for a dispatch that sends `os`: a job whose `runs-on` or matrix reads the workflow input `os` (the job model's
/// [`RunnerJob::inputs_read`], whole names: `inputs.os_full` is another input) takes the class of the value sent; every other job keeps
/// the classes of its labels. With no `os`, nothing is narrowed (fail closed).
pub fn classes_for(workflow: &str, read: ReadWorkflow<'_>, os: Option<&str>) -> Result<BTreeSet<RunnerClass>, String> {
    let mut classes = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut todo = vec![workflow.to_string()];
    while let Some(name) = todo.pop() {
        if !seen.insert(name.clone()) || seen.len() > 20 {
            continue;
        }
        let Some(text) = read(&name) else {
            if name == workflow {
                return Err(format!("workflow file .gitea/workflows/{workflow} is not in this checkout"));
            }
            continue;
        };
        let jobs = runner_jobs(&text).map_err(|problems| {
            let why: Vec<String> = problems.iter().map(|p| p.message.clone()).collect();
            format!("workflow file {name} is not read by the CI job model: {}", why.join("; "))
        })?;
        for job in jobs {
            if let Some(called) = job.uses.as_deref().and_then(called_workflow) {
                todo.push(called);
            }
            // Only the workflow that was dispatched reads its own inputs; a called workflow gets its inputs from the caller's `with:`.
            if let (Some(os), true, true) = (os, name == workflow, job.inputs_read.iter().any(|i| i == "os")) {
                classify_all(std::slice::from_ref(&os.to_string()), &mut classes);
                continue;
            }
            for label in &job.runs_on {
                if !label.contains("${{") {
                    classify_all(std::slice::from_ref(label), &mut classes);
                    continue;
                }
                match &job.matrix {
                    MatrixValues::None => {}
                    MatrixValues::Literal(values) => classify_all(values, &mut classes),
                    MatrixValues::Dynamic => classify_all(&crate::plan_ci::os_legs(), &mut classes),
                }
            }
        }
    }
    Ok(classes)
}

fn classify_all(labels: &[String], classes: &mut BTreeSet<RunnerClass>) {
    classes.extend(labels.iter().filter_map(|l| class_of(l)));
}

/// The kind of runner that a job asks for with `label`; `None` for a Linux one, or for a word that names no system.
pub fn class_of(label: &str) -> Option<RunnerClass> {
    let l = label.to_ascii_lowercase();
    if l.contains("macos") {
        Some(RunnerClass::Macos)
    } else {
        l.contains("windows").then_some(RunnerClass::Windows)
    }
}

/// The local workflow a job's `uses: ./.gitea/workflows/<file>` calls.
fn called_workflow(uses: &str) -> Option<String> {
    let rest = uses.trim().strip_prefix("./.gitea/workflows/")?;
    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        .collect();
    (!name.is_empty()).then_some(name)
}

/// How many pages of 50 runs are read at most for the unfinished ones (the newest first).
const BUSY_PAGES: u32 = 4;

/// The unfinished runs, newest first: pages until a short page, a page whose newest run is older than a day (a run the
/// server never finished is not taken as busy for longer, as in schedule-skip), or [`BUSY_PAGES`].
pub(super) fn unfinished_runs(client: &mut Client<'_>) -> Result<Vec<RunInfo>, String> {
    let now_ms = super::time::now_secs() as f64 * 1000.0;
    let mut out = Vec::new();
    for page in 1..=BUSY_PAGES {
        let p = client.runs_page(page)?;
        let n = p.runs.len();
        let old = p
            .runs
            .first()
            .and_then(|r| super::time::ts(&r.created_at))
            .is_some_and(|c| now_ms - c > super::schedule_skip::STALE_MS);
        out.extend(p.runs.into_iter().filter(|r| !r.finished()));
        if n < 50 || old {
            break;
        }
    }
    Ok(out)
}

/// Those of `classes` that a landing has jobs on, as the planner says it ([`crate::plan_ci::Systems`]).
fn taken_by_a_landing(classes: &BTreeSet<RunnerClass>) -> BTreeSet<RunnerClass> {
    let systems = crate::plan_ci::Systems::WithoutWindows;
    let taken = crate::plan_ci::OS_LEGS.iter().filter(|os| systems.has(os));
    let taken: BTreeSet<RunnerClass> = taken.filter_map(|os| class_of(os)).collect();
    classes.intersection(&taken).copied().collect()
}

/// Waits while a landing run of the same workflow is queued or running: a trial, a member or a manual run yields to the landing
/// (2026-11-27, the "landings first" rule: trial 9247 held d-gtr9's six slots and two of the Windows runner's three while train run 9248
/// queued, 117 s or more on its critical path). Only a dispatch that is no landing's asks; a landing never waits for a trial.
struct LandingFirstProbe<'a, 'b> {
    client: &'a mut Client<'b>,
    workflow: String,
    /// The single-machine classes this dispatch uses ([`request_classes`]); a run that goes first on one of them holds it too.
    wanted: BTreeSet<RunnerClass>,
    read: ReadWorkflow<'a>,
    /// Whether a landing on this machine is coming ([`crate::land_hold`]).
    local: &'a LocalLanding,
    /// The time now, for [`super::forgotten`].
    now: fn() -> i64,
    /// The first and the last thing the dispatch waited behind (for the wait's log line).
    behind: Option<String>,
    behind_last: Option<String>,
}

impl LandingFirstProbe<'_, '_> {
    /// Whether `r`, a run that goes first, holds this dispatch, and why when its workflow could not be read: the same workflow, or a
    /// workflow that shares a single-machine class. A workflow file that cannot be classified holds it too (ER-33: fail closed; the
    /// line says so).
    fn holds(&self, r: &RunInfo) -> Option<String> {
        if !goes_first(r) {
            return None;
        }
        if r.workflow() == self.workflow {
            return Some(String::new());
        }
        match classes_of(r.workflow(), self.read) {
            Ok(theirs) => {
                let theirs = match super::role::of_run(r) {
                    super::role::Role::Landing => taken_by_a_landing(&theirs),
                    _ => theirs,
                };
                (!theirs.is_disjoint(&self.wanted)).then(String::new)
            }
            Err(e) => Some(format!(
                "; its workflow could not be read ({e}), so it counts as sharing the runner"
            )),
        }
    }

    fn pending(&mut self, line: String) -> Poll {
        self.behind.get_or_insert_with(|| line.clone());
        self.behind_last = Some(line.clone());
        Poll::Pending(line)
    }
}

impl Probe for LandingFirstProbe<'_, '_> {
    fn policy(&self) -> crate::wait::Policy {
        crate::wait::Policy::count()
    }
    fn describe(&self) -> String {
        format!("the landing run of {} to finish", self.workflow)
    }
    fn poll(&mut self) -> Result<Poll, String> {
        // A dispatch that shares no single-machine class with a landing (a stress run on Linux or Windows) has nothing to take from it locally.
        if !taken_by_a_landing(&self.wanted).is_empty() {
            match self.local.look() {
                Landing::None => {}
                Landing::Running(who) => return Ok(self.pending(format!("landing {who} (local)"))),
                Landing::Unreadable(why) => {
                    return Ok(self.pending(format!("a landing (local) could not be ruled out: {why}")));
                }
            }
        }
        let runs = unfinished_runs(self.client)?;
        let held = runs.iter().find_map(|r| self.holds(r).map(|note| (r, note)));
        Ok(match held {
            None => Poll::Done(format!(
                "no landing or rule-54 run that holds {} is queued or running",
                self.workflow
            )),
            Some((r, note)) => {
                // A run that stands still holds all the same: it hasn't ended. Only the one that is waited for is asked about.
                let still = super::forgotten::told(self.client, r, (self.now)()).map_or_else(String::new, |s| format!(". {s}"));
                let line = format!(
                    "{} run {} ({}, {}) on {} goes first{note}{still}",
                    super::role::of_run(r).name(),
                    r.id,
                    r.workflow(),
                    r.status,
                    r.git_ref().strip_prefix("refs/heads/").unwrap_or(r.git_ref())
                );
                self.pending(line)
            }
        })
    }
    fn next_step(&self) -> String {
        "wait for that run (`./dev wait --ci-run <id> --to-end --max <duration>`), then dispatch again; a landing always goes first".into()
    }
    fn take_notes(&mut self) -> Vec<String> {
        Vec::new()
    }
}

/// Whether a landing is running on this machine, as the dispatch asks it ([`crate::land_hold::probe`]; tests give their own answer).
pub struct LocalLanding(Box<dyn Fn() -> Landing>);

impl LocalLanding {
    /// Asks `look` each time.
    pub fn new(look: impl Fn() -> Landing + 'static) -> LocalLanding {
        LocalLanding(Box::new(look))
    }

    /// No landing is ever running (tests, and replays that read no machine).
    pub fn none() -> LocalLanding {
        LocalLanding::new(|| Landing::None)
    }

    /// The landing lock of the repository at `root`.
    pub fn of_repo(root: std::path::PathBuf) -> LocalLanding {
        LocalLanding::new(move || crate::land_hold::probe(&root))
    }

    fn look(&self) -> Landing {
        (self.0)()
    }
}

impl std::fmt::Debug for LocalLanding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LocalLanding")
    }
}

/// What to dispatch.
#[derive(Debug)]
pub struct Request {
    /// The workflow file name, `debrief.yml`.
    pub workflow: String,
    /// The branch or tag to run it on.
    pub git_ref: String,
    /// `key=value` workflow inputs.
    pub inputs: Vec<(String, String)>,
    /// The longest to wait for a busy runner.
    pub max: Duration,
    /// How often to look.
    pub interval: Duration,
    /// The dispatch declares the run a landing (`--landing`): the dispatch token says so ([`DispatchTag::landing`]) and the run goes
    /// first. Only `./dev land` sets it.
    pub landing: bool,
    /// Asks whether a landing is running on this machine, so a dispatch that is not a landing's waits for it from the landing's first
    /// second ([`crate::land_hold`]). A landing's own dispatch and a rule 54 run go first and never ask it.
    pub local_landing: LocalLanding,
}

/// Parses `--max` and `--input k=v`.
///
/// `local` is how this dispatch asks whether a landing is running on this machine ([`LocalLanding::of_repo`] for a real one); it has no
/// default, so no caller can forget it (a stress run sent by `run-test` once never looked at the landing lock).
pub fn parse_request(
    workflow: &str,
    git_ref: &str,
    inputs: &[String],
    max: &str,
    interval: Option<&str>,
    local: LocalLanding,
) -> Result<Request, String> {
    let max = parse_duration(max)?;
    if max.is_zero() || max > MAX_LIMIT {
        return Err(format!("--max {} is out of range: use 1s to 24h.", fmt_duration(max)));
    }
    let interval = match interval {
        Some(i) => parse_duration(i)?,
        None => Duration::from_secs(15),
    }
    .max(MIN_INTERVAL);
    let inputs = inputs
        .iter()
        .map(|i| {
            i.split_once('=')
                .filter(|(k, _)| !k.is_empty())
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .ok_or_else(|| format!("--input {i:?} is not key=value"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if workflow.contains('/') || workflow.is_empty() {
        return Err("the workflow is a file name in .gitea/workflows, like debrief.yml".into());
    }
    Ok(Request {
        workflow: workflow.to_string(),
        git_ref: git_ref.to_string(),
        inputs,
        max,
        interval,
        landing: false,
        local_landing: local,
    })
}

/// How a dispatch ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Dispatched {
    /// Dispatched after waiting `waited` (zero when the runner was free at once). It is never sent again.
    Yes {
        /// How long the runner was busy.
        waited: Duration,
        /// Why it is not known whether the server took it: its answer got lost. Its run is looked for by its token.
        doubt: Option<String>,
    },
    /// Something went first until `--max`, or too little of it was left; nothing was dispatched.
    StillBusy {
        /// The run that held it at the end.
        last: String,
    },
    /// Gitea stayed down for `--max` ([`crate::health`]); nothing was dispatched.
    ServiceDown {
        /// What was down at the end, with the cause.
        last: String,
    },
}

/// The Gitea repository and the token to ask it with.
#[derive(Clone, Copy)]
pub struct Target<'a> {
    /// `https://dev.decryptology.net`.
    pub server: &'a str,
    /// `decryp7/paddock`.
    pub repo: &'a str,
    /// The API token; sent in a header only.
    pub token: &'a str,
}

/// What must be left of `--max` for a dispatch to be sent: with less its run may start and nobody finds it.
// clock: matter — the command's own `--max` is a promise to whoever waits for it
const TO_SEND_AND_FIND: Duration = Duration::from_secs(60);

/// The `--max` of a command that dispatches, asked by each of them when it starts. One that leaves no time to send anything is refused before anything is asked.
pub fn max_of(text: &str) -> Result<Duration, String> {
    let max = parse_duration(text)?;
    if max <= TO_SEND_AND_FIND || max > MAX_LIMIT {
        return Err(format!(
            "--max {} is out of range: use more than {}, up to 24h.",
            fmt_duration(max),
            fmt_duration(TO_SEND_AND_FIND)
        ));
    }
    Ok(max)
}

/// Dispatches after yielding to a landing; it never waits for another run on a runner class. Errors are texts for `::error::`.
pub fn run(
    http: &mut dyn Http,
    target: &Target<'_>,
    req: &Request,
    read: ReadWorkflow<'_>,
    clock: &mut dyn Clock,
    log: &mut dyn Write,
    mut health: Option<&mut Health<'_>>,
) -> Result<Dispatched, String> {
    let wanted = request_classes(req, read)?;
    let mut waited = Duration::ZERO;
    // Hold while Gitea is down: before anything is read or sent, and again inside each wait below. The hold shares the
    // clock, so it counts against the same `--max`.
    if health.is_some() {
        let held = wait_held(
            &mut Ready("the CI server to answer"),
            health.as_deref_mut(),
            clock,
            req.max,
            req.interval,
            log,
        );
        match held {
            Outcome::TimedOut { .. } => return Ok(service_down(&req.workflow, health.as_deref(), req.max, log)),
            // An address that can never work (a wrong --server): no hold will help.
            Outcome::Failed { detail, .. } => return Err(detail),
            _ => {}
        }
    }
    let not_known = |why: &str| {
        format!(
            "::warning::dispatch: whether a runner for {} is offline is not known: {why}. The dispatch goes on.",
            req.workflow
        )
    };
    let missing = nobody_for(http, target, &wanted).unwrap_or_else(|why| {
        paddock_cli::note(log, &not_known(&why));
        Vec::new()
    });
    // The user's decision of 1 January 2027 (roadmap 2036): warn and go on.
    for (class, nobody) in missing {
        let line = match nobody {
            Nobody::NotKnown(why) => not_known(&why),
            Nobody::Offline(runners) => format!(
                "::warning::dispatch: {}: every {} runner is offline ({runners}). The dispatch goes on, and the jobs wait, at most until the longest time is over. Next step: bring the runner back (the machine, or Gitea's Actions settings).",
                req.workflow,
                class.name()
            ),
        };
        paddock_cli::note(log, &line);
    }
    if !super::role::of_dispatch(&req.git_ref, req.landing).goes_first() {
        match yield_to_landings(http, target, req, &Classified { classes: &wanted, read }, clock, log, health)? {
            Ok(yielded) => waited = yielded,
            Err(ended) => return Ok(ended),
        }
    }
    log_in_flight(http, target, &req.workflow, &wanted, read, log);
    // Asked last: nothing between this and the send takes long.
    let left = req.max.saturating_sub(clock.elapsed());
    if left < TO_SEND_AND_FIND {
        let last = format!(
            "too little of --max {} is left to send {} and to find its run ({})",
            crate::wait::fmt_duration(req.max),
            req.workflow,
            crate::wait::fmt_duration(left)
        );
        paddock_cli::note(log, &format!("dispatch: not sent: {last}"));
        return Ok(Dispatched::StillBusy { last });
    }
    send(http, target, req, waited, log)
}

/// The other unfinished runs whose workflow file uses a single-machine class that `wanted` names, as `<id> (<workflow>, <status>) on
/// <classes>`, newest first; one whose workflow file cannot be classified (it is not in this checkout) is listed with the reason. `Err`: the run list
/// could not be read.
pub fn in_flight(client: &mut Client<'_>, wanted: &BTreeSet<RunnerClass>, read: ReadWorkflow<'_>) -> Result<Vec<String>, String> {
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    Ok(unfinished_runs(client)?
        .iter()
        .filter_map(|run| {
            let theirs = match classes_of(run.workflow(), read) {
                Ok(theirs) => theirs,
                Err(why) => {
                    return Some(format!(
                        "{} ({}, {}; on which runner is not known: {why})",
                        run.id,
                        run.workflow(),
                        run.status
                    ));
                }
            };
            let shared: Vec<&str> = theirs.intersection(wanted).map(|c| c.name()).collect();
            (!shared.is_empty()).then(|| format!("{} ({}, {}) on {}", run.id, run.workflow(), run.status, shared.join(" and ")))
        })
        .collect())
}

/// Logs the runs in flight on the workflow's runner classes ([`in_flight`]) and that the dispatch does not wait for them (decision 783).
fn log_in_flight(
    http: &mut dyn Http,
    target: &Target<'_>,
    workflow: &str,
    wanted: &BTreeSet<RunnerClass>,
    read: ReadWorkflow<'_>,
    log: &mut dyn Write,
) {
    if wanted.is_empty() {
        paddock_cli::note(log, &format!("dispatch: {workflow} uses no single-machine runner (Linux only)"));
        return;
    }
    let classes = wanted.iter().map(|c| c.name()).collect::<Vec<_>>().join(" and ");
    let mut client = Client::new(http, target.server, target.repo, target.token);
    match in_flight(&mut client, wanted, read) {
        Ok(runs) if runs.is_empty() => {
            paddock_cli::note(log, &format!("dispatch: {workflow}: no other run is in flight on {classes}"));
        }
        Ok(runs) => {
            paddock_cli::note(
                log,
                &format!(
                    "dispatch: {workflow}: {} other run(s) in flight on {classes}: {}; not waiting, the runner queues its own jobs",
                    runs.len(),
                    runs.join(", ")
                ),
            );
        }
        Err(e) => {
            paddock_cli::note(
                log,
                &format!(
                    "::warning::dispatch: {workflow}: the runs in flight on {classes} could not be read ({e}); dispatching without the list"
                ),
            );
        }
    }
}

/// Waits while a landing run of `req.workflow` is queued or running ([`LandingFirstProbe`]). `Ok(Ok(waited))`: none is left, after
/// `waited`; `Ok(Err(ended))`: the dispatch ends without sending (a landing held it for `--max`, or Gitea was down), the `::error::`
/// already logged; `Err`: the run list could not be read. `./dev ci dispatch --trial` asks this before it pushes the trial ref, so a
/// trial that never gets its turn leaves nothing on origin; [`run`] asks again right before it sends (a landing may have come since).
pub fn yield_to_landings(
    http: &mut dyn Http,
    target: &Target<'_>,
    req: &Request,
    seen: &Classified<'_>,
    clock: &mut dyn Clock,
    log: &mut dyn Write,
    mut health: Option<&mut Health<'_>>,
) -> Result<Result<Duration, Dispatched>, String> {
    let (wanted, read) = (seen.classes, seen.read);
    let before = clock.elapsed();
    let mut client = Client::new(http, target.server, target.repo, target.token);
    let mut probe = LandingFirstProbe {
        client: &mut client,
        workflow: req.workflow.clone(),
        wanted: wanted.clone(),
        read,
        local: &req.local_landing,
        now: super::forgotten::now,
        behind: None,
        behind_last: None,
    };
    match wait_held(&mut probe, health.as_deref_mut(), clock, req.max, req.interval, log) {
        // The wait's own time (the clock also counts a health hold before it); a class wait later reports the clock's total.
        Outcome::Done { .. } => {
            let waited = clock.elapsed() - before;
            if let Some(who) = &probe.behind {
                let last = probe.behind_last.as_deref().filter(|l| l != who);
                paddock_cli::note(
                    log,
                    &format!(
                        "dispatch: {} waited {} behind {who}{}",
                        req.workflow,
                        fmt_duration(waited),
                        last.map(|l| format!(", last behind {l}")).unwrap_or_default()
                    ),
                );
            }
            Ok(Ok(waited))
        }
        Outcome::TimedOut { .. } if health.as_deref().is_some_and(|h| !h.down_now().is_empty()) => {
            Ok(Err(service_down(&req.workflow, health.as_deref(), req.max, log)))
        }
        Outcome::TimedOut { last, max } => {
            paddock_cli::note(
                log,
                &format!(
                    "::error::dispatch: not dispatching {} on {}: {last} after {} (--max). Next: {}.",
                    req.workflow,
                    req.git_ref,
                    fmt_duration(max),
                    probe.next_step()
                ),
            );
            Ok(Err(Dispatched::StillBusy { last }))
        }
        Outcome::Broken { error, .. } => Err(format!("the run list could not be read: {error}")),
        Outcome::Failed { detail, .. } | Outcome::Told { detail, .. } => Err(detail),
    }
}

/// The classes of one dispatch with the reader that found them (the guard classifies the other runs' workflows with the same reader).
pub struct Classified<'a> {
    /// [`request_classes`] of the dispatch.
    pub classes: &'a BTreeSet<RunnerClass>,
    /// Reads a workflow file of the checkout.
    pub read: ReadWorkflow<'a>,
}

/// The single-machine classes of one dispatch, read once: the workflow's ([`classes_of`]), narrowed by the request's `os` input for a job
/// that reads `inputs.os` ([`classes_for`]), so a Linux stress run shares no class with a landing. Used by the guard, the offline check and
/// the in-flight log alike.
///
/// # Errors
/// The workflow can't be read, or an input has a value that it doesn't offer ([`choices_offered`]): then nothing is sent.
pub fn request_classes(req: &Request, read: ReadWorkflow<'_>) -> Result<BTreeSet<RunnerClass>, String> {
    choices_offered(req, read)?;
    let os = req.inputs.iter().find(|(k, _)| k == "os").map(|(_, v)| v.as_str());
    classes_for(&req.workflow, read, os)
}

/// Refuses a value that a `choice` input of the workflow doesn't list, letter for letter. The expressions of a workflow compare without regard to
/// case and its scripts don't, so `os=macOS` chose the Mac's runner and got past what its script asks of `macos`.
fn choices_offered(req: &Request, read: ReadWorkflow<'_>) -> Result<(), String> {
    let Some(text) = read(&req.workflow) else { return Ok(()) }; // [`classes_for`] says that it is missing.
    let docs = yaml_rust2::YamlLoader::load_from_str(&text).map_err(|e| format!("workflow file {} is not YAML: {e}", req.workflow))?;
    for (name, value) in &req.inputs {
        let declared = docs.iter().map(|d| &d["on"]["workflow_dispatch"]["inputs"][name.as_str()]);
        for input in declared.filter(|i| i["type"].as_str() == Some("choice")) {
            let options: Vec<&str> = input["options"].as_vec().into_iter().flatten().filter_map(|o| o.as_str()).collect();
            if !options.contains(&value.as_str()) {
                return Err(format!(
                    "{} takes one of {} for the input {name}, written exactly so, and got {value:?}",
                    req.workflow,
                    options.join(", ")
                ));
            }
        }
    }
    Ok(())
}

/// The `::error::` of a dispatch that held for `--max` while a service was down, and its outcome.
fn service_down(workflow: &str, health: Option<&Health<'_>>, max: Duration, log: &mut dyn Write) -> Dispatched {
    let last = health.map(|h| h.down_now().join("; ")).unwrap_or_default();
    let next = health.and_then(Health::next_step).unwrap_or_else(|| "run the command again".into());
    paddock_cli::note(
        log,
        &format!(
            "::error::dispatch: not dispatching {workflow}: {last} for the whole --max ({}). Next: {next}.",
            fmt_duration(max)
        ),
    );
    Dispatched::ServiceDown { last }
}

/// Sends the dispatch.
fn send(http: &mut dyn Http, target: &Target<'_>, req: &Request, waited: Duration, log: &mut dyn Write) -> Result<Dispatched, String> {
    let url = format!(
        "{}/api/v1/repos/{}/actions/workflows/{}/dispatches",
        target.server.trim_end_matches('/'),
        target.repo,
        req.workflow
    );
    let inputs: serde_json::Map<String, Value> = req.inputs.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
    if let Err(why) = http.post_json(&url, target.token, &json!({"ref": req.git_ref, "inputs": inputs})) {
        if crate::wait::surely_not_done(&why) {
            return Err(why);
        }
        paddock_cli::note(
            log,
            &format!(
                "::warning::dispatch: whether {} was dispatched on {} is not known: {why}",
                req.workflow, req.git_ref
            ),
        );
        return Ok(Dispatched::Yes { waited, doubt: Some(why) });
    }
    paddock_cli::note(
        log,
        &format!(
            "dispatch: dispatched {} on {} after waiting {}",
            req.workflow,
            req.git_ref,
            fmt_duration(waited)
        ),
    );
    Ok(Dispatched::Yes { waited, doubt: None })
}

/// The branch prefix of `./dev ci rule54`'s throwaway refs (`throwaway/rule54-<branch>-<tip>-<apps>`, [`super::rule54::throwaway_ref`]).
pub const RULE54_PREFIX: &str = "throwaway/rule54-";

/// Whether a run listed by the API goes first (user decision 390, [`super::role::Role::goes_first`]): a landing, or the throwaway run of a
/// rule 54 dispatch (the release gate of the reached apps, one app after another). Everything else (a builder's trial, a member, a
/// manual run) yields to it.
pub fn goes_first(r: &RunInfo) -> bool {
    super::role::of_run(r).goes_first()
}

/// The workflow input that carries a dispatch's own token (guard A6, ER-51): the workflow's `run-name` shows it as
/// `<name> [dispatch <token>]`, so the dispatcher finds the one run it made by that exact token, never "the newest run".
pub const DISPATCH_ID: &str = "dispatch_id";

/// What a dispatch asks a workflow to run, carried in its token (after the last `.`) so a reader of the run list tells a full run from
/// one that only repeats what failed, without reading logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunKind {
    /// No `base`, `since_run`, `os` or `app`: the whole plan of the ref (a landing run).
    Full,
    /// Only what failed in that run (`since_run=<run>`).
    Since(u64),
    /// A member run (`base`): narrowed, never complete.
    Member,
    /// One part only (`os`, `app`, or a `since_run` that is not a run id).
    Part,
}

impl RunKind {
    /// The kind of a dispatch from its inputs.
    pub fn of(inputs: &[(String, String)]) -> RunKind {
        let get = |k: &str| {
            inputs
                .iter()
                .find(|(key, v)| key == k && !v.trim().is_empty())
                .map(|(_, v)| v.trim())
        };
        if let Some(s) = get("since_run") {
            return s.parse().map_or(RunKind::Part, RunKind::Since);
        }
        if get("base").is_some() {
            return RunKind::Member;
        }
        if get("os").is_some() || get("app").is_some() {
            return RunKind::Part;
        }
        RunKind::Full
    }

    fn tag(&self) -> String {
        match self {
            RunKind::Full => "full".into(),
            RunKind::Since(n) => format!("since-{n}"),
            RunKind::Member => "member".into(),
            RunKind::Part => "part".into(),
        }
    }

    fn parse(s: &str) -> Option<RunKind> {
        match s {
            "full" => Some(RunKind::Full),
            "member" => Some(RunKind::Member),
            "part" => Some(RunKind::Part),
            _ => s.strip_prefix("since-")?.parse().ok().map(RunKind::Since),
        }
    }
}

/// The dispatch token a run's title carries (`ci [dispatch 1a2b3c4d5e6f7a8b.full]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchTag {
    /// The whole token, as sent in [`DISPATCH_ID`].
    pub id: String,
    /// The kind of run it asked for.
    pub kind: RunKind,
    /// Whether the dispatch declared itself a landing (`./dev ci dispatch --landing`, what `./dev land` sends): the run's role is
    /// read from this by [`super::role`], the one function that reads it.
    pub landing: bool,
}

impl DispatchTag {
    /// The tag of a run title; `None` for a run that was not dispatched through `./dev ci dispatch` (a push, a schedule, a run from
    /// before the `run-name` line, or a title that does not hold one well-formed tag).
    pub fn of_title(title: &str) -> Option<DispatchTag> {
        let start = title.find("[dispatch ")? + "[dispatch ".len();
        let rest = &title[start..];
        DispatchTag::of_id(&rest[..rest.find(']')?])
    }

    /// The tag of a `dispatch_id` (`<nonce>.<kind>` or `<nonce>.<kind>.landing`); `None` when it is not well formed.
    pub fn of_id(id: &str) -> Option<DispatchTag> {
        let mut parts = id.split('.');
        let (nonce, kind) = (parts.next()?, parts.next()?);
        let landing = match parts.next() {
            None => false,
            Some(LANDING_TAG) => true,
            Some(_) => return None,
        };
        parts.next().is_none().then_some(())?;
        (nonce.len() >= 12 && nonce.chars().all(|c| c.is_ascii_hexdigit())).then_some(())?;
        Some(DispatchTag {
            id: id.to_string(),
            kind: RunKind::parse(kind)?,
            landing,
        })
    }
}

/// The last part of a landing's dispatch token (`<nonce>.<kind>.landing`).
const LANDING_TAG: &str = "landing";

/// A new dispatch token for `kind`: 16 hex digits from the time, the process and a counter (unique per call), then the kind, then
/// `.landing` when the dispatch declares the run a landing.
pub fn new_dispatch_id(kind: &RunKind, landing: bool) -> String {
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut h = Sha256::new();
    h.update(format!(
        "{nanos}:{}:{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let hex: String = h.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!(
        "{hex}.{}{}",
        kind.tag(),
        if landing { format!(".{LANDING_TAG}") } else { String::new() }
    )
}

/// Whether `workflow` declares the [`DISPATCH_ID`] input of `workflow_dispatch` (only then is it sent: a server may refuse an
/// input the workflow does not declare).
pub fn declares_dispatch_id(workflow: &str, read: ReadWorkflow<'_>) -> bool {
    takes_input(workflow, read, DISPATCH_ID)
}

/// The text of the workflow file `name` of the checkout at `root`, for a [`ReadWorkflow`]. One that cannot be read counts as missing, and a
/// warning says why.
pub fn workflow_text(root: &std::path::Path, name: &str) -> Option<String> {
    crate::look::text(&root.join(".gitea/workflows").join(name))
}

/// Whether `workflow` declares the `workflow_dispatch` input `input`. One whose triggers cannot be read counts as taking none, and a warning
/// says why.
pub fn takes_input(workflow: &str, read: ReadWorkflow<'_>, input: &str) -> bool {
    let Some(text) = read(workflow) else { return false };
    let read = triggers(&text).map_err(|problems| problems.iter().map(|p| p.message.as_str()).collect::<Vec<_>>().join("; "));
    crate::log_text::or_warn(read, &format!("whether {workflow} takes `{input}` is not known")).is_some_and(|t| t.takes_input(input))
}

/// The inputs of a dispatch and the token it carries, if the workflow declares one.
pub type Tokened = (Vec<(String, String)>, Option<String>);

/// The inputs with a new [`DISPATCH_ID`] added when the workflow declares it (a caller's own non-empty one is kept); the token, if any.
pub fn with_dispatch_id(
    workflow: &str,
    read: ReadWorkflow<'_>,
    mut inputs: Vec<(String, String)>,
    landing: bool,
) -> Result<Tokened, String> {
    if let Some(id) = inputs
        .iter()
        .find(|(k, v)| k == DISPATCH_ID && !v.is_empty())
        .map(|(_, v)| v.clone())
    {
        // A token the caller made says what role the run has: it must say what `--landing` says, or the run is a landing the flag
        // never asked for (or the flag a role the token never carries).
        if DispatchTag::of_id(&id).is_some_and(|t| t.landing) != landing {
            return Err(format!(
                "the given dispatch_id `{id}` {} `.landing` but the dispatch {} --landing: make them agree (or drop the dispatch_id input).",
                if landing { "lacks" } else { "carries" },
                if landing { "has" } else { "has not" }
            ));
        }
        return Ok((inputs, Some(id)));
    }
    if !declares_dispatch_id(workflow, read) {
        return Ok((inputs, None));
    }
    let id = new_dispatch_id(&RunKind::of(&inputs), landing);
    inputs.retain(|(k, _)| k != DISPATCH_ID);
    inputs.push((DISPATCH_ID.into(), id.clone()));
    Ok((inputs, Some(id)))
}

/// The end of a command whose dispatch was sent, or may have been, and whose run nobody has seen. Another program (`./dev land`) knows it by
/// the exit code, and then sends nothing again.
pub fn perhaps_sent(why: &str) -> paddock_cli::CliError {
    paddock_cli::CliError::new(paddock_cli::Exit::PerhapsDone, format!("{why}."))
        .with_hint("Do not dispatch again: look for the run in Gitea's Actions list by `[dispatch <id>]` in its title.")
}

/// How often a run just dispatched is looked for at first ([`crate::wait::Policy::soon`]).
pub const FIND_INTERVAL: Duration = Duration::from_secs(1);

/// The one dispatch that a run is looked for by: the workflow and the dispatch's own token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// The workflow file.
    pub workflow: String,
    /// The [`DISPATCH_ID`] it was sent with.
    pub id: String,
    /// Why it is not known whether the dispatch was made at all: its answer got lost.
    pub doubt: Option<String>,
}

impl Token {
    /// What to say when no run shows it: `why` is what the search saw.
    pub fn lost(&self, why: &str) -> String {
        match &self.doubt {
            None => format!("the run with dispatch id {} was not found: {why}", self.id),
            Some(doubt) => format!(
                "whether it was sent is not known ({doubt}), and the run with dispatch id {} was not found: {why}",
                self.id
            ),
        }
    }
}

/// When a search for the runs of several dispatches is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Enough {
    /// All of them are found.
    All,
    /// One is found.
    One,
}

/// The runs found by their dispatch ids. `Err`: two runs show the same token.
pub type FoundRuns = std::collections::BTreeMap<String, Result<u64, String>>;

/// Looks for the runs whose titles carry exactly these tokens, among the newest dispatch runs.
struct RunFinder<'a, 'b> {
    client: &'a mut Client<'b>,
    wanted: &'a [Token],
    enough: Enough,
    found: FoundRuns,
}

impl Probe for RunFinder<'_, '_> {
    fn describe(&self) -> String {
        let names: Vec<String> = self
            .wanted
            .iter()
            .map(|t| format!("the run of {} with dispatch id {}", t.workflow, t.id))
            .collect();
        names.join(" and ")
    }
    fn poll(&mut self) -> Result<Poll, String> {
        let page = self.client.runs_page_where(1, "event=workflow_dispatch")?;
        for t in self.wanted {
            let ids: Vec<u64> = page
                .runs
                .iter()
                .filter(|r| r.workflow() == t.workflow && DispatchTag::of_title(&r.title).is_some_and(|tag| tag.id == t.id))
                .map(|r| r.id)
                .collect();
            let run = match ids.as_slice() {
                [] => continue,
                [one] => Ok(*one),
                many => Err(format!("runs {many:?} all show dispatch id {}: the token is not unique", t.id)),
            };
            self.found.insert(t.id.clone(), run);
        }
        let missing: Vec<&str> = self
            .wanted
            .iter()
            .filter(|t| !self.found.contains_key(&t.id))
            .map(|t| t.id.as_str())
            .collect();
        Ok(if missing.is_empty() || (self.enough == Enough::One && !self.found.is_empty()) {
            Poll::Done(format!("{} of {} found", self.found.len(), self.wanted.len()))
        } else {
            Poll::Pending(format!("no run shows dispatch id {} yet", missing.join(", ")))
        })
    }
    fn policy(&self) -> crate::wait::Policy {
        crate::wait::Policy::soon()
    }
    fn next_step(&self) -> String {
        let tags: Vec<String> = self.wanted.iter().map(|t| format!("`[dispatch {}]`", t.id)).collect();
        format!(
            "look in Gitea's Actions list for a run with {} in its title; do not dispatch again before",
            tags.join(" or ")
        )
    }
    fn take_notes(&mut self) -> Vec<String> {
        Vec::new()
    }
}

/// The runs that these dispatches made, found by their exact tokens (guard A6), never "the newest run". It ends when `enough` are found or
/// at `until`; a token that is missing in the answer was shown by no listed run. `Err`: the list may not be read.
///
/// The server lists a run within seconds. The runs go on whether we see them or not, so a slow server is no reason to end earlier.
pub fn find_runs(
    http: &mut dyn Http,
    target: &Target<'_>,
    wanted: &[Token],
    enough: Enough,
    clock: &mut dyn Clock,
    until: Until,
    log: &mut dyn Write,
) -> Result<FoundRuns, String> {
    let mut client = Client::new(http, target.server, target.repo, target.token);
    let mut probe = RunFinder {
        client: &mut client,
        wanted,
        enough,
        found: FoundRuns::new(),
    };
    match wait_for(&mut probe, clock, until.on_clock(), FIND_INTERVAL, log) {
        Outcome::Done { .. } | Outcome::TimedOut { .. } => Ok(probe.found),
        // What was found is not lost with the end of the search; who still misses one asks again and gets the error.
        Outcome::Broken { .. } if !probe.found.is_empty() => Ok(probe.found),
        Outcome::Broken { error, .. } => Err(format!("the run list could not be read: {error}")),
        Outcome::Failed { detail, .. } | Outcome::Told { detail, .. } => Err(detail),
    }
}

/// [`find_runs`] for one dispatch. `Err` says that it was not found, and why. When its answer got lost there may be no run, so then a few
/// minutes are enough ([`crate::wait::UNUSUAL_AFTER`]); else it is looked for until the end.
pub fn find_run(
    http: &mut dyn Http,
    target: &Target<'_>,
    token: &Token,
    clock: &mut dyn Clock,
    until: Until,
    log: &mut dyn Write,
) -> Result<u64, String> {
    let until = match token.doubt {
        None => until,
        Some(_) => until.sooner(clock, crate::wait::UNUSUAL_AFTER),
    };
    let begun = clock.elapsed();
    let mut found = find_runs(http, target, std::slice::from_ref(token), Enough::All, clock, until, log).map_err(|why| token.lost(&why))?;
    match found.remove(&token.id) {
        Some(run) => run.map_err(|why| token.lost(&why)),
        None => Err(token.lost(&format!(
            "no run showed it within {}",
            fmt_duration(clock.elapsed().saturating_sub(begun))
        ))),
    }
}

/// The real clock, for the command.
pub fn system_clock() -> SystemClock {
    SystemClock::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    const SERVER: &str = "https://gitea.invalid";
    const REPO: &str = "decryp7/paddock";
    /// The caller's `--max` for the search of a run.
    const FIND_MAX: Duration = Duration::from_secs(3600);

    /// Run lists in order (the last one repeats), and the posts it got.
    struct Script {
        lists: VecDeque<Value>,
        posts: Vec<(String, Value)>,
        gets: usize,
        /// `GET .../runs/<id>`: the run's workflow path; `own_errors` reads fail first.
        own: Vec<(u64, String)>,
        own_errors: usize,
        /// The head commit of the own run (`GET .../runs/<id>`); empty: none given.
        own_sha: String,
        /// The head commit `GET .../branches/<branch>` answers; empty: 404.
        branch_sha: String,
        /// Heads in order for `GET .../branches/<branch>` (the last repeats); used before `branch_sha`.
        branch_seq: VecDeque<String>,
        /// `GET .../runs/<id>/jobs`: the job lists in order per run (the last one repeats).
        jobs: Vec<(u64, VecDeque<Value>)>,
        /// `GET /api/v1/admin/actions/runners`: the runners the server lists; `None`: the server does not answer it (404).
        runners: Option<Value>,
    }

    impl Script {
        fn new(lists: Vec<Value>) -> Script {
            Script {
                lists: lists.into(),
                posts: Vec::new(),
                gets: 0,
                own: Vec::new(),
                own_errors: 0,
                own_sha: String::new(),
                branch_sha: String::new(),
                branch_seq: VecDeque::new(),
                jobs: Vec::new(),
                runners: None,
            }
        }
    }

    impl Http for Script {
        fn get_json(&mut self, url: &str, token: &str) -> Result<Value, String> {
            assert!(!token.is_empty());
            if let Some(rest) = url.split("/actions/runs/").nth(1) {
                let id: u64 = rest.split(['/', '?']).next().unwrap().parse().unwrap();
                if rest.contains("/jobs") {
                    let Some((_, list)) = self.jobs.iter_mut().find(|(r, _)| *r == id) else {
                        return Err("HTTP 404".into());
                    };
                    return Ok(if list.len() > 1 {
                        list.pop_front().unwrap()
                    } else {
                        list[0].clone()
                    });
                }
                if self.own_errors > 0 {
                    self.own_errors -= 1;
                    return Err("curl: (28) timed out".into());
                }
                let path = &self.own.iter().find(|(r, _)| *r == id).expect("the run").1;
                return Ok(
                    json!({"id": id, "path": path, "status": "in_progress", "event": "workflow_dispatch", "head_sha": self.own_sha}),
                );
            }
            if url.contains("/admin/actions/runners") {
                return self.runners.clone().ok_or_else(|| "HTTP 404".to_string());
            }
            if url.contains("/branches/") {
                if self.branch_seq.len() > 1 {
                    self.branch_sha = self.branch_seq.pop_front().unwrap();
                } else if let Some(last) = self.branch_seq.front() {
                    self.branch_sha = last.clone();
                }
                return if self.branch_sha.is_empty() {
                    Err("HTTP 404".into())
                } else {
                    Ok(json!({"commit": {"id": self.branch_sha}}))
                };
            }
            assert!(url.contains("/actions/runs?"), "{url}");
            self.gets += 1;
            Ok(if self.lists.len() > 1 {
                self.lists.pop_front().unwrap()
            } else {
                self.lists[0].clone()
            })
        }
        fn post_json(&mut self, url: &str, _token: &str, body: &Value) -> Result<Value, String> {
            self.posts.push((url.to_string(), body.clone()));
            Ok(Value::Null)
        }
    }

    struct FakeClock(Duration);
    impl Clock for FakeClock {
        fn elapsed(&self) -> Duration {
            self.0
        }
        fn sleep(&mut self, d: Duration) {
            self.0 += d;
        }
    }

    fn runs(list: &[(u64, &str, &str)]) -> Value {
        json!({"total_count": list.len(), "workflow_runs": list.iter().map(|(id, wf, st)| json!({
            "id": id, "path": format!("{wf}@refs/heads/main"), "status": st, "event": "push"
        })).collect::<Vec<_>>()})
    }

    fn repo_root() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn files(name: &str) -> Option<String> {
        match name {
            "mac.yml" => Some("jobs:\n  t:\n    runs-on: macos-latest\n".into()),
            "mac2.yml" => Some("jobs:\n  t:\n    runs-on: [self-hosted, macos]\n".into()),
            "linux.yml" => Some("jobs:\n  t:\n    runs-on: ubuntu-latest\n".into()),
            "twojobs.yml" => Some(
                "jobs:\n  a:\n    runs-on: ${{ inputs.os == 'windows' && 'windows-latest' || 'ubuntu-latest' }}\n  b:\n    runs-on: windows-latest\n".into(),
            ),
            "ci.yml" => Some(include_str!("../../../../.gitea/workflows/ci.yml").into()),
            "osinput.yml" => Some(
                "jobs:\n  t:\n    strategy:\n      matrix:\n        os: [\"${{ inputs.os == 'windows' && 'windows-latest' || inputs.os == 'macos' && 'macos-latest' || 'ubuntu-latest' }}\"]\n    runs-on: ${{ matrix.os }}\n"
                    .into(),
            ),
            "matrix.yml" => Some(
                "jobs:\n  t:\n    strategy:\n      matrix:\n        os: [ubuntu-latest, windows-latest]\n    runs-on: ${{ matrix.os }}\n"
                    .into(),
            ),
            "both.yml" => Some("jobs:\n  a:\n    runs-on: windows-latest\n  b:\n    runs-on: macos-latest\n".into()),
            "caller.yml" => Some("jobs:\n  c:\n    uses: ./.gitea/workflows/mac.yml\n".into()),
            "planned.yml" => Some(
                "jobs:\n  t:\n    needs: [plan]\n    strategy:\n      matrix:\n        include: \"${{ fromJSON(needs.plan.outputs.crate_legs) }}\"\n    runs-on: \"${{ matrix.os }}\"\n"
                    .into(),
            ),
            "comment.yml" => Some("# runs-on: macos-latest\njobs:\n  t:\n    runs-on: ubuntu-latest\n".into()),
            "tagged.yml" => Some(
                "on:\n  workflow_dispatch:\n    inputs:\n      dispatch_id:\n        default: \"\"\njobs:\n  t:\n    runs-on: ubuntu-latest\n".into(),
            ),
            "step-text.yml" => Some(
                "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - if: runner.os != 'Windows'\n        run: echo macOS\n".into(),
            ),
            "run-test.yml" => Some(include_str!("../../../../.gitea/workflows/run-test.yml").into()),
            "bench.yml" => Some(include_str!("../../../../.gitea/workflows/debrief-bench.yml").into()),
            "linux-and-mac.yml" => Some(
                "on:\n  workflow_dispatch:\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo windows-latest\n  b:\n    needs: a\n    runs-on: macos-latest\n    steps:\n      - run: echo windows-latest\n"
                    .into(),
            ),
            _ => None,
        }
    }

    fn request(wf: &str, max: &str) -> Request {
        parse_request(wf, "main", &["gates=on".to_string()], max, Some("15s"), LocalLanding::none()).unwrap()
    }

    /// Sent at once, with a good answer.
    const SENT: Dispatched = Dispatched::Yes {
        waited: Duration::ZERO,
        doubt: None,
    };

    fn go(http: &mut Script, wf: &str, max: &str) -> (Result<Dispatched, String>, String, Duration) {
        let (mut clock, mut log) = (FakeClock(Duration::ZERO), Vec::new());
        #[expect(clippy::disallowed_methods, reason = "the tests of the raw dispatch itself")]
        let r = run(
            http,
            &Target {
                server: SERVER,
                repo: REPO,
                token: "secret-token",
            },
            &request(wf, max),
            &files,
            &mut clock,
            &mut log,
            None,
        );
        (r, String::from_utf8(log).unwrap(), clock.0)
    }

    /// A workflow's expressions compare without regard to case, so another spelling chose the Mac and got past the checks that its script makes.
    #[test]
    fn a_value_that_a_choice_does_not_offer_is_never_sent() {
        let send = |inputs: &[&str]| {
            let inputs: Vec<String> = inputs.iter().map(|i| i.to_string()).collect();
            let req = parse_request("run-test.yml", "fix/x", &inputs, "10m", Some("15s"), LocalLanding::none()).unwrap();
            let target = Target {
                server: SERVER,
                repo: REPO,
                token: "secret-token",
            };
            let mut http = Script::new(vec![runs(&[]), runs(&[])]);
            let (mut clock, mut log) = (FakeClock(Duration::ZERO), Vec::new());
            #[expect(clippy::disallowed_methods, reason = "the tests of the raw dispatch itself")]
            let r = run(&mut http, &target, &req, &files, &mut clock, &mut log, None);
            (r, http.posts.len(), http.gets)
        };
        for os in ["macOS", "MACOS", "macos ", "", "Linux", "ubuntu-latest"] {
            let (r, posts, gets) = send(&[&format!("os={os}")]);
            let e = r.unwrap_err();
            assert!(e.contains("one of linux, macos, windows") && e.contains(&format!("{os:?}")), "{e}");
            assert_eq!((posts, gets), (0, 0), "{os}");
        }
        // Of two values the server takes the last.
        assert_eq!(send(&["os=macOS", "os=linux"]).1, 0);
        for inputs in [&["os=linux", "filter=Any Text"][..], &["os=windows"], &["stress=3"]] {
            assert_eq!(send(inputs).1, 1, "{inputs:?}");
        }
    }

    /// The last moment for a dispatch is a minute before the command's: its run must still be found.
    #[test]
    fn nothing_is_sent_when_less_than_a_minute_is_left() {
        for (elapsed, sent) in [(540, true), (541, false), (600, false), (700, false)] {
            let mut http = Script::new(vec![runs(&[])]);
            let mut clock = FakeClock(Duration::from_secs(elapsed));
            let mut log = Vec::new();
            #[expect(clippy::disallowed_methods, reason = "the tests of the raw dispatch itself")]
            let r = run(
                &mut http,
                &Target {
                    server: SERVER,
                    repo: REPO,
                    token: "t",
                },
                &request("linux.yml", "10m"),
                &files,
                &mut clock,
                &mut log,
                None,
            );
            assert_eq!(http.posts.len(), usize::from(sent), "{elapsed}: {r:?}");
            match r.unwrap() {
                Dispatched::Yes { .. } => assert!(sent, "{elapsed}"),
                Dispatched::StillBusy { last } => assert!(!sent && last.contains("too little of --max 10m"), "{last}"),
                other => panic!("{elapsed}: {other:?}"),
            }
        }
    }

    fn go_held(
        http: &mut Script,
        wf: &str,
        max: &str,
        reach: &mut crate::health::tests::Scripted,
    ) -> (Result<Dispatched, String>, String, Duration) {
        let (mut clock, mut log) = (FakeClock(Duration::ZERO), Vec::new());
        let mut health = Health::new(crate::health::tests::both(), reach);
        #[expect(clippy::disallowed_methods, reason = "the tests of the raw dispatch itself")]
        let r = run(
            http,
            &Target {
                server: SERVER,
                repo: REPO,
                token: "secret-token",
            },
            &request(wf, max),
            &files,
            &mut clock,
            &mut log,
            Some(&mut health),
        );
        (r, String::from_utf8(log).unwrap(), clock.0)
    }

    #[test]
    fn a_dispatch_holds_while_gitea_or_rustfs_is_down_and_sends_nothing_until_both_answer() {
        use crate::health::Reach;
        // Linux only: no runner wait, so the hold is the only wait. Gitea answers 502 twice, RustFS refuses once, then both are up.
        let mut reach = crate::health::tests::Scripted::new()
            .script(
                "api/v1/version",
                vec![Reach::Answered(502), Reach::Answered(502), Reach::Answered(200)],
            )
            .script("bucket-x", vec![Reach::Down("connection refused".into()), Reach::Answered(403)]);
        let mut http = Script::new(vec![runs(&[])]);
        let (r, log, t) = go_held(&mut http, "linux.yml", "10m", &mut reach);
        assert_eq!(r.unwrap(), SENT, "{log}");
        assert_eq!(http.posts.len(), 1);
        assert_eq!(t, Duration::from_secs(30), "held for two intervals: {log}");
        assert!(log.contains("Gitea is down") && log.contains("RustFS is down"), "{log}");
        assert!(log.contains("Gitea answers again") && log.contains("RustFS answers again"), "{log}");
        // The 403 of the bucket is an answer: RustFS came back at the 403, not later.
        assert!(!log.contains("RustFS is down (HTTP 403)"), "{log}");
    }

    #[test]
    fn a_dispatch_that_holds_for_the_whole_max_ends_with_the_named_error_and_sends_nothing() {
        use crate::health::Reach;
        let mut reach = crate::health::tests::Scripted::new().script("api/v1/version", vec![Reach::Answered(502)]);
        let mut http = Script::new(vec![runs(&[])]);
        let (r, log, _) = go_held(&mut http, "linux.yml", "1m", &mut reach);
        let Ok(Dispatched::ServiceDown { last }) = r else {
            panic!("{r:?}\n{log}")
        };
        assert!(last.contains("Gitea") && last.contains("HTTP 502"), "{last}");
        assert!(http.posts.is_empty() && http.gets == 0, "nothing was sent or read: {log}");
        assert!(
            log.contains("::error::dispatch: not dispatching linux.yml") && log.contains("Next: Gitea runs on the NAS"),
            "{log}"
        );
        // Positive control: the same dispatch with no health gate goes out at once, so the gate is what held it.
        let mut http = Script::new(vec![runs(&[])]);
        let (r, _, _) = go(&mut http, "linux.yml", "1m");
        assert!(matches!(r.unwrap(), Dispatched::Yes { .. }));
        assert_eq!(http.posts.len(), 1);
    }

    #[test]
    fn a_dispatch_to_an_address_that_cannot_resolve_fails_at_once_instead_of_holding() {
        use crate::health::Reach;
        let mut reach = crate::health::tests::Scripted::new().script(
            "api/v1/version",
            vec![Reach::Invalid("curl: (6) Could not resolve host: typo.invalid".into())],
        );
        let mut http = Script::new(vec![runs(&[])]);
        let (r, _, t) = go_held(&mut http, "linux.yml", "10m", &mut reach);
        let e = r.unwrap_err();
        assert!(e.contains("Gitea") && e.contains("typo.invalid") && e.contains("--server"), "{e}");
        assert_eq!(t, Duration::ZERO, "no hold");
        assert!(http.posts.is_empty());
    }

    /// The runners the fake server lists: the Windows one with `windows_status`, a Mac and a Linux one online.
    fn runners_listing(windows_status: &str) -> Value {
        json!({"total_count": 3, "runners": [
            {"id": 31, "name": "linux-1", "status": "online", "labels": [{"name": "ubuntu-latest"}]},
            {"id": 33, "name": "win-1", "status": windows_status, "labels": [{"name": "windows-latest"}]},
            {"id": 34, "name": "mac-1", "status": "online", "labels": [{"name": "macos-latest"}]},
        ]})
    }

    /// Decision of 1 January 2027 (roadmap 2036), which changes decision 393: when all runners of a system are offline the dispatch names them, says
    /// what happens now and is sent. One that is still there is enough for no word.
    #[test]
    fn a_dispatch_warns_when_all_runners_of_a_system_are_offline_names_them_and_sends() {
        let mac_and_windows = |second: &str, mac: &str| {
            let mut list = runners_listing("offline");
            list["total_count"] = json!(4);
            list["runners"][2]["status"] = json!(mac);
            let more = json!({"id": 35, "name": "win-2", "status": second, "labels": [{"name": "windows-latest"}]});
            list["runners"].as_array_mut().unwrap().push(more);
            list
        };
        let asked = |workflow: &str, list: Value| {
            let mut http = Script::new(vec![runs(&[]), runs(&[])]);
            http.runners = Some(list);
            let (r, log, t) = go(&mut http, workflow, "10m");
            assert_eq!(r.unwrap(), SENT, "{log}");
            assert!(http.posts.len() == 1 && t == Duration::ZERO, "sent at once: {log}");
            assert!(!log.contains("secret-token"));
            log
        };
        let log = asked("matrix.yml", mac_and_windows("offline", "online"));
        for part in [
            "::warning::",
            "win-1, win-2",
            "Windows",
            "the jobs wait, at most until the longest time is over",
            "Next step: bring",
        ] {
            assert!(log.contains(part), "{part}: {log}");
        }
        assert!(!log.contains("mac-1"), "{log}");
        let log = asked("matrix.yml", mac_and_windows("online", "online"));
        assert!(!log.contains("offline"), "one Windows runner is there: {log}");
        // A state that the answer doesn't give is not "there" and not "offline".
        let log = asked("matrix.yml", mac_and_windows("", "online"));
        assert!(log.contains("is not known: the server gives no state for win-2."), "{log}");
        assert!(!log.contains("every Windows runner is offline"), "{log}");
        let log = asked("both.yml", mac_and_windows("offline", "offline"));
        assert!(log.contains("mac-1") && log.contains("win-1, win-2"), "each system is named: {log}");
    }

    /// Nothing of this stops a dispatch: an online runner, a runner list that cannot be read (said in the log), a class with no runner at all.
    #[test]
    fn a_runner_that_is_online_or_unknown_never_stops_a_dispatch() {
        let mut online = Script::new(vec![runs(&[]), runs(&[])]);
        online.runners = Some(runners_listing("online"));
        assert!(matches!(go(&mut online, "matrix.yml", "10m").0.unwrap(), Dispatched::Yes { .. }));
        let mut unreadable = Script::new(vec![runs(&[]), runs(&[])]);
        let (sent, log, _) = go(&mut unreadable, "matrix.yml", "10m");
        assert!(matches!(sent.unwrap(), Dispatched::Yes { .. }));
        assert!(
            log.contains("matrix.yml is offline is not known: the server does not list its runners"),
            "{log}"
        );
        let mut half = Script::new(vec![runs(&[]), runs(&[])]);
        half.runners = Some(json!({"total_count": 2}));
        let (sent, log, _) = go(&mut half, "matrix.yml", "10m");
        assert!(matches!(sent.unwrap(), Dispatched::Yes { .. }));
        assert!(log.contains("is not known: the server's list of runners was read 3 times"), "{log}");
        let mut no_windows = Script::new(vec![runs(&[]), runs(&[])]);
        no_windows.runners = Some(
            json!({"total_count": 1, "runners": [{"id": 31, "name": "linux-1", "status": "online", "labels": [{"name": "ubuntu-latest"}]}]}),
        );
        let (sent, log, _) = go(&mut no_windows, "matrix.yml", "10m");
        assert!(matches!(sent.unwrap(), Dispatched::Yes { .. }));
        assert!(log.contains("is not known: the server lists no Windows runner."), "{log}");
    }

    #[test]
    fn a_dispatch_does_not_wait_for_another_run_on_its_runner_class_and_logs_the_run_in_flight() {
        // Decision 783: runs 7960 (mac.yml, running) and 7961 (mac2.yml, queued) hold the Mac runner for ever; the dispatch still goes at once.
        let mut http = Script::new(vec![runs(&[(7960, "mac.yml", "in_progress"), (7961, "mac2.yml", "queued")])]);
        let (r, log, t) = go(&mut http, "mac.yml", "1m");
        assert_eq!(r.unwrap(), SENT, "{log}");
        assert_eq!(t, Duration::ZERO, "nothing slept: {log}");
        assert!(!log.contains("runner to be free"), "{log}");
        assert!(
            log.contains(
                "2 other run(s) in flight on macOS: 7960 (mac.yml, in_progress) on macOS, 7961 (mac2.yml, queued) on macOS; not waiting"
            ),
            "{log}"
        );
        assert!(!log.contains("secret-token"));
        assert_eq!(http.posts.len(), 1);
        let (url, body) = &http.posts[0];
        assert!(url.ends_with("/actions/workflows/mac.yml/dispatches"), "{url}");
        assert_eq!(body, &json!({"ref": "main", "inputs": {"gates": "on"}}));
    }

    #[test]
    fn a_run_whose_workflow_cannot_be_read_is_named_among_those_in_flight() {
        let mut http = Script::new(vec![runs(&[(7970, "gone.yml", "in_progress")])]);
        let (r, log, _) = go(&mut http, "mac.yml", "1m");
        assert!(matches!(r, Ok(Dispatched::Yes { .. })), "{log}");
        assert!(log.contains("7970 (gone.yml, in_progress; on which runner is not known: "), "{log}");
    }

    #[test]
    fn a_run_of_another_class_or_a_finished_one_is_not_in_flight_and_a_linux_workflow_reads_no_list() {
        let mut http = Script::new(vec![runs(&[(1, "mac.yml", "completed"), (2, "linux.yml", "in_progress")])]);
        let (r, log, _) = go(&mut http, "mac.yml", "1m");
        assert_eq!(r.unwrap(), SENT);
        assert!(log.contains("no other run is in flight on macOS"), "{log}");
        let mut http = Script::new(vec![runs(&[(7967, "mac.yml", "in_progress")])]);
        let (r, log, t) = go(&mut http, "linux.yml", "1m");
        assert_eq!(r.unwrap(), SENT);
        assert_eq!(t, Duration::ZERO);
        assert_eq!(http.gets, 1, "only the one look for a landing's run: {log}");
        assert!(log.contains("uses no single-machine runner"), "{log}");
    }

    fn go_ref(http: &mut Script, wf: &str, git_ref: &str) -> (Result<Dispatched, String>, String) {
        go_req(http, |landing| parse_request(wf, git_ref, &[], "10m", Some("15s"), landing), false)
    }

    fn go_req(
        http: &mut Script,
        parse: impl Fn(LocalLanding) -> Result<Request, String>,
        landing: bool,
    ) -> (Result<Dispatched, String>, String) {
        let (mut clock, mut log) = (FakeClock(Duration::ZERO), Vec::new());
        let mut req = parse(LocalLanding::none()).unwrap();
        req.landing = landing;
        #[expect(clippy::disallowed_methods, reason = "the tests of the raw dispatch itself")]
        let r = run(
            http,
            &Target {
                server: SERVER,
                repo: REPO,
                token: "secret-token",
            },
            &req,
            &files,
            &mut clock,
            &mut log,
            None,
        );
        (r, String::from_utf8(log).unwrap())
    }

    /// The dispatch of a branch that declares itself a landing.
    fn go_landing(http: &mut Script, wf: &str) -> (Result<Dispatched, String>, String) {
        go_req(http, |landing| parse_request(wf, "feat/z", &[], "10m", Some("15s"), landing), true)
    }

    /// The title of a run that was dispatched as a landing.
    const LANDING_TITLE: &str = "ci [dispatch 0123456789abcdef.full.landing]";

    fn landing_run(id: u64, wf: &str, status: &str) -> Value {
        json!({"total_count": 1, "workflow_runs": [{
            "id": id, "path": format!("{wf}@refs/heads/feat/y"), "status": status, "event": "workflow_dispatch",
            "display_title": LANDING_TITLE
        }]})
    }

    #[test]
    fn a_trial_waits_while_a_landing_run_of_its_workflow_is_queued() {
        // Run 9247 (a trial) took d-gtr9's slots while a landing's run 9248 queued: the trial yields, then dispatches.
        let mut http = Script::new(vec![landing_run(9248, "linux.yml", "queued"), runs(&[])]);
        let (r, log) = go_ref(&mut http, "linux.yml", "refs/heads/trial/fix/x");
        match r.unwrap() {
            Dispatched::Yes { waited, .. } => assert!(waited >= Duration::from_secs(15), "{waited:?}\n{log}"),
            other => panic!("{other:?}\n{log}"),
        }
        assert!(log.contains("waiting for the landing run of linux.yml to finish"), "{log}");
        assert_eq!(http.posts.len(), 1);
    }

    /// Run 15278 as its server left it (roadmap 2039): it holds a trial as before, and the line says that it stands still and what to do.
    #[test]
    fn a_landing_run_that_the_server_forgot_still_holds_and_is_named_with_the_way_out() {
        let text = std::fs::read(super::super::replay::dir_of("server-forgot-a-job").join("jobs-15278.json")).unwrap();
        let jobs: Value = serde_json::from_slice(&text).unwrap();
        for (later, says) in [
            (None, "start one small run"),
            (Some("success"), "The server works again. End it: `./dev ci cancel 15278 --force`"),
        ] {
            let mut list = landing_run(15278, "linux.yml", "in_progress");
            list["workflow_runs"][0]["created_at"] = json!("2027-01-01T04:43:48Z");
            if let Some(end) = later {
                let run = json!({"id": 15284, "path": "other.yml@refs/heads/main", "event": "push", "status": "completed", "conclusion": end,
                    "created_at": "2027-01-01T05:20:00Z"});
                list["workflow_runs"].as_array_mut().unwrap().insert(0, run);
                list["total_count"] = json!(2);
            }
            let mut http = Script::new(vec![list]);
            http.jobs = vec![(15278, vec![jobs.clone()].into())];
            let (r, log) = go_ref(&mut http, "linux.yml", "refs/heads/trial/fix/x");
            assert!(matches!(r.unwrap(), Dispatched::StillBusy { .. }), "{log}");
            assert!(
                log.contains("Run 15278 stands still since 04:48 UTC") && log.contains(says),
                "{log}"
            );
            assert!(http.posts.is_empty());
        }
    }

    #[test]
    fn a_trial_that_never_gets_its_turn_ends_with_an_error_naming_the_landing_run() {
        // Positive control: the landing's run stays, so the trial is not sent and the error names the run.
        let mut http = Script::new(vec![landing_run(9248, "linux.yml", "in_progress")]);
        let (r, log) = go_ref(&mut http, "linux.yml", "refs/heads/trial/fix/x");
        assert!(matches!(r.unwrap(), Dispatched::StillBusy { .. }), "{log}");
        assert!(
            log.contains("::error::dispatch: not dispatching linux.yml") && log.contains("landing run 9248"),
            "{log}"
        );
        assert!(http.posts.is_empty(), "nothing is dispatched while the landing runs");
    }

    #[test]
    fn the_wait_alone_sends_nothing_so_a_trial_can_wait_before_it_pushes_its_ref() {
        let req = parse_request("linux.yml", "trial/fix/x", &[], "1m", Some("15s"), LocalLanding::none()).unwrap();
        let target = Target {
            server: SERVER,
            repo: REPO,
            token: "secret-token",
        };
        let ask = |http: &mut Script| {
            let (mut clock, mut log) = (FakeClock(Duration::ZERO), Vec::new());
            let r = yield_to_landings(
                http,
                &target,
                &req,
                &Classified {
                    classes: &request_classes(&req, &files).unwrap_or_default(),
                    read: &files,
                },
                &mut clock,
                &mut log,
                None,
            );
            (r, String::from_utf8(log).unwrap())
        };
        let mut held = Script::new(vec![landing_run(9248, "linux.yml", "queued")]);
        let (r, log) = ask(&mut held);
        assert!(matches!(r, Ok(Err(Dispatched::StillBusy { .. }))), "{log}");
        assert!(log.contains("landing run 9248") && held.posts.is_empty(), "{log}");
        // Positive control: with the landing's run gone it is free at once and still sends nothing.
        let mut free = Script::new(vec![runs(&[])]);
        let (r, _) = ask(&mut free);
        assert!(matches!(r, Ok(Ok(d)) if d.is_zero()));
        assert!(free.posts.is_empty());
    }

    #[test]
    fn a_landing_never_waits_for_a_trial_and_a_trial_ignores_other_workflows() {
        // The landing dispatches at once whatever other runs are going (positive control of the one-way rule) ...
        let trial = json!({"total_count": 1, "workflow_runs": [{
            "id": 9247, "path": "linux.yml@refs/heads/sync/m/abc", "status": "in_progress", "event": "workflow_dispatch"
        }]});
        let mut http = Script::new(vec![trial]);
        let (r, log) = go_landing(&mut http, "linux.yml");
        assert_eq!(r.unwrap(), SENT, "{log}");
        assert_eq!(http.gets, 0, "a landing asks nothing about trials: {log}");
        // ... and a landing's run of ANOTHER workflow does not hold a trial.
        let mut http = Script::new(vec![landing_run(9249, "mac.yml", "queued")]);
        let (r, log) = go_ref(&mut http, "linux.yml", "refs/heads/trial/fix/x");
        assert_eq!(r.unwrap(), SENT, "{log}");
    }

    /// A run on `git_ref` of workflow `wf`, as the run list shows it.
    fn run_of(id: u64, wf: &str, git_ref: &str, status: &str) -> Value {
        json!({"total_count": 1, "workflow_runs": [{
            "id": id, "path": format!("{wf}@{git_ref}"), "status": status, "event": "workflow_dispatch"
        }]})
    }

    /// [`run_of`] a dispatch that declared itself a landing.
    fn landing_of(id: u64, wf: &str, git_ref: &str, status: &str) -> Value {
        let mut runs = run_of(id, wf, git_ref, status);
        runs["workflow_runs"][0]["display_title"] = json!(LANDING_TITLE);
        runs
    }

    /// 2026-12-22: two stress runs held a system's one runner for 35 minutes while a landing's jobs queued. A stress run (any workflow that
    /// uses the same single-machine class) waits behind a landing that is queued or running; shape 1 of the fixture.
    #[test]
    fn a_stress_run_waits_for_a_landing_that_uses_the_same_single_machine_runner() {
        // The landing's workflow (planned.yml) is queued; the stress workflow (linux-and-mac.yml) has a macOS leg: it is not sent, and the log
        // names the run it waits behind.
        let mut http = Script::new(vec![landing_of(11400, "planned.yml", "refs/heads/feat/2026-12-22-a", "queued")]);
        let (r, log) = go_ref(&mut http, "linux-and-mac.yml", "refs/heads/run-test/x");
        assert!(matches!(r.unwrap(), Dispatched::StillBusy { .. }), "{log}");
        assert!(log.contains("landing run 11400") && log.contains("planned.yml"), "{log}");
        assert!(http.posts.is_empty(), "nothing is dispatched while the landing holds the runner");
        // Positive control: once the landing is gone the same stress run goes, and says how long it waited and behind which run.
        let mut http = Script::new(vec![
            landing_of(11400, "planned.yml", "refs/heads/feat/2026-12-22-a", "in_progress"),
            runs(&[]),
        ]);
        let (r, log) = go_ref(&mut http, "linux-and-mac.yml", "refs/heads/run-test/x");
        assert!(
            matches!(r.unwrap(), Dispatched::Yes { waited, doubt: None } if waited >= Duration::from_secs(15)),
            "{log}"
        );
        assert!(
            log.contains("linux-and-mac.yml waited") && log.contains("behind") && log.contains("run 11400"),
            "{log}"
        );
        assert_eq!(http.posts.len(), 1);
    }

    /// Shape 2: only stress is running, so the landing goes at once and asks nothing; a Linux-only run ignores a landing on other runners.
    #[test]
    fn a_landing_never_waits_for_stress_and_a_run_on_other_runners_ignores_a_landing() {
        let mut http = Script::new(vec![run_of(11401, "matrix.yml", "refs/heads/run-test/x", "in_progress")]);
        let (r, log) = go_landing(&mut http, "planned.yml");
        assert_eq!(r.unwrap(), SENT, "{log}");
        assert!(
            log.contains("not waiting") && log.contains("11401"),
            "it only logs the stress run in flight: {log}"
        );
        // A Linux-only workflow shares no single-machine class with the landing: it goes at once.
        let mut http = Script::new(vec![landing_of(11400, "planned.yml", "refs/heads/feat/2026-12-22-a", "queued")]);
        let (r, log) = go_ref(&mut http, "linux.yml", "refs/heads/run-test/x");
        assert_eq!(r.unwrap(), SENT, "{log}");
    }

    /// A `run-test` dispatch picks its runner from its `os` input: a Linux one shares no class with a landing and goes at once, a Windows
    /// one too (a landing has no job there); a macOS one waits; a workflow that does not read `inputs.os` keeps all its classes even when an `os` is sent.
    #[test]
    fn a_stress_runs_classes_come_from_its_os_input() {
        let landing = || Script::new(vec![landing_of(11400, "planned.yml", "refs/heads/feat/2026-12-22-a", "queued")]);
        let go_os = |http: &mut Script, wf: &str, os: &str| {
            let (mut clock, mut log) = (FakeClock(Duration::ZERO), Vec::new());
            let req = parse_request(
                wf,
                "refs/heads/run-test/x",
                &[format!("os={os}")],
                "1m",
                Some("15s"),
                LocalLanding::none(),
            )
            .unwrap();
            let target = Target {
                server: SERVER,
                repo: REPO,
                token: "secret-token",
            };
            let r = yield_to_landings(
                http,
                &target,
                &req,
                &Classified {
                    classes: &request_classes(&req, &files).unwrap_or_default(),
                    read: &files,
                },
                &mut clock,
                &mut log,
                None,
            );
            (r, String::from_utf8(log).unwrap())
        };
        let (r, log) = go_os(&mut landing(), "osinput.yml", "linux");
        assert!(matches!(r, Ok(Ok(d)) if d.is_zero()), "a Linux stress run does not wait: {log}");
        let (r, log) = go_os(&mut landing(), "osinput.yml", "windows");
        assert!(matches!(r, Ok(Ok(d)) if d.is_zero()), "a landing has no job on Windows: {log}");
        let (r, log) = go_os(&mut landing(), "osinput.yml", "macos");
        assert!(matches!(r, Ok(Err(Dispatched::StillBusy { .. }))), "a macOS one does: {log}");
        // A run of rule 54 has jobs on Windows, and a run whose workflow can't be read may have some.
        let rule54 = "refs/heads/throwaway/rule54-x-0000000-dyno";
        for (run, why) in [
            (run_of(11402, "planned.yml", rule54, "queued"), "rule 54"),
            (landing_of(11403, "gone.yml", "refs/heads/feat/a", "queued"), "not readable"),
        ] {
            let (r, log) = go_os(&mut Script::new(vec![run]), "osinput.yml", "windows");
            assert!(matches!(r, Ok(Err(Dispatched::StillBusy { .. }))), "{why}: {log}");
        }
        let (r, log) = go_os(&mut landing(), "linux-and-mac.yml", "linux");
        assert!(
            matches!(r, Ok(Err(Dispatched::StillBusy { .. }))),
            "a workflow that ignores inputs.os keeps its classes: {log}"
        );
    }

    /// A yield with the landing lock answering `local` (and an `os` input when given), against the run list `http` serves.
    fn yield_local(
        http: &mut Script,
        wf: &str,
        os: Option<&str>,
        local: Landing,
    ) -> (Result<Result<Duration, Dispatched>, String>, String) {
        let (mut clock, mut log) = (FakeClock(Duration::ZERO), Vec::new());
        let inputs: Vec<String> = os.iter().map(|o| format!("os={o}")).collect();
        let mut req = parse_request(wf, "refs/heads/run-test/x", &inputs, "1m", Some("15s"), LocalLanding::none()).unwrap();
        req.local_landing = LocalLanding::new(move || local.clone());
        let target = Target {
            server: SERVER,
            repo: REPO,
            token: "secret-token",
        };
        let wanted = request_classes(&req, &files).unwrap();
        let r = yield_to_landings(
            http,
            &target,
            &req,
            &Classified {
                classes: &wanted,
                read: &files,
            },
            &mut clock,
            &mut log,
            None,
        );
        (r, String::from_utf8(log).unwrap())
    }

    /// 2026-12-22 22:52 against 22:53: a stress run was dispatched during a landing's local check, before the landing's run existed. The
    /// landing lock covers that gap: with the run list empty, a landing that holds the lock still holds the stress run, until the lock is free.
    #[test]
    fn a_stress_run_waits_for_a_landing_that_holds_the_local_lock_before_its_run_exists() {
        let mut http = Script::new(vec![runs(&[])]);
        let (r, log) = yield_local(&mut http, "linux-and-mac.yml", None, Landing::Running("fix/a feat/b".into()));
        assert!(matches!(r, Ok(Err(Dispatched::StillBusy { .. }))), "{log}");
        assert!(log.contains("landing fix/a feat/b (local)"), "{log}");
        assert!(http.posts.is_empty());
        // Control: the same dispatch with no landing and an empty list goes at once.
        let (r, log) = yield_local(&mut Script::new(vec![runs(&[])]), "linux-and-mac.yml", None, Landing::None);
        assert!(matches!(r, Ok(Ok(d)) if d.is_zero()), "{log}");
        // A lock that cannot be read counts as a landing (fail closed) and says why.
        let (r, log) = yield_local(
            &mut Script::new(vec![runs(&[])]),
            "linux-and-mac.yml",
            None,
            Landing::Unreadable("file locking is not supported".into()),
        );
        assert!(matches!(r, Ok(Err(Dispatched::StillBusy { .. }))), "{log}");
        assert!(log.contains("could not be ruled out: file locking is not supported"), "{log}");
        // A dispatch that shares no single-machine class with a landing (a stress run on Linux or Windows, a Linux-only workflow) takes nothing
        // from it.
        for os in ["linux", "windows"] {
            let http = &mut Script::new(vec![runs(&[])]);
            let (r, log) = yield_local(http, "osinput.yml", Some(os), Landing::Running("fix/a".into()));
            assert!(matches!(r, Ok(Ok(d)) if d.is_zero()), "{os}: {log}");
        }
        let (r, log) = yield_local(
            &mut Script::new(vec![runs(&[])]),
            "linux.yml",
            None,
            Landing::Running("fix/a".into()),
        );
        assert!(matches!(r, Ok(Ok(d)) if d.is_zero()), "{log}");
    }

    /// The wait ends when the landing's lock is freed, and says how long it waited, behind which landing.
    #[test]
    fn the_wait_for_the_local_landing_ends_with_it_and_names_it() {
        let polls = std::cell::Cell::new(0);
        let (mut clock, mut log) = (FakeClock(Duration::ZERO), Vec::new());
        let mut req = parse_request(
            "linux-and-mac.yml",
            "refs/heads/run-test/x",
            &[],
            "5m",
            Some("15s"),
            LocalLanding::none(),
        )
        .unwrap();
        req.local_landing = LocalLanding::new(move || {
            polls.set(polls.get() + 1);
            if polls.get() < 4 {
                Landing::Running("fix/a".into())
            } else {
                Landing::None
            }
        });
        let target = Target {
            server: SERVER,
            repo: REPO,
            token: "secret-token",
        };
        let wanted = request_classes(&req, &files).unwrap();
        let mut http = Script::new(vec![runs(&[])]);
        let r = yield_to_landings(
            &mut http,
            &target,
            &req,
            &Classified {
                classes: &wanted,
                read: &files,
            },
            &mut clock,
            &mut log,
            None,
        );
        let log = String::from_utf8(log).unwrap();
        assert!(matches!(r, Ok(Ok(d)) if d >= Duration::from_secs(45)), "{r:?}\n{log}");
        assert!(log.contains("waited") && log.contains("behind landing fix/a (local)"), "{log}");
    }

    /// A landing run whose workflow file cannot be read holds a stress run (fail closed), and the line says why; a readable one that
    /// shares no class does not (the control, and the mutant that would make "shares a class" any class at all).
    #[test]
    fn a_landing_run_whose_workflow_cannot_be_read_holds_the_dispatch_and_one_without_a_shared_class_does_not() {
        let mut http = Script::new(vec![landing_of(11500, "gone.yml", "refs/heads/feat/2026-12-22-c", "queued")]);
        let (r, log) = go_ref(&mut http, "matrix.yml", "refs/heads/run-test/x");
        assert!(matches!(r.unwrap(), Dispatched::StillBusy { .. }), "{log}");
        assert!(log.contains("run 11500") && log.contains("its workflow could not be read"), "{log}");
        assert!(http.posts.is_empty());
        // mac.yml is macOS only, matrix.yml is Windows (and Linux) only: no shared class, so the stress run goes.
        let mut http = Script::new(vec![landing_of(11501, "mac.yml", "refs/heads/feat/2026-12-22-c", "queued")]);
        let (r, log) = go_ref(&mut http, "matrix.yml", "refs/heads/run-test/x");
        assert_eq!(r.unwrap(), SENT, "{log}");
    }

    /// The wait names the first and the last run it was behind.
    #[test]
    fn the_wait_log_names_the_first_and_the_last_run_it_waited_behind() {
        let mut http = Script::new(vec![
            landing_of(11600, "planned.yml", "refs/heads/feat/2026-12-22-d", "in_progress"),
            landing_of(11601, "planned.yml", "refs/heads/feat/2026-12-22-e", "queued"),
            runs(&[]),
        ]);
        let (r, log) = go_ref(&mut http, "linux-and-mac.yml", "refs/heads/run-test/x");
        assert!(matches!(r.unwrap(), Dispatched::Yes { .. }), "{log}");
        assert!(
            log.contains("behind") && log.contains("run 11600") && log.contains("last behind") && log.contains("run 11601"),
            "{log}"
        );
    }

    /// `os` narrows only a job whose `runs-on` or matrix reads `inputs.os`, per job: `ci.yml` reads `inputs.os_full` (another input, in
    /// conditions and env) and keeps all its classes whatever `os` is sent; a workflow with one narrowed job and one Windows job keeps Windows.
    #[test]
    fn os_narrows_only_the_jobs_that_read_inputs_os() {
        let all = classes_of("ci.yml", &files).unwrap();
        assert_eq!(
            classes_for("ci.yml", &files, Some("linux")).unwrap(),
            all,
            "inputs.os_full is not inputs.os"
        );
        assert_eq!(classes_for("osinput.yml", &files, Some("linux")).unwrap(), BTreeSet::new());
        assert_eq!(
            classes_for("osinput.yml", &files, Some("windows")).unwrap(),
            BTreeSet::from([RunnerClass::Windows])
        );
        assert_eq!(
            classes_for("osinput.yml", &files, None).unwrap(),
            classes_of("osinput.yml", &files).unwrap()
        );
        assert_eq!(
            classes_for("twojobs.yml", &files, Some("linux")).unwrap(),
            BTreeSet::from([RunnerClass::Windows])
        );
        assert_eq!(
            classes_for("twojobs.yml", &files, Some("windows")).unwrap(),
            BTreeSet::from([RunnerClass::Windows])
        );
    }

    /// Land's own dispatches go first and never wait for land's own lock: a `--landing` dispatch on a branch, and the rule 54 throwaway.
    #[test]
    fn a_landings_own_dispatch_and_rule_54_never_wait_for_the_landing_lock() {
        for (git_ref, landing) in [("refs/heads/feat/x", true), ("throwaway/rule54-train-abc", false)] {
            let mut http = Script::new(vec![runs(&[])]);
            let (mut clock, mut log) = (FakeClock(Duration::ZERO), Vec::new());
            let local = LocalLanding::new(|| Landing::Running("fix/a".into()));
            let mut req = parse_request("matrix.yml", git_ref, &[], "1m", Some("15s"), local).unwrap();
            req.landing = landing;
            let target = Target {
                server: SERVER,
                repo: REPO,
                token: "secret-token",
            };
            #[expect(clippy::disallowed_methods, reason = "the tests of the raw dispatch itself")]
            let r = run(&mut http, &target, &req, &files, &mut clock, &mut log, None);
            let log = String::from_utf8(log).unwrap();
            assert!(
                matches!(r, Ok(Dispatched::Yes { waited, .. }) if waited.is_zero()),
                "{git_ref}: {r:?}\n{log}"
            );
            assert_eq!(http.posts.len(), 1, "{git_ref}: {log}");
        }
        // Control: the same dispatch from a stress run's ref does wait for that lock.
        let mut http = Script::new(vec![runs(&[])]);
        let (mut clock, mut log) = (FakeClock(Duration::ZERO), Vec::new());
        let local = LocalLanding::new(|| Landing::Running("fix/a".into()));
        let req = parse_request("mac.yml", "refs/heads/run-test/x", &[], "1m", Some("15s"), local).unwrap();
        let target = Target {
            server: SERVER,
            repo: REPO,
            token: "secret-token",
        };
        #[expect(clippy::disallowed_methods, reason = "the tests of the raw dispatch itself")]
        let r = run(&mut http, &target, &req, &files, &mut clock, &mut log, None);
        assert!(matches!(r, Ok(Dispatched::StillBusy { .. })), "{r:?}");
        assert!(http.posts.is_empty());
    }

    #[test]
    fn classes_follow_matrices_calls_and_ignore_comments() {
        let c = |w| classes_of(w, &files).unwrap();
        assert_eq!(c("matrix.yml"), BTreeSet::from([RunnerClass::Windows]));
        assert_eq!(c("caller.yml"), BTreeSet::from([RunnerClass::Macos]));
        assert!(c("comment.yml").is_empty());
        // A planned matrix is written by the planner at run time: it counts as every runner the planner can emit (ADR 0123 row 54).
        assert_eq!(c("planned.yml"), BTreeSet::from([RunnerClass::Macos, RunnerClass::Windows]));
        assert!(classes_of("missing.yml", &files).unwrap_err().contains("not in this checkout"));
    }

    #[test]
    fn classes_come_from_runs_on_not_from_other_text() {
        let c = |w| classes_of(w, &files).unwrap();
        assert!(
            c("step-text.yml").is_empty(),
            "a step that mentions macOS or Windows is not a Mac job"
        );
        // debrief-bench.yml is all ubuntu-latest and its steps mention macOS and Windows.
        assert!(c("bench.yml").is_empty());
        // A Mac job beside a Linux job counts, and the Windows in a step of it does not.
        assert_eq!(c("linux-and-mac.yml"), BTreeSet::from([RunnerClass::Macos]));
    }

    #[test]
    fn every_workflow_of_the_repository_is_read_by_the_job_model() {
        // ci.yml's planned `crate` and `paddock-dev` legs reach the Mac and Windows runners (run 9248: no class was found).
        let read = |n: &str| std::fs::read_to_string(repo_root().join(".gitea/workflows").join(n)).ok();
        assert_eq!(
            classes_of("ci.yml", &read).unwrap(),
            BTreeSet::from([RunnerClass::Macos, RunnerClass::Windows])
        );
        for name in crate::ci_files::workflows(&repo_root()).unwrap().keys() {
            classes_of(name, &read).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }

    #[test]
    fn a_bad_request_is_refused_with_the_fix() {
        assert!(
            parse_request("a.yml", "main", &["novalue".into()], "1m", None, LocalLanding::none())
                .unwrap_err()
                .contains("key=value")
        );
        assert!(parse_request("a.yml", "main", &[], "0s", None, LocalLanding::none()).is_err());
        assert!(parse_request("../a.yml", "main", &[], "1m", None, LocalLanding::none()).is_err());
    }

    fn titled(list: &[(u64, &str, &str)]) -> Value {
        json!({"total_count": list.len(), "workflow_runs": list.iter().map(|(id, wf, title)| json!({
            "id": id, "path": format!("{wf}@refs/heads/feat/t"), "status": "queued", "event": "workflow_dispatch",
            "display_title": title
        })).collect::<Vec<_>>()})
    }

    const TARGET: Target<'static> = Target {
        server: SERVER,
        repo: REPO,
        token: "secret-token",
    };

    fn token(workflow: &str, id: &str, doubt: Option<&str>) -> Token {
        Token {
            workflow: workflow.into(),
            id: id.into(),
            doubt: doubt.map(str::to_string),
        }
    }

    fn find(http: &mut Script, id: &str) -> (Result<u64, String>, Duration) {
        let mut clock = FakeClock(Duration::ZERO);
        let r = find_run(
            http,
            &TARGET,
            &token("ci.yml", id, None),
            &mut clock,
            Until::test(FIND_MAX),
            &mut Vec::new(),
        );
        (r, clock.0)
    }

    #[test]
    fn a_dispatch_finds_its_own_run_by_its_token_never_the_newest_run() {
        let mine = "0123456789abcdef.full";
        let other = "fedcba9876543210.full";
        // First look: only another dispatch's run (the newest). Second: ours appears, older than a newer stranger.
        let mut http = Script::new(vec![
            titled(&[(9001, "ci.yml", &format!("ci [dispatch {other}]"))]),
            titled(&[
                (9002, "ci.yml", "chore(train): merge x"),
                (9001, "ci.yml", &format!("ci [dispatch {other}]")),
                (9000, "ci.yml", &format!("ci [dispatch {mine}]")),
            ]),
        ]);
        let (r, t) = find(&mut http, mine);
        assert_eq!(r.unwrap(), 9000);
        assert_eq!(t, FIND_INTERVAL, "found on the second look");
        // Positive control: when no run shows the token the finder never takes the newest run; it ends at its limit with none.
        let mut http = Script::new(vec![titled(&[(9002, "ci.yml", &format!("ci [dispatch {other}]"))])]);
        let (r, t) = find(&mut http, mine);
        assert!(r.unwrap_err().contains("no run showed it within 1h"));
        assert_eq!(t, FIND_MAX);
        // Another workflow's run with the token does not count, and two runs with it are an error, not a pick.
        let mut http = Script::new(vec![titled(&[(9003, "debrief.yml", &format!("debrief [dispatch {mine}]"))])]);
        assert!(find(&mut http, mine).0.unwrap_err().contains("was not found"));
        let mut http = Script::new(vec![titled(&[
            (9005, "ci.yml", &format!("ci [dispatch {mine}]")),
            (9004, "ci.yml", &format!("ci [dispatch {mine}]")),
        ])]);
        assert!(find(&mut http, mine).0.unwrap_err().contains("not unique"));
    }

    #[test]
    fn a_dispatch_token_carries_the_run_kind_and_reads_back_from_a_title() {
        let kv = |i: &[(&str, &str)]| i.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
        assert_eq!(RunKind::of(&kv(&[("webkit", "true")])), RunKind::Full);
        assert_eq!(RunKind::of(&kv(&[("base", ""), ("landing_base", "abc")])), RunKind::Full);
        assert_eq!(RunKind::of(&kv(&[("since_run", "8868")])), RunKind::Since(8868));
        assert_eq!(RunKind::of(&kv(&[("base", "abc")])), RunKind::Member);
        assert_eq!(RunKind::of(&kv(&[("os", "linux")])), RunKind::Part);
        for kind in [RunKind::Full, RunKind::Since(8868), RunKind::Member, RunKind::Part] {
            let id = new_dispatch_id(&kind, false);
            let tag = DispatchTag::of_title(&format!("ci [dispatch {id}]")).unwrap();
            assert_eq!((tag.id.as_str(), &tag.kind), (id.as_str(), &kind));
        }
        assert_ne!(
            new_dispatch_id(&RunKind::Full, false),
            new_dispatch_id(&RunKind::Full, false),
            "each dispatch has its own token"
        );
        // A landing declares itself after the kind; any other third part is no tag.
        let id = new_dispatch_id(&RunKind::Since(7), true);
        assert!(id.ends_with(".since-7.landing"), "{id}");
        let tag = DispatchTag::of_title(&format!("ci [dispatch {id}]")).unwrap();
        assert!(tag.landing && tag.kind == RunKind::Since(7) && tag.id == id);
        assert!(!DispatchTag::of_id("0123456789abcdef.full").unwrap().landing);
        for bad in [
            "0123456789abcdef.full.later",
            "0123456789abcdef.full.landing.x",
            "0123456789abcdef",
            "",
        ] {
            assert_eq!(DispatchTag::of_id(bad), None, "{bad}");
        }
        // Positive controls: a commit subject, a cut tag or an unknown kind is no tag.
        for title in [
            "chore(train): merge feat/x",
            "ci [dispatch 0123456789abcdef.full",
            "ci [dispatch 0123.full]",
            "ci [dispatch 0123456789abcdef.later]",
            "ci [dispatch zz23456789abcdef.full]",
        ] {
            assert_eq!(DispatchTag::of_title(title), None, "{title}");
        }
    }

    #[test]
    fn the_token_is_sent_only_to_a_workflow_that_declares_it() {
        let (inputs, id) = with_dispatch_id("tagged.yml", &files, vec![("since_run".into(), "8868".into())], false).unwrap();
        let id = id.unwrap();
        assert!(id.ends_with(".since-8868"), "{id}");
        assert_eq!(inputs.last(), Some(&(DISPATCH_ID.to_string(), id)));
        // Positive control: a workflow without the input gets nothing it would refuse.
        let (inputs, id) = with_dispatch_id("linux.yml", &files, vec![], true).unwrap();
        assert!(inputs.is_empty() && id.is_none());
        // A caller's own token is kept.
        let given = |id: &str| vec![(DISPATCH_ID.to_string(), id.to_string())];
        let (_, id) = with_dispatch_id("tagged.yml", &files, given("0123456789abcdef.full"), false).unwrap();
        assert_eq!(id.as_deref(), Some("0123456789abcdef.full"));
        let (_, id) = with_dispatch_id("tagged.yml", &files, given("0123456789abcdef.full.landing"), true).unwrap();
        assert_eq!(id.as_deref(), Some("0123456789abcdef.full.landing"));
        // A given token that disagrees with `--landing` is refused, either way round: it would make a landing the flag never asked
        // for, or leave the flag's landing without the role in its token.
        let e = with_dispatch_id("tagged.yml", &files, given("0123456789abcdef.full.landing"), false).unwrap_err();
        assert!(e.contains("carries `.landing`"), "{e}");
        let e = with_dispatch_id("tagged.yml", &files, given("0123456789abcdef.full"), true).unwrap_err();
        assert!(e.contains("lacks `.landing`"), "{e}");
        // A landing's token says so, for a workflow that declares the input.
        let (_, id) = with_dispatch_id("tagged.yml", &files, vec![], true).unwrap();
        assert!(id.unwrap().ends_with(".full.landing"));
    }

    #[test]
    fn every_workflow_dispatched_through_ci_dispatch_declares_the_token_and_shows_it_in_its_run_name() {
        let read = |name: &str| std::fs::read_to_string(repo_root().join(".gitea/workflows").join(name)).ok();
        for wf in ["ci.yml", "debrief.yml"] {
            assert!(declares_dispatch_id(wf, &read), "{wf} declares no {DISPATCH_ID} input");
            let doc = paddock_ci_config::yaml::parse(&read(wf).unwrap()).unwrap();
            let run_name = doc.get_text("run-name").unwrap_or_default().to_string();
            assert!(
                run_name.contains("[dispatch {1}]") && run_name.contains("github.event.inputs.dispatch_id"),
                "{wf}: run-name {run_name:?} does not show the token as `[dispatch <id>]`"
            );
        }
        // Positive control: a workflow without it is seen.
        assert!(!declares_dispatch_id("nightly.yml", &read));
    }
    /// Looks that fail (a 429, a page that is not JSON) for `fails` times, then answer with the list.
    struct FailsThenAnswers {
        fails: usize,
        status: u16,
        list: Value,
        looks: usize,
    }
    impl Http for FailsThenAnswers {
        fn get_json(&mut self, _url: &str, _token: &str) -> Result<Value, String> {
            self.looks += 1;
            if self.looks <= self.fails {
                return Err(format!(
                    "curl exited with exit status: 22: The requested URL returned error: {}",
                    self.status
                ));
            }
            Ok(self.list.clone())
        }
    }

    const MINE: &str = "0123456789abcdef.full";

    /// The run goes on whether we see it or not: a server that is away is asked until the command's one last moment, however much of the time
    /// was used before the search began.
    #[test]
    fn the_run_search_goes_on_until_the_commands_last_moment_whatever_the_server_does() {
        let list = titled(&[(9000, "ci.yml", &format!("ci [dispatch {MINE}]"))]);
        for waited in [Duration::ZERO, FIND_MAX / 3] {
            let at = |fails: usize, status: u16| {
                let mut http = FailsThenAnswers {
                    fails,
                    status,
                    list: list.clone(),
                    looks: 0,
                };
                let mut clock = FakeClock(waited);
                let r = find_run(
                    &mut http,
                    &TARGET,
                    &token("ci.yml", MINE, None),
                    &mut clock,
                    Until::test(FIND_MAX),
                    &mut Vec::new(),
                );
                (r, clock.0, http.looks)
            };
            for (fails, status) in [(1, 502), (8, 429), (30, 503)] {
                let (r, t, _) = at(fails, status);
                assert_eq!(r, Ok(9000), "{fails} looks failed with {status}, {t:?}");
            }
            let (r, t, _) = at(usize::MAX, 502);
            assert!(r.unwrap_err().contains("was not found"));
            assert_eq!(t, FIND_MAX, "it ends with the command, not a --max later");
            // A refusal that is certain is no silence.
            let (r, _, looks) = at(usize::MAX, 403);
            assert!(looks == 1 && r.unwrap_err().contains("could not be read"));
        }
    }

    /// A run that is never listed costs the server a bounded number of questions, and one warning says early what to do.
    #[test]
    fn a_run_that_is_never_listed_is_looked_for_ever_less_often_and_said_after_five_minutes() {
        let search = |until: Duration| {
            let mut http = FailsThenAnswers {
                fails: 0,
                status: 0,
                list: titled(&[]),
                looks: 0,
            };
            let (mut clock, mut log) = (FakeClock(Duration::ZERO), Vec::new());
            find_run(
                &mut http,
                &TARGET,
                &token("ci.yml", MINE, None),
                &mut clock,
                Until::test(until),
                &mut log,
            )
            .unwrap_err();
            (http.looks, String::from_utf8(log).unwrap())
        };
        let (looks, _) = search(Duration::from_secs(20));
        assert_eq!(looks, 21, "each second at first, when a run is listed");
        let (looks, log) = search(Duration::from_secs(4 * 3600));
        assert!((200..=400).contains(&looks), "{looks} looks in 4 hours, not 14400");
        let warnings: Vec<&str> = log.lines().filter(|l| l.contains("::warning::")).collect();
        assert_eq!(warnings.len(), 1, "{log}");
        assert!(
            warnings[0].contains(&format!("`[dispatch {MINE}]`")) && warnings[0].contains("do not dispatch again"),
            "{}",
            warnings[0]
        );
        let (_, log) = search(crate::wait::UNUSUAL_AFTER - Duration::from_secs(1));
        assert!(!log.contains("::warning::"), "{log}");
    }

    /// Several dispatches, one search: it is over when all are found, or one, and says of each missing one that it is missing.
    #[test]
    fn several_runs_are_looked_for_together() {
        let (a, b) = (MINE, "fedcba9876543210.full");
        let wanted = [token("a.yml", a, None), token("b.yml", b, None)];
        let one = titled(&[(1, "a.yml", &format!("a [dispatch {a}]"))]);
        let both = titled(&[
            (1, "a.yml", &format!("a [dispatch {a}]")),
            (2, "b.yml", &format!("b [dispatch {b}]")),
        ]);
        let search = |answers: Vec<Value>, enough| {
            let mut clock = FakeClock(Duration::ZERO);
            let found = find_runs(
                &mut Script::new(answers),
                &TARGET,
                &wanted,
                enough,
                &mut clock,
                Until::test(FIND_MAX),
                &mut Vec::new(),
            );
            let ids: Vec<_> = found.unwrap().into_values().map(Result::unwrap).collect();
            (ids, clock.0)
        };
        assert_eq!(search(vec![one.clone(), both], Enough::All), (vec![1, 2], FIND_INTERVAL));
        assert_eq!(search(vec![one.clone()], Enough::One), (vec![1], Duration::ZERO));
        assert_eq!(search(vec![one], Enough::All), (vec![1], FIND_MAX), "what was found is given back");
        // The server says no after one was found: that one stays found.
        struct ThenNo(Option<Value>);
        impl Http for ThenNo {
            fn get_json(&mut self, _url: &str, _token: &str) -> Result<Value, String> {
                self.0
                    .take()
                    .ok_or_else(|| "curl exited with exit status: 22: The requested URL returned error: 403".into())
            }
        }
        let search = |first| {
            let mut clock = FakeClock(Duration::ZERO);
            find_runs(
                &mut ThenNo(first),
                &TARGET,
                &wanted,
                Enough::All,
                &mut clock,
                Until::test(FIND_MAX),
                &mut Vec::new(),
            )
        };
        let found = search(Some(titled(&[(1, "a.yml", &format!("a [dispatch {a}]"))]))).unwrap();
        assert_eq!(found.into_iter().collect::<Vec<_>>(), [(a.to_string(), Ok(1))]);
        assert!(search(None).unwrap_err().contains("could not be read"));
    }

    /// The dispatch ends with `error`; then the list shows what `list` says.
    struct AnswerLost {
        error: &'static str,
        list: Value,
        sent: usize,
    }
    impl Http for AnswerLost {
        fn get_json(&mut self, _url: &str, _token: &str) -> Result<Value, String> {
            Ok(self.list.clone())
        }
        fn post_json(&mut self, _url: &str, _token: &str, _body: &Value) -> Result<Value, String> {
            self.sent += 1;
            Err(self.error.into())
        }
    }

    /// An answer that got lost says nothing about the dispatch: it is never sent again, and its run is looked for by its token for some
    /// minutes. Only a clear no, or a question that never left, is "not dispatched".
    #[test]
    fn a_dispatch_whose_answer_got_lost_is_not_known_and_never_sent_again() {
        const HTTP: &str = "curl exited with exit status: 22: The requested URL returned error: ";
        let send_with = |error: &'static str| {
            let mut http = AnswerLost {
                error,
                list: titled(&[]),
                sent: 0,
            };
            #[expect(clippy::disallowed_methods, reason = "the tests of the raw dispatch itself")]
            let r = run(
                &mut http,
                &TARGET,
                &request("linux.yml", "10m"),
                &files,
                &mut FakeClock(Duration::ZERO),
                &mut Vec::new(),
                None,
            );
            assert_eq!(http.sent, 1, "{error}");
            r
        };
        for error in [
            "HTTP 502",
            "HTTP 504",
            "HTTP 408",
            "curl exited with exit status: 28: Operation timed out",
            "curl exited with exit status: 52: Empty reply from server",
            "curl exited with exit status: 56: Recv failure",
            "curl was ended by signal 9",
        ] {
            let error: &'static str = match error.strip_prefix("HTTP ") {
                Some(status) => format!("{HTTP}{status}").leak(),
                None => error,
            };
            let r = send_with(error);
            assert!(
                matches!(&r, Ok(Dispatched::Yes { doubt: Some(why), .. }) if why == error),
                "{error}: {r:?}"
            );
        }
        for error in [
            "HTTP 401",
            "HTTP 404",
            "HTTP 422",
            "curl exited with exit status: 6: Could not resolve host",
            "curl exited with exit status: 7: Failed to connect",
            "cannot start curl: not found",
        ] {
            let error: &'static str = match error.strip_prefix("HTTP ") {
                Some(status) => format!("{HTTP}{status}").leak(),
                None => error,
            };
            assert_eq!(send_with(error), Err(error.to_string()));
        }
        let look = |list: Value| {
            let mut http = AnswerLost { error: "", list, sent: 0 };
            let mut clock = FakeClock(Duration::ZERO);
            let r = find_run(
                &mut http,
                &TARGET,
                &token("ci.yml", MINE, Some("HTTP 502")),
                &mut clock,
                Until::test(FIND_MAX),
                &mut Vec::new(),
            );
            assert_eq!(http.sent, 0);
            (r, clock.0)
        };
        assert_eq!(
            look(titled(&[(9000, "ci.yml", &format!("ci [dispatch {MINE}]"))])),
            (Ok(9000), Duration::ZERO)
        );
        let (r, t) = look(titled(&[]));
        let e = r.unwrap_err();
        assert!(e.contains("whether it was sent is not known (HTTP 502)") && e.contains(MINE), "{e}");
        assert_eq!(t, crate::wait::UNUSUAL_AFTER);
    }

    /// A page without its list is no page without runs.
    #[test]
    fn an_answer_without_a_list_of_runs_is_an_error() {
        let mut http = Script::new(vec![json!({"message": "maintenance"})]);
        let e = Client::new(&mut http, SERVER, REPO, "t").runs_page(1).err().unwrap();
        assert!(e.contains("no list of runs") && e.contains("maintenance"), "{e}");
    }
}
