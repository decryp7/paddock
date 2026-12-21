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
//! **Trials yield to trains** (2026-11-27, the "trains first" rule): a dispatch that is not a landing's (a trial, a member, a manual run,
//! a `run-test` stress run) first waits while a landing is coming, bounded by `--max`, in two ways:
//! - **a landing on this machine, from its first second** ([`crate::land_hold`]): `./dev land` holds a kernel lock for the whole landing,
//!   and the dispatch probes it without blocking. A landing's own CI run exists only after its local checks and its push, and the run
//!   list cannot show what has not been sent (2026-12-22: a stress run was dispatched at 22:52, during a landing's local check, and its
//!   own run came at 22:53). A lock that cannot be read counts as a landing (fail closed). The wait is logged as
//!   `behind landing <branches> (local)`.
//! - **a run that goes first** (a landing's, a rule 54 throwaway) queued or running on the server ([`TrainFirstProbe`]): one of the same
//!   workflow (trial 9247 took all six Linux slots of d-gtr9 while train run 9248 queued), or of ANY workflow that uses a single-machine
//!   runner class (macOS, Windows) this workflow uses too (two Windows stress runs held the one Windows runner for 35 minutes while a
//!   landing's jobs queued, 2026-12-22). A workflow file of such a run that cannot be read holds the dispatch too (fail closed, logged).
//!
//! The classes are the ones [`classes_of`] reads, the same reader that [`log_in_flight`] uses (one reader, ER-22), narrowed by the
//! request's `os` input only for a job whose `runs-on` or matrix reads `inputs.os` ([`classes_for`]); they are computed once in [`run`].
//!
//! **What this does not do:** a run that is already on the runner is not stopped, and a dispatch that was sent before the landing began
//! keeps its place; the guard keeps later dispatches off the runner while a landing is coming or running. A landing never waits for a
//! trial or a stress run. The wait covers the whole landing, its local checks and its CI run, up to `--max`, and is logged with the
//! first and the last run it waited behind and for how long.

use super::client::{Client, RunInfo};
use crate::health::{Health, Ready, wait_held};
use crate::http::Http;
use crate::land_hold::Landing;
use crate::wait::{Clock, MAX_LIMIT, MIN_INTERVAL, Outcome, Poll, Probe, SystemClock, fmt_duration, parse_duration, wait_for};
use paddock_ci_config::jobs::{MatrixValues, runner_jobs, triggers};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::Write;
use std::time::Duration;

pub use super::role::is_train;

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

/// The first runner class of `wanted` whose runners the server lists and none of them is online, with their names (user decision 393).
/// A runner list that cannot be read, or a class no runner serves, is "not known": nothing stops (ER-33 reads it the other way for a pass).
fn offline_class(http: &mut dyn Http, target: &Target<'_>, wanted: &BTreeSet<RunnerClass>) -> Option<(RunnerClass, String)> {
    if wanted.is_empty() {
        return None;
    }
    let runners = Client::new(http, target.server, target.repo, target.token)
        .runners()
        .ok()
        .flatten()?;
    wanted.iter().find_map(|class| {
        let key = match class {
            RunnerClass::Macos => "macos",
            RunnerClass::Windows => "windows",
        };
        let of: Vec<_> = runners
            .iter()
            .filter(|r| r.labels.iter().any(|l| l.to_ascii_lowercase().contains(key)))
            .collect();
        (!of.is_empty() && of.iter().all(|r| r.offline()))
            .then(|| (*class, of.iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ")))
    })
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
    for l in labels {
        let l = l.to_ascii_lowercase();
        if l.contains("macos") {
            classes.insert(RunnerClass::Macos);
        }
        if l.contains("windows") {
            classes.insert(RunnerClass::Windows);
        }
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

/// Waits while a `train/*` run of the same workflow is queued or running: a trial, a member or a manual run yields to the train
/// (2026-11-27, the "trains first" rule: trial 9247 held d-gtr9's six slots and two of the Windows runner's three while train run 9248
/// queued, 117 s or more on its critical path). Only a non-train dispatch asks; a train never waits for a trial.
struct TrainFirstProbe<'a, 'b> {
    client: &'a mut Client<'b>,
    workflow: String,
    /// The single-machine classes this dispatch uses ([`request_classes`]); a run that goes first on one of them holds it too.
    wanted: BTreeSet<RunnerClass>,
    read: ReadWorkflow<'a>,
    /// Whether a landing on this machine is coming ([`crate::land_hold`]).
    local: &'a LocalLanding,
    /// The first and the last thing the dispatch waited behind (for the wait's log line).
    behind: Option<String>,
    behind_last: Option<String>,
}

impl TrainFirstProbe<'_, '_> {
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
            Ok(theirs) => theirs.intersection(&self.wanted).next().is_some().then(String::new),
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

impl Probe for TrainFirstProbe<'_, '_> {
    fn policy(&self) -> crate::wait::Policy {
        crate::wait::Policy::count()
    }
    fn describe(&self) -> String {
        format!("the landing run of {} to finish", self.workflow)
    }
    fn poll(&mut self) -> Result<Poll, String> {
        // A dispatch that shares no single-machine class with a landing (a Linux-only stress run) has nothing to take from it locally.
        if !self.wanted.is_empty() {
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
                let line = format!(
                    "{} run {} ({}, {}) on {} goes first{note}",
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
        "wait for that run (`./dev wait --ci-run <id> --max <duration>`), then dispatch again; a landing always goes first".into()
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
    /// The workflow file name, `dyno-release.yml`.
    pub workflow: String,
    /// The branch or tag to run it on.
    pub git_ref: String,
    /// `key=value` workflow inputs.
    pub inputs: Vec<(String, String)>,
    /// The longest to wait for a busy runner.
    pub max: Duration,
    /// How often to look.
    pub interval: Duration,
    /// `Some(minutes)`: right before the POST (after any wait for a runner, which can last hours) the nightly's quiet window is asked
    /// for a run that takes that long ([`crate::ci_runs::rule54::window::Quiet`]); inside it, or with it about to open, nothing
    /// is sent. Only `ci rule54` sets it.
    pub quiet: Option<crate::ci_runs::rule54::window::Quiet>,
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
        return Err("the workflow is a file name in .gitea/workflows, like dyno-release.yml".into());
    }
    Ok(Request {
        workflow: workflow.to_string(),
        git_ref: git_ref.to_string(),
        inputs,
        max,
        interval,
        quiet: None,
        landing: false,
        local_landing: local,
    })
}

/// How a dispatch ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Dispatched {
    /// Dispatched after waiting `waited` (zero when the runner was free at once).
    Yes {
        /// How long the runner was busy.
        waited: Duration,
    },
    /// The runner stayed busy for `--max`; nothing was dispatched.
    StillBusy {
        /// The run that held it at the end.
        last: String,
    },
    /// A runner class the workflow needs has no runner online (user decision 393): nothing was dispatched and nothing waited for.
    RunnerOffline {
        /// The offline runners of that class, by name.
        runners: String,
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
    if let Some((class, runners)) = offline_class(http, target, &wanted) {
        let _ = writeln!(
            log,
            "::error::dispatch: not dispatching {}: runner offline: {runners} (the {} runner; the server lists it offline). Nothing would finish: bring it back online (Gitea's Actions settings, or the machine), then dispatch again.",
            req.workflow,
            class.name()
        );
        return Ok(Dispatched::RunnerOffline { runners });
    }
    if !super::role::of_dispatch(&req.git_ref, req.landing).goes_first() {
        match yield_to_trains(http, target, req, &Classified { classes: &wanted, read }, clock, log, health)? {
            Ok(yielded) => waited = yielded,
            Err(ended) => return Ok(ended),
        }
    }
    log_in_flight(http, target, &req.workflow, &wanted, read, log);
    after_quiet_window(req, clock, log)?;
    send(http, target, req, waited, log)
}

/// The other unfinished runs whose workflow file uses a single-machine class that `wanted` names, as `<id> (<workflow>, <status>) on
/// <classes>`, newest first; a workflow file that is not in this checkout cannot be classified and is not listed. `Err`: the run list
/// could not be read.
pub fn in_flight(client: &mut Client<'_>, wanted: &BTreeSet<RunnerClass>, read: ReadWorkflow<'_>) -> Result<Vec<String>, String> {
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    Ok(unfinished_runs(client)?
        .iter()
        .filter_map(|run| {
            let theirs = classes_of(run.workflow(), read).ok()?;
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
        let _ = writeln!(log, "dispatch: {workflow} uses no single-machine runner (Linux only)");
        return;
    }
    let classes = wanted.iter().map(|c| c.name()).collect::<Vec<_>>().join(" and ");
    let mut client = Client::new(http, target.server, target.repo, target.token);
    match in_flight(&mut client, wanted, read) {
        Ok(runs) if runs.is_empty() => {
            let _ = writeln!(log, "dispatch: {workflow}: no other run is in flight on {classes}");
        }
        Ok(runs) => {
            let _ = writeln!(
                log,
                "dispatch: {workflow}: {} other run(s) in flight on {classes}: {}; not waiting, the runner queues its own jobs",
                runs.len(),
                runs.join(", ")
            );
        }
        Err(e) => {
            let _ = writeln!(
                log,
                "::warning::dispatch: {workflow}: the runs in flight on {classes} could not be read ({e}); dispatching without the list"
            );
        }
    }
}

/// Waits while a `train/*` run of `req.workflow` is queued or running ([`TrainFirstProbe`]). `Ok(Ok(waited))`: none is left, after
/// `waited`; `Ok(Err(ended))`: the dispatch ends without sending (a train held it for `--max`, or Gitea was down), the `::error::`
/// already logged; `Err`: the run list could not be read. `./dev ci dispatch --trial` asks this before it pushes the trial ref, so a
/// trial that never gets its turn leaves nothing on origin; [`run`] asks again right before it sends (a train may have come since).
pub fn yield_to_trains(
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
    let mut probe = TrainFirstProbe {
        client: &mut client,
        workflow: req.workflow.clone(),
        wanted: wanted.clone(),
        read,
        local: &req.local_landing,
        behind: None,
        behind_last: None,
    };
    match wait_held(&mut probe, health.as_deref_mut(), clock, req.max, req.interval, log) {
        // The wait's own time (the clock also counts a health hold before it); a class wait later reports the clock's total.
        Outcome::Done { .. } => {
            let waited = clock.elapsed() - before;
            if let Some(who) = &probe.behind {
                let last = probe.behind_last.as_deref().filter(|l| l != who);
                let _ = writeln!(
                    log,
                    "dispatch: {} waited {} behind {who}{}",
                    req.workflow,
                    fmt_duration(waited),
                    last.map(|l| format!(", last behind {l}")).unwrap_or_default()
                );
            }
            Ok(Ok(waited))
        }
        Outcome::TimedOut { .. } if health.as_deref().is_some_and(|h| !h.down_now().is_empty()) => {
            Ok(Err(service_down(&req.workflow, health.as_deref(), req.max, log)))
        }
        Outcome::TimedOut { last, max } => {
            let _ = writeln!(
                log,
                "::error::dispatch: not dispatching {} on {}: {last} after {} (--max). Next: {}.",
                req.workflow,
                req.git_ref,
                fmt_duration(max),
                probe.next_step()
            );
            Ok(Err(Dispatched::StillBusy { last }))
        }
        Outcome::Broken { error, .. } => Err(format!("the run list could not be read: {error}")),
        Outcome::Failed { detail, .. } => Err(detail),
    }
}

/// The landing or rule-54 run (or the landing on this machine) that holds a runner `workflow` uses on `os`, as words; `None` when no one
/// does. What a stress run beside the whole suite yields to once it is on the runner (decision 851): the same holders a dispatch waits for
/// before it sends ([`TrainFirstProbe`]), asked again while the run runs. `Err`: the run list could not be read.
pub fn landing_holds(
    http: &mut dyn Http,
    target: &Target<'_>,
    workflow: &str,
    os: &str,
    read: ReadWorkflow<'_>,
    local: &LocalLanding,
) -> Result<Option<String>, String> {
    let wanted = classes_for(workflow, read, Some(os))?;
    let mut client = Client::new(http, target.server, target.repo, target.token);
    let mut probe = TrainFirstProbe {
        client: &mut client,
        workflow: workflow.to_string(),
        wanted,
        read,
        local,
        behind: None,
        behind_last: None,
    };
    Ok(match probe.poll()? {
        Poll::Pending(line) => Some(line),
        _ => None,
    })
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
pub fn request_classes(req: &Request, read: ReadWorkflow<'_>) -> Result<BTreeSet<RunnerClass>, String> {
    let os = req.inputs.iter().find(|(k, _)| k == "os").map(|(_, v)| v.as_str());
    classes_for(&req.workflow, read, os)
}

/// A dispatch that asked for the nightly's quiet window ([`Request::quiet`]) and falls in it waits until it ends (user decision 390), on
/// the queue's own wait ([`super::dispatch_queue::wait_quiet_window`]): its `--max` counts from the dispatch, not from this wait.
fn after_quiet_window(req: &Request, clock: &mut dyn Clock, log: &mut dyn Write) -> Result<(), String> {
    let Some(quiet) = &req.quiet else { return Ok(()) };
    super::dispatch_queue::wait_quiet_window(quiet, clock, crate::throttle::WAIT_BACKSTOP, req.interval, log)
        .map(|_| ())
        .map_err(|e| format!("not dispatching {} on {}: {e}", req.workflow, req.git_ref))
}

/// The `::error::` of a dispatch that held for `--max` while a service was down, and its outcome.
fn service_down(workflow: &str, health: Option<&Health<'_>>, max: Duration, log: &mut dyn Write) -> Dispatched {
    let last = health.map(|h| h.down_now().join("; ")).unwrap_or_default();
    let next = health.and_then(Health::next_step).unwrap_or_else(|| "run the command again".into());
    let _ = writeln!(
        log,
        "::error::dispatch: not dispatching {workflow}: {last} for the whole --max ({}). Next: {next}.",
        fmt_duration(max)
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
    // The last look before the POST: the wait above may have ended hours after the dispatch began.
    if let Some(q) = req.quiet
        && let Some(why) = q.refusal()
    {
        return Err(format!("not dispatching {} on {}: {why}", req.workflow, req.git_ref));
    }
    http.post_json(&url, target.token, &json!({"ref": req.git_ref, "inputs": inputs}))?;
    let _ = writeln!(
        log,
        "dispatch: dispatched {} on {} after waiting {}",
        req.workflow,
        req.git_ref,
        fmt_duration(waited)
    );
    Ok(Dispatched::Yes { waited })
}

/// The branch prefix of `./dev ci rule54`'s throwaway refs (`throwaway/rule54-<train>-<tip>-<apps>`, [`super::rule54::throwaway_ref`]).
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
/// a failed-only round without reading logs (guard 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunKind {
    /// No `base`, `since_run`, `os` or `app`: the whole plan of the ref (a train's landing run).
    Full,
    /// A failed-only round (`since_run=<run>`, ER-10).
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
    read(workflow)
        .and_then(|text| triggers(&text).ok())
        .is_some_and(|t| t.takes_input(DISPATCH_ID))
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

/// How long [`find_run`] looks for the run a dispatch made: the server lists a dispatched run within seconds.
pub const FIND_MAX: Duration = Duration::from_secs(120);
/// How often [`find_run`] looks.
pub const FIND_INTERVAL: Duration = Duration::from_secs(1);
/// How long failed looks go on before [`find_run`] gives up (five looks at the old five-second interval): by time, so a faster poll
/// does not end the search sooner on a 429 or a page that is not JSON.
pub const FIND_ERROR_WINDOW: Duration = Duration::from_secs(20);

/// Looks for the run whose title carries exactly `id` among the newest dispatch runs of `workflow`.
struct RunFinder<'a, 'b> {
    client: &'a mut Client<'b>,
    workflow: &'a str,
    id: &'a str,
    found: Option<u64>,
}

impl Probe for RunFinder<'_, '_> {
    fn describe(&self) -> String {
        format!("the run of {} with dispatch id {}", self.workflow, self.id)
    }
    fn poll(&mut self) -> Result<Poll, String> {
        let page = self.client.runs_page_where(1, "event=workflow_dispatch")?;
        let ids: Vec<u64> = page
            .runs
            .iter()
            .filter(|r| r.workflow() == self.workflow && DispatchTag::of_title(&r.title).is_some_and(|t| t.id == self.id))
            .map(|r| r.id)
            .collect();
        Ok(match ids.as_slice() {
            [] => Poll::Pending(format!("no run of {} shows dispatch id {} yet", self.workflow, self.id)),
            [one] => {
                self.found = Some(*one);
                Poll::Done(format!("run {one}"))
            }
            many => Poll::Failed(format!("runs {many:?} all show dispatch id {}: the token is not unique", self.id)),
        })
    }
    fn policy(&self) -> crate::wait::Policy {
        crate::wait::Policy::count_within(FIND_ERROR_WINDOW)
    }
    fn next_step(&self) -> String {
        format!(
            "find the run in Gitea's Actions list by its title `[dispatch {}]`; do not dispatch again (the dispatch was sent)",
            self.id
        )
    }
    fn take_notes(&mut self) -> Vec<String> {
        Vec::new()
    }
}

/// The run a dispatch made, found by its exact token (guard A6): `Ok(Some(id))`, `Ok(None)` when no listed run showed it within
/// `max` (the dispatch was sent; it is never sent again), `Err` when the list could not be read or two runs show the token.
#[allow(clippy::too_many_arguments)]
pub fn find_run(
    http: &mut dyn Http,
    target: &Target<'_>,
    workflow: &str,
    id: &str,
    clock: &mut dyn Clock,
    max: Duration,
    interval: Duration,
    log: &mut dyn Write,
) -> Result<Option<u64>, String> {
    let mut client = Client::new(http, target.server, target.repo, target.token);
    let mut probe = RunFinder {
        client: &mut client,
        workflow,
        id,
        found: None,
    };
    match wait_for(&mut probe, clock, max, interval, log) {
        Outcome::Done { .. } => Ok(probe.found),
        Outcome::TimedOut { .. } => Ok(None),
        Outcome::Broken { error, .. } => Err(format!("the run list could not be read: {error}")),
        Outcome::Failed { detail, .. } => Err(detail),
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
            "bench.yml" => Some(include_str!("../../../../.gitea/workflows/debrief-bench.yml").into()),
            "debrief.yml" => Some(include_str!("../../../../.gitea/workflows/debrief.yml").into()),
            _ => None,
        }
    }

    fn request(wf: &str, max: &str) -> Request {
        parse_request(wf, "main", &["gates=on".to_string()], max, Some("15s"), LocalLanding::none()).unwrap()
    }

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
        assert_eq!(r.unwrap(), Dispatched::Yes { waited: Duration::ZERO }, "{log}");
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

    /// User decision 393: a workflow that needs a runner class whose runners are all offline says so up front, naming the runner, and
    /// sends nothing, instead of waiting behind queued jobs.
    #[test]
    fn a_dispatch_for_a_runner_class_that_is_offline_names_the_runner_and_sends_nothing() {
        let mut http = Script::new(vec![runs(&[])]);
        http.runners = Some(runners_listing("offline"));
        let (r, log, t) = go(&mut http, "matrix.yml", "10m");
        assert_eq!(r.unwrap(), Dispatched::RunnerOffline { runners: "win-1".into() }, "{log}");
        assert!(log.contains("runner offline: win-1") && log.contains("Windows"), "{log}");
        assert!(!log.contains("secret-token"));
        assert!(http.posts.is_empty() && t == Duration::ZERO, "nothing sent, nothing waited: {log}");
        // A Mac workflow is unaffected by the Windows runner.
        let mut mac = Script::new(vec![runs(&[]), runs(&[])]);
        mac.runners = Some(runners_listing("offline"));
        assert!(matches!(go(&mut mac, "mac.yml", "10m").0.unwrap(), Dispatched::Yes { .. }));
    }

    /// Positive control (ER-33): an online runner, a runner list that cannot be read and a class with no runner at all never stop a
    /// dispatch; only a runner the server lists as offline does.
    #[test]
    fn a_runner_that_is_online_or_unknown_never_stops_a_dispatch() {
        let mut online = Script::new(vec![runs(&[]), runs(&[])]);
        online.runners = Some(runners_listing("online"));
        assert!(matches!(go(&mut online, "matrix.yml", "10m").0.unwrap(), Dispatched::Yes { .. }));
        let mut unreadable = Script::new(vec![runs(&[]), runs(&[])]);
        assert!(matches!(
            go(&mut unreadable, "matrix.yml", "10m").0.unwrap(),
            Dispatched::Yes { .. }
        ));
        let mut no_windows = Script::new(vec![runs(&[]), runs(&[])]);
        no_windows.runners =
            Some(json!({"runners": [{"id": 31, "name": "linux-1", "status": "online", "labels": [{"name": "ubuntu-latest"}]}]}));
        assert!(matches!(
            go(&mut no_windows, "matrix.yml", "10m").0.unwrap(),
            Dispatched::Yes { .. }
        ));
    }

    #[test]
    fn a_dispatch_does_not_wait_for_another_run_on_its_runner_class_and_logs_the_run_in_flight() {
        // Decision 783: runs 7960 (mac.yml, running) and 7961 (mac2.yml, queued) hold the Mac runner for ever; the dispatch still goes at once.
        let mut http = Script::new(vec![runs(&[(7960, "mac.yml", "in_progress"), (7961, "mac2.yml", "queued")])]);
        let (r, log, t) = go(&mut http, "mac.yml", "1m");
        assert_eq!(r.unwrap(), Dispatched::Yes { waited: Duration::ZERO }, "{log}");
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
    fn a_run_of_another_class_or_a_finished_one_is_not_in_flight_and_a_linux_workflow_reads_no_list() {
        let mut http = Script::new(vec![runs(&[(1, "mac.yml", "completed"), (2, "linux.yml", "in_progress")])]);
        let (r, log, _) = go(&mut http, "mac.yml", "1m");
        assert_eq!(r.unwrap(), Dispatched::Yes { waited: Duration::ZERO });
        assert!(log.contains("no other run is in flight on macOS"), "{log}");
        let mut http = Script::new(vec![runs(&[(7967, "mac.yml", "in_progress")])]);
        let (r, log, t) = go(&mut http, "linux.yml", "1m");
        assert_eq!(r.unwrap(), Dispatched::Yes { waited: Duration::ZERO });
        assert_eq!(t, Duration::ZERO);
        assert_eq!(http.gets, 1, "only the one look for a train run: {log}");
        assert!(log.contains("uses no single-machine runner"), "{log}");
    }

    fn go_ref(http: &mut Script, wf: &str, git_ref: &str) -> (Result<Dispatched, String>, String) {
        let (mut clock, mut log) = (FakeClock(Duration::ZERO), Vec::new());
        let req = parse_request(wf, git_ref, &[], "10m", Some("15s"), LocalLanding::none()).unwrap();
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

    /// Review P1 (user decision 305): the quiet window is asked right before the POST, after the wait for a runner. A run expected to take a
    /// whole day always meets the window, so the refusal does not depend on the clock; one with no expected time (every other caller) sends.
    #[test]
    fn a_dispatch_that_asks_the_quiet_window_is_refused_right_before_its_post_and_posts_nothing() {
        let (mut clock, mut log) = (FakeClock(Duration::ZERO), Vec::new());
        let target = Target {
            server: SERVER,
            repo: REPO,
            token: "secret-token",
        };
        let mut req = parse_request("mac.yml", "train/2026-11-15-12", &[], "10m", Some("15s"), LocalLanding::none()).unwrap();
        req.quiet = Some(crate::ci_runs::rule54::window::Quiet {
            expected: 24 * 60,
            now: || 21 * 60 + 8,
        });
        let mut http = Script::new(vec![runs(&[])]);
        #[expect(clippy::disallowed_methods, reason = "the tests of the raw dispatch itself")]
        let r = run(&mut http, &target, &req, &files, &mut clock, &mut log, None);
        let why = r.expect_err("refused before the POST");
        assert!(why.contains("not dispatching mac.yml") && why.contains("quiet window"), "{why}");
        assert!(http.posts.is_empty(), "nothing was posted: {:?}", http.posts);
        // Positive control: without the request for it the same dispatch sends.
        req.quiet = None;
        let mut http = Script::new(vec![runs(&[])]);
        #[expect(clippy::disallowed_methods, reason = "the tests of the raw dispatch itself")]
        let r = run(&mut http, &target, &req, &files, &mut clock, &mut log, None);
        assert!(matches!(r, Ok(Dispatched::Yes { .. })), "{r:?}");
        assert_eq!(http.posts.len(), 1);
    }

    thread_local! {
        /// The wall time of the quiet-window test, UTC minute of the day, moved only by its clock's sleeps (decision 358: the real clock is never read).
        static WALL: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    /// A clock whose sleeps move its elapsed time and the wall minute.
    struct WallClock(Duration, u32);
    impl Clock for WallClock {
        fn elapsed(&self) -> Duration {
            self.0
        }
        fn sleep(&mut self, d: Duration) {
            self.0 += d;
            let minute = (u64::from(self.1) + self.0.as_secs() / 60) % 1440;
            WALL.with(|w| w.set(minute as u32));
        }
    }

    /// User decision 390: a dispatch that falls in the quiet window queues until it ends and is then sent, not refused; its `--max` (1 min here)
    /// counts from the dispatch, so a wait of 1 h 45 min before it never ends the dispatch.
    #[test]
    fn a_dispatch_in_the_quiet_window_waits_for_its_end_and_its_max_does_not_count_the_wait() {
        let start = 20 * 60 + 45;
        WALL.with(|w| w.set(start));
        let mut clock = WallClock(Duration::ZERO, start);
        let mut log = Vec::new();
        let mut req = parse_request("mac.yml", "train/2026-11-15-12", &[], "1m", Some("15s"), LocalLanding::none()).unwrap();
        req.quiet = Some(crate::ci_runs::rule54::window::Quiet {
            expected: 60,
            now: || WALL.with(std::cell::Cell::get),
        });
        let mut http = Script::new(vec![runs(&[])]);
        let target = Target {
            server: SERVER,
            repo: REPO,
            token: "secret-token",
        };
        #[expect(clippy::disallowed_methods, reason = "the tests of the raw dispatch itself")]
        let r = run(&mut http, &target, &req, &files, &mut clock, &mut log, None);
        let log = String::from_utf8(log).unwrap();
        assert!(matches!(r, Ok(Dispatched::Yes { .. })), "{r:?}\n{log}");
        assert_eq!(http.posts.len(), 1, "sent once, after the window");
        assert!(log.contains("waiting: quiet window until 22:30 UTC"), "{log}");
        assert!(clock.0 >= Duration::from_secs(105 * 60), "it waited the window out: {:?}", clock.0);
        assert_eq!(WALL.with(std::cell::Cell::get), 22 * 60 + 30);
    }

    fn train_run(id: u64, wf: &str, status: &str) -> Value {
        json!({"total_count": 1, "workflow_runs": [{
            "id": id, "path": format!("{wf}@refs/heads/train/2026-11-27-y"), "status": status, "event": "workflow_dispatch"
        }]})
    }

    #[test]
    fn a_trial_waits_while_a_train_run_of_its_workflow_is_queued() {
        // Run 9247 (a trial) took d-gtr9's slots while train run 9248 queued: the trial yields, then dispatches.
        let mut http = Script::new(vec![train_run(9248, "linux.yml", "queued"), runs(&[])]);
        let (r, log) = go_ref(&mut http, "linux.yml", "refs/heads/trial/fix/x");
        match r.unwrap() {
            Dispatched::Yes { waited } => assert!(waited >= Duration::from_secs(15), "{waited:?}\n{log}"),
            other => panic!("{other:?}\n{log}"),
        }
        assert!(log.contains("waiting for the landing run of linux.yml to finish"), "{log}");
        assert_eq!(http.posts.len(), 1);
    }

    #[test]
    fn a_trial_that_never_gets_the_train_out_ends_with_an_error_naming_the_train_run() {
        // Positive control: the train run stays, so the trial is not sent and the error names the run.
        let mut http = Script::new(vec![train_run(9248, "linux.yml", "in_progress")]);
        let (r, log) = go_ref(&mut http, "linux.yml", "refs/heads/trial/fix/x");
        assert!(matches!(r.unwrap(), Dispatched::StillBusy { .. }), "{log}");
        assert!(
            log.contains("::error::dispatch: not dispatching linux.yml") && log.contains("landing run 9248"),
            "{log}"
        );
        assert!(http.posts.is_empty(), "nothing is dispatched while the train runs");
    }

    #[test]
    fn the_train_wait_alone_sends_nothing_so_a_trial_can_wait_before_it_pushes_its_ref() {
        let req = parse_request("linux.yml", "trial/fix/x", &[], "1m", Some("15s"), LocalLanding::none()).unwrap();
        let target = Target {
            server: SERVER,
            repo: REPO,
            token: "secret-token",
        };
        let ask = |http: &mut Script| {
            let (mut clock, mut log) = (FakeClock(Duration::ZERO), Vec::new());
            let r = yield_to_trains(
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
        let mut held = Script::new(vec![train_run(9248, "linux.yml", "queued")]);
        let (r, log) = ask(&mut held);
        assert!(matches!(r, Ok(Err(Dispatched::StillBusy { .. }))), "{log}");
        assert!(log.contains("landing run 9248") && held.posts.is_empty(), "{log}");
        // Positive control: with the train run gone it is free at once and still sends nothing.
        let mut free = Script::new(vec![runs(&[])]);
        let (r, _) = ask(&mut free);
        assert!(matches!(r, Ok(Ok(d)) if d.is_zero()));
        assert!(free.posts.is_empty());
    }

    #[test]
    fn a_train_never_waits_for_a_trial_and_a_trial_ignores_other_workflows() {
        // The train dispatches at once whatever non-train runs are going (positive control of the one-way rule) ...
        let trial = json!({"total_count": 1, "workflow_runs": [{
            "id": 9247, "path": "linux.yml@refs/heads/sync/m/abc", "status": "in_progress", "event": "workflow_dispatch"
        }]});
        let mut http = Script::new(vec![trial]);
        let (r, log) = go_ref(&mut http, "linux.yml", "train/2026-11-27-z");
        assert_eq!(r.unwrap(), Dispatched::Yes { waited: Duration::ZERO }, "{log}");
        assert_eq!(http.gets, 0, "a train asks nothing about trials: {log}");
        // ... and a train run of ANOTHER workflow does not hold a trial.
        let mut http = Script::new(vec![train_run(9249, "mac.yml", "queued")]);
        let (r, log) = go_ref(&mut http, "linux.yml", "refs/heads/trial/fix/x");
        assert_eq!(r.unwrap(), Dispatched::Yes { waited: Duration::ZERO }, "{log}");
    }

    /// A run on `git_ref` of workflow `wf`, as the run list shows it.
    fn run_of(id: u64, wf: &str, git_ref: &str, status: &str) -> Value {
        json!({"total_count": 1, "workflow_runs": [{
            "id": id, "path": format!("{wf}@{git_ref}"), "status": status, "event": "workflow_dispatch"
        }]})
    }

    /// 2026-12-22: two Windows stress runs held the one Windows runner for 35 minutes while a landing's jobs queued. A stress run (any
    /// workflow that uses the same single-machine class) now waits behind a landing that is queued or running; shape 1 of the fixture.
    #[test]
    fn a_stress_run_waits_for_a_landing_that_uses_the_same_single_machine_runner() {
        // The landing's workflow (planned.yml: macOS and Windows legs) is queued on a train ref; the stress workflow (matrix.yml) has a
        // Windows leg: it is not sent, and the log names the run it waits behind.
        let mut http = Script::new(vec![run_of(11400, "planned.yml", "refs/heads/train/2026-12-22-a", "queued")]);
        let (r, log) = go_ref(&mut http, "matrix.yml", "refs/heads/run-test/x");
        assert!(matches!(r.unwrap(), Dispatched::StillBusy { .. }), "{log}");
        assert!(log.contains("landing run 11400") && log.contains("planned.yml"), "{log}");
        assert!(http.posts.is_empty(), "nothing is dispatched while the landing holds the runner");
        // Positive control: once the landing is gone the same stress run goes, and says how long it waited and behind which run.
        let mut http = Script::new(vec![
            run_of(11400, "planned.yml", "refs/heads/train/2026-12-22-a", "in_progress"),
            runs(&[]),
        ]);
        let (r, log) = go_ref(&mut http, "matrix.yml", "refs/heads/run-test/x");
        assert!(
            matches!(r.unwrap(), Dispatched::Yes { waited } if waited >= Duration::from_secs(15)),
            "{log}"
        );
        assert!(
            log.contains("matrix.yml waited") && log.contains("behind") && log.contains("run 11400"),
            "{log}"
        );
        assert_eq!(http.posts.len(), 1);
    }

    /// Shape 2: only stress is running, so the landing goes at once and asks nothing; a Linux-only run ignores a landing on other runners.
    #[test]
    fn a_landing_never_waits_for_stress_and_a_run_on_other_runners_ignores_a_landing() {
        let mut http = Script::new(vec![run_of(11401, "matrix.yml", "refs/heads/run-test/x", "in_progress")]);
        let (r, log) = go_ref(&mut http, "planned.yml", "train/2026-12-22-b");
        assert_eq!(r.unwrap(), Dispatched::Yes { waited: Duration::ZERO }, "{log}");
        assert!(
            log.contains("not waiting") && log.contains("11401"),
            "it only logs the stress run in flight: {log}"
        );
        // A Linux-only workflow shares no single-machine class with the landing: it goes at once.
        let mut http = Script::new(vec![run_of(11400, "planned.yml", "refs/heads/train/2026-12-22-a", "queued")]);
        let (r, log) = go_ref(&mut http, "linux.yml", "refs/heads/run-test/x");
        assert_eq!(r.unwrap(), Dispatched::Yes { waited: Duration::ZERO }, "{log}");
    }

    /// A `run-test` dispatch picks its runner from its `os` input: a Linux one shares no class with a landing and goes at once; a Windows
    /// one waits; a workflow that does not read `inputs.os` keeps all its classes even when an `os` is sent.
    #[test]
    fn a_stress_runs_classes_come_from_its_os_input() {
        let landing = || Script::new(vec![run_of(11400, "planned.yml", "refs/heads/train/2026-12-22-a", "queued")]);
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
            let r = yield_to_trains(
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
        assert!(matches!(r, Ok(Err(Dispatched::StillBusy { .. }))), "a Windows one does: {log}");
        let (r, log) = go_os(&mut landing(), "matrix.yml", "linux");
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
        let r = yield_to_trains(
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
        let (r, log) = yield_local(&mut http, "matrix.yml", None, Landing::Running("fix/a feat/b".into()));
        assert!(matches!(r, Ok(Err(Dispatched::StillBusy { .. }))), "{log}");
        assert!(log.contains("landing fix/a feat/b (local)"), "{log}");
        assert!(http.posts.is_empty());
        // Control: the same dispatch with no landing and an empty list goes at once.
        let (r, log) = yield_local(&mut Script::new(vec![runs(&[])]), "matrix.yml", None, Landing::None);
        assert!(matches!(r, Ok(Ok(d)) if d.is_zero()), "{log}");
        // A lock that cannot be read counts as a landing (fail closed) and says why.
        let (r, log) = yield_local(
            &mut Script::new(vec![runs(&[])]),
            "matrix.yml",
            None,
            Landing::Unreadable("file locking is not supported".into()),
        );
        assert!(matches!(r, Ok(Err(Dispatched::StillBusy { .. }))), "{log}");
        assert!(log.contains("could not be ruled out: file locking is not supported"), "{log}");
        // A dispatch that shares no single-machine class with a landing (a Linux stress run, a Linux-only workflow) takes nothing from it.
        let (r, log) = yield_local(
            &mut Script::new(vec![runs(&[])]),
            "osinput.yml",
            Some("linux"),
            Landing::Running("fix/a".into()),
        );
        assert!(matches!(r, Ok(Ok(d)) if d.is_zero()), "{log}");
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
        let mut req = parse_request("matrix.yml", "refs/heads/run-test/x", &[], "5m", Some("15s"), LocalLanding::none()).unwrap();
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
        let r = yield_to_trains(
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
        let mut http = Script::new(vec![run_of(11500, "gone.yml", "refs/heads/train/2026-12-22-c", "queued")]);
        let (r, log) = go_ref(&mut http, "matrix.yml", "refs/heads/run-test/x");
        assert!(matches!(r.unwrap(), Dispatched::StillBusy { .. }), "{log}");
        assert!(log.contains("run 11500") && log.contains("its workflow could not be read"), "{log}");
        assert!(http.posts.is_empty());
        // mac.yml is macOS only, matrix.yml is Windows (and Linux) only: no shared class, so the stress run goes.
        let mut http = Script::new(vec![run_of(11501, "mac.yml", "refs/heads/train/2026-12-22-c", "queued")]);
        let (r, log) = go_ref(&mut http, "matrix.yml", "refs/heads/run-test/x");
        assert_eq!(r.unwrap(), Dispatched::Yes { waited: Duration::ZERO }, "{log}");
    }

    /// A stress run under load asks the landings again while it runs (decision 851): a landing on the runner its `os` uses holds it, one
    /// on other runners and an empty list do not (the controls), and the local landing lock holds it too.
    #[test]
    fn a_stress_run_under_load_sees_a_landing_on_its_runner_only() {
        let target = Target {
            server: SERVER,
            repo: REPO,
            token: "secret-token",
        };
        let ask =
            |http: &mut Script, os: &str, local: &LocalLanding| landing_holds(http, &target, "osinput.yml", os, &files, local).unwrap();
        let landing = || Script::new(vec![run_of(11700, "planned.yml", "refs/heads/train/2026-12-22-f", "in_progress")]);
        let held = ask(&mut landing(), "windows", &LocalLanding::none());
        assert!(held.is_some_and(|w| w.contains("run 11700") && w.contains("goes first")));
        assert_eq!(
            ask(&mut landing(), "linux", &LocalLanding::none()),
            None,
            "a Linux run shares no runner with it"
        );
        assert_eq!(
            ask(&mut Script::new(vec![runs(&[])]), "windows", &LocalLanding::none()),
            None,
            "no landing, no hold"
        );
        let local = LocalLanding::new(|| Landing::Running("fix/a".into()));
        let held = ask(&mut Script::new(vec![runs(&[])]), "windows", &local);
        assert!(held.is_some_and(|w| w.contains("fix/a")), "the landing on this machine holds it");
    }

    /// The wait names the first and the last run it was behind.
    #[test]
    fn the_wait_log_names_the_first_and_the_last_run_it_waited_behind() {
        let mut http = Script::new(vec![
            run_of(11600, "planned.yml", "refs/heads/train/2026-12-22-d", "in_progress"),
            run_of(11601, "planned.yml", "refs/heads/train/2026-12-22-e", "queued"),
            runs(&[]),
        ]);
        let (r, log) = go_ref(&mut http, "matrix.yml", "refs/heads/run-test/x");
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
                matches!(r, Ok(Dispatched::Yes { waited }) if waited.is_zero()),
                "{git_ref}: {r:?}\n{log}"
            );
            assert_eq!(http.posts.len(), 1, "{git_ref}: {log}");
        }
        // Control: the same dispatch from a stress run's ref does wait for that lock.
        let mut http = Script::new(vec![runs(&[])]);
        let (mut clock, mut log) = (FakeClock(Duration::ZERO), Vec::new());
        let local = LocalLanding::new(|| Landing::Running("fix/a".into()));
        let req = parse_request("matrix.yml", "refs/heads/run-test/x", &[], "1m", Some("15s"), local).unwrap();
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
        // debrief.yml has a matrix with all three OS and a macos-latest job.
        assert_eq!(c("debrief.yml"), BTreeSet::from([RunnerClass::Macos, RunnerClass::Windows]));
    }

    #[test]
    fn every_workflow_of_the_repository_is_read_by_the_job_model() {
        // ci.yml's planned `crate` and `paddock-dev` legs reach the Mac and Windows runners (run 9248: no class was found).
        let read = |n: &str| std::fs::read_to_string(repo_root().join(".gitea/workflows").join(n)).ok();
        assert_eq!(
            classes_of("ci.yml", &read).unwrap(),
            BTreeSet::from([RunnerClass::Macos, RunnerClass::Windows])
        );
        for e in std::fs::read_dir(repo_root().join(".gitea/workflows")).unwrap() {
            let name = e.unwrap().file_name().to_string_lossy().to_string();
            if name.ends_with(".yml") {
                classes_of(&name, &read).unwrap_or_else(|e| panic!("{name}: {e}"));
            }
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
            "id": id, "path": format!("{wf}@refs/heads/train/t"), "status": "queued", "event": "workflow_dispatch",
            "display_title": title
        })).collect::<Vec<_>>()})
    }

    fn find(http: &mut Script, id: &str) -> (Result<Option<u64>, String>, Duration) {
        let mut clock = FakeClock(Duration::ZERO);
        let target = Target {
            server: SERVER,
            repo: REPO,
            token: "secret-token",
        };
        let r = find_run(http, &target, "ci.yml", id, &mut clock, FIND_MAX, FIND_INTERVAL, &mut Vec::new());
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
        assert_eq!(r.unwrap(), Some(9000));
        assert_eq!(t, FIND_INTERVAL, "found on the second look");
        // Positive control: when no run shows the token the finder never takes the newest run; it ends at its limit with none.
        let mut http = Script::new(vec![titled(&[(9002, "ci.yml", &format!("ci [dispatch {other}]"))])]);
        let (r, t) = find(&mut http, mine);
        assert_eq!(r.unwrap(), None);
        assert!(t >= FIND_MAX);
        // Another workflow's run with the token does not count, and two runs with it are an error, not a pick.
        let mut http = Script::new(vec![titled(&[(9003, "debrief.yml", &format!("debrief [dispatch {mine}]"))])]);
        assert_eq!(find(&mut http, mine).0.unwrap(), None);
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
        for wf in [
            "ci.yml",
            "debrief.yml",
            "dyno-release.yml",
            "pitcrew-release.yml",
            "pitwall-release.yml",
            "spotter-release.yml",
            "shell-demo-release.yml",
            "workbench-demo-release.yml",
        ] {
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
        list: Value,
        looks: usize,
    }
    impl Http for FailsThenAnswers {
        fn get_json(&mut self, _url: &str, _token: &str) -> Result<Value, String> {
            self.looks += 1;
            if self.looks <= self.fails {
                return Err("curl exited with 22: The requested URL returned error: 429".into());
            }
            Ok(self.list.clone())
        }
    }

    /// The search polls every second, so five failed looks must not end it after four seconds as they did at five: it waits the errors
    /// out by time (`FIND_ERROR_WINDOW`), and gives up only when they last that long.
    #[test]
    fn the_run_search_tolerates_errors_by_time_not_by_the_number_of_looks() {
        let mine = "0123456789abcdef.full";
        let list = titled(&[(9000, "ci.yml", &format!("ci [dispatch {mine}]"))]);
        let target = Target {
            server: SERVER,
            repo: REPO,
            token: "secret-token",
        };
        let at = |http: &mut FailsThenAnswers| {
            let mut clock = FakeClock(Duration::ZERO);
            let r = find_run(http, &target, "ci.yml", mine, &mut clock, FIND_MAX, FIND_INTERVAL, &mut Vec::new());
            (r, clock.0)
        };
        // Eight failed looks in a row (eight seconds): still found.
        let mut http = FailsThenAnswers {
            fails: 8,
            list: list.clone(),
            looks: 0,
        };
        let (r, t) = at(&mut http);
        assert_eq!(r.unwrap(), Some(9000), "errors for 8 s are waited out");
        assert_eq!(t, Duration::from_secs(8));
        // A lasting error ends the search, no sooner than the window.
        let mut http = FailsThenAnswers {
            fails: usize::MAX,
            list,
            looks: 0,
        };
        let (r, t) = at(&mut http);
        assert!(r.unwrap_err().contains("could not be read"));
        assert!(t >= FIND_ERROR_WINDOW, "gave up after {t:?}, before the window");
    }
}
