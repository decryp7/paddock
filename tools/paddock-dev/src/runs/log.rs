// ci-runs-reader: shows what a run printed, why its jobs are red and what they started; no pass/fail verdict on a commit
//! `./dev runs log`: what a run said. All lines of its jobs in the order of time with the landing's own steps and its commands on this
//! machine between them, or only why it is red, or the programs its steps started, or the new lines of a run that is still going.
//!
//! It stores nothing and judges nothing: the red jobs are the server's, the reason is the one reader's ([`whole_error`]), the failed tests too
//! ([`logfind`]). What cannot be read stands in the answer as "not measured" (ER-33).

use super::landing_events::{self, LandingSpan};
use super::machines::{self, AtRed, JobOn, RedTest};
use super::model::{Micros, human};
use super::programs::{self, JobPrograms};
use super::reused;
use super::seen;
use super::warnings;
use crate::ci_runs::client::{ArtifactInfo, Client, JobTimes, ListedJob, TimedJob};
use crate::ci_runs::infra::{Classifier, Fault};
use crate::ci_runs::job_record::{ARTIFACT_PREFIX, MAX_ARTIFACT_BYTES, record_step_ran, slug, steps_in_log};
use crate::ci_runs::{
    logfind,
    step::looks::{Blinds, blinds},
    step_log::{self, FirstError, StepSpan, exit_line, not_measured, script_group, step_lines, whole_error},
};
use crate::job_outcome::JobOutcome;
use crate::log_text::plain;
use crate::looked::Looked;
use crate::nextest_log;
use paddock_cli::outcome::Measured;
use paddock_run::capture::logs_of;
use paddock_run::programs::Unread;
use paddock_run::timefmt::{rfc3339_micros, stamp_text};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// How many failed tests of a job are named; the rest are counted.
const TESTS: usize = 20;
/// How many tests of a job that could not look are named; the rest are counted, and `--json` has them all.
const BLIND: usize = 60;
/// How many of the last lines of a running job are shown when the following begins.
const LAST: usize = 10;

/// A log's lines with their times; a line without one belongs to the line before it.
pub(super) fn stamped(log: &str) -> Vec<(Micros, String)> {
    let mut at = 0;
    log.lines()
        .map(|l| {
            let stamp = l.split_once(' ').and_then(|(t, _)| crate::rfc3339::parse_ms(t));
            at = stamp.map_or(at, |ms| (ms * 1000.0).round() as Micros);
            (at, plain(l))
        })
        .collect()
}

/// The time of day in UTC, as the server's own log pages show it.
pub(super) fn clock(at: Micros) -> String {
    let text = rfc3339_micros(u64::try_from(at).unwrap_or(0));
    text.get(11..19).unwrap_or("").into()
}

/// The jobs of `all` that `wanted` names: a job's whole name, else every name that holds the text. All of them when nothing is wanted. `Err`
/// names the jobs there are.
fn chosen<'a, J>(all: &'a [J], name: impl Fn(&J) -> &str, wanted: &[String]) -> Result<Vec<&'a J>, String> {
    let mut keep = vec![wanted.is_empty(); all.len()];
    for w in wanted {
        let low = w.to_lowercase();
        let whole = all.iter().any(|j| name(j) == w);
        let mut any = false;
        for (j, k) in all.iter().zip(&mut keep) {
            let hit = if whole {
                name(j) == w
            } else {
                name(j).to_lowercase().contains(&low)
            };
            *k |= hit;
            any |= hit;
        }
        if !any {
            let names: Vec<&str> = all.iter().map(&name).collect();
            return Err(format!("no job of this run is called {w:?}. Its jobs: {}", names.join("; ")));
        }
    }
    Ok(all.iter().zip(keep).filter_map(|(j, k)| k.then_some(j)).collect())
}

fn jobs(c: &mut Client<'_>, run: u64) -> Result<Vec<TimedJob>, String> {
    c.all_jobs(run)?.ok_or_else(|| "the server has no such run".into())
}

/// A landing on this machine.
pub struct Landing<'a> {
    /// The text of its event file.
    pub events: &'a str,
    /// The folder of the local run logs.
    pub runs: &'a Path,
}

impl Landing<'_> {
    /// The lines of `spans`, and of the commands on this machine that ran under this landing's id between them. What its event file cannot
    /// give stands at the first of them.
    fn lines(&self, spans: &[LandingSpan]) -> Vec<(Micros, String)> {
        let mut out = Vec::new();
        let damaged = landing_events::parse(self.events).damaged;
        if damaged > 0 {
            let more = landing_events::did_more(damaged);
            let Some(first) = spans.first() else {
                // says-none: it says that nothing is known, for without a step there is no time to look at
                let local = "which commands on this machine belong to it is not known: no step of it, and so no time, could be read";
                return vec![(0, format!("landing | {more}")), (0, format!("local | {local}"))];
            };
            out.push((first.start, format!("landing | {more}")));
        }
        for s in spans {
            out.push((s.start, format!("landing | {} begins", s.step)));
            if let Some(end) = s.end {
                // says-none: the end event itself was read
                let how = s.outcome.as_deref().unwrap_or("no result written");
                out.push((end, format!("landing | {}: {how} after {}", s.step, human(end - s.start))));
            }
        }
        let (Some(from), Some(to)) = (out.iter().map(|l| l.0).min(), out.iter().map(|l| l.0).max()) else {
            return out;
        };
        let stamp = |at: Micros| stamp_text(u64::try_from(at).unwrap_or(0));
        // A step that still runs starts more.
        let to = if spans.iter().any(|s| s.end.is_none()) { Micros::MAX } else { to };
        let Some(id) = landing_events::id(self.events) else {
            out.push((from, "local | not measured: the landing's events do not name its id".into()));
            return out;
        };
        match logs_of(self.runs, &id, &stamp(from), &stamp(to)) {
            Err(e) => out.push((from, format!("local | not measured: {} cannot be read: {e}", self.runs.display()))),
            Ok(all) if all.found.is_empty() => {
                let folder = Looked::at(Some(&all), "folder of run logs of this machine", "folders").without(all.unread.iter().cloned());
                out.push((from, format!("local | {}", folder.none(&format!("command with the id {id}")))));
            }
            Ok(all) => {
                if !all.unread.is_empty() {
                    let missed = Looked::default().without(all.unread).missed();
                    out.push((from, format!("local | whether more belong here is not measured{missed}")));
                }
                for l in all.found {
                    let at = super::watch::stamp(&l.stamp).unwrap_or(from);
                    out.push((at, format!("local | {} begins: {}", l.agent, l.path.display())));
                    out.extend(super::watch::again(&l.path).map(|c| (at, format!("local | {} again: {c}", l.agent))));
                    out.push(match l.end {
                        Err(why) => (at, format!("local | {}: whether it has ended is not measured: {why}", l.agent)),
                        Ok(Some(e)) => {
                            let ran = (e.seconds * 1e6) as Micros;
                            let hung = if e.hung { ", ended because it hung" } else { "" };
                            (at + ran, format!("local | {}: exit {} after {}{hung}", l.agent, e.exit, human(ran)))
                        }
                        // says-none: the whole log of the command was read
                        Ok(None) => (at, format!("local | {}: no end written (it still runs, or was killed)", l.agent)),
                    });
                }
            }
        }
        out
    }
}

/// By time. Lines of one time stay in the order they came in: a job's own order is never changed.
fn in_order(mut lines: Vec<(Micros, String)>) -> Vec<String> {
    lines.sort_by_key(|(at, _)| *at);
    lines.into_iter().map(|(at, l)| format!("{} {l}", clock(at))).collect()
}

/// What a landing did, its local commands included. A CI run it waited for has its own view.
pub fn landing(l: &Landing<'_>) -> Vec<String> {
    let mut out = l.lines(&landing_events::parse(l.events).spans);
    for (run, _, at) in landing_events::runs(l.events) {
        out.push((at, format!("landing | waits for CI run {run}: ./dev runs log {run}")));
    }
    in_order(out)
}

/// Every line the chosen jobs printed, by time, and what the landing that waited for the run did around it. `around` says why when nobody knows
/// whether one waited; that is a line of the answer then.
pub fn lines(c: &mut Client<'_>, run: u64, wanted: &[String], around: Result<Option<&Landing<'_>>, &str>) -> Result<Vec<String>, String> {
    let all = jobs(c, run)?;
    let of: BTreeMap<u64, &TimedJob> = chosen(&all, |j| &j.name, wanted)?
        .into_iter()
        .filter(|j| j.outcome != JobOutcome::Skipped && !j.is_caller())
        .map(|j| (j.id, j))
        .collect();
    let mut out: Vec<(Micros, String)> = Vec::new();
    if wanted.is_empty() {
        match around {
            Ok(None) => {}
            Ok(Some(l)) => out.extend(l.lines(&landing_events::for_run(l.events, run).spans)),
            Err(why) => {
                // says-none: it is the time of the first line, and without one there is no better place
                let first = of.values().filter_map(|j| j.start).reduce(f64::min).unwrap_or(0.0);
                out.push((
                    (first * 1000.0) as Micros,
                    format!("landing | whether one waited for this run is not known: {why}"),
                ));
            }
        }
    }
    let ids: Vec<u64> = of.keys().copied().collect();
    c.each_log(&ids, |id, text| {
        let job = of[&id];
        let start = job.start.map_or(0, |ms| (ms * 1000.0) as Micros);
        match text {
            Ok(Some(t)) => out.extend(stamped(&t).into_iter().map(|(at, l)| (at, format!("{} | {l}", job.name)))),
            Ok(None) if job.outcome == JobOutcome::Unfinished => {}
            Ok(None) => out.push((start, format!("{} | not measured: the server has no log of it", job.name))),
            Err(e) => out.push((start, format!("{} | not measured: its log cannot be read: {e}", job.name))),
        }
    });
    Ok(in_order(out))
}

/// The programs of a job, or why there are none to show.
type Programs = Result<JobPrograms, String>;

/// What a run sent to the server, asked once: the list of its artifacts, and which attempt it is at.
pub(super) struct Sent {
    listed: Result<Vec<ArtifactInfo>, String>,
    attempt: Result<u64, String>,
}

impl Sent {
    /// What `run`, which is at `attempt`, sent.
    pub(super) fn read(c: &mut Client<'_>, run: u64, attempt: Result<u64, String>) -> Sent {
        let listed = c.all_run_artifacts(run).and_then(|l| l.ok_or_else(|| "the server has none".into()));
        Sent {
            listed: listed.map_err(|e| format!("the list of what the run sent cannot be read: {e}")),
            attempt: attempt.map_err(|e| format!("which attempt the run is at cannot be read: {e}")),
        }
    }

    /// The files that somebody can look into: no record of a job and no page.
    fn kept(&self) -> Result<Vec<String>, String> {
        let ours = |name: &str| name.starts_with(ARTIFACT_PREFIX) || name.starts_with("run-page.");
        let names = self.listed.as_ref().map_err(String::clone)?.iter().map(|a| a.name.clone());
        Ok(names.filter(|n| !ours(n)).collect::<BTreeSet<_>>().into_iter().collect())
    }

    /// Whether the steps of this job are read from its log, because it sent no record of them.
    pub(super) fn needs_log(&self, j: &TimedJob) -> bool {
        // Without the list no record and no log is read, and each job says why
        self.listed.as_ref().is_ok_and(|l| record_of(l, j).is_none()) && j.outcome != JobOutcome::Unfinished
    }
}

fn sent(c: &mut Client<'_>, run: u64) -> Sent {
    let attempt = c.run(run).map(|r| r.map_or(1, |r| r.run_attempt.max(1)));
    Sent::read(c, run, attempt)
}

/// The record that `j` sent, that of its newest attempt.
fn record_of<'l>(listed: &'l [ArtifactInfo], j: &TimedJob) -> Option<&'l ArtifactInfo> {
    let prefix = format!("{ARTIFACT_PREFIX}-{}-a", slug(&j.name));
    let tried = |name: &str| name.strip_prefix(&prefix).and_then(|n| n.parse::<u64>().ok());
    listed.iter().filter(|a| tried(&a.name).is_some()).max_by_key(|a| tried(&a.name))
}

/// The logs of jobs, by the job's id.
type Whole = BTreeMap<u64, Result<Option<String>, String>>;

/// The program records of `jobs`, each from the newest attempt's artifact. A log that is needed and not among `logs` is asked for.
fn records(c: &mut Client<'_>, run: u64, sent: &Sent, jobs: &[&TimedJob], logs: &Whole) -> Vec<Programs> {
    let listed = match &sent.listed {
        Ok(listed) => listed,
        Err(why) => return jobs.iter().map(|_| Err(why.clone())).collect(),
    };
    let found: Vec<Option<&ArtifactInfo>> = jobs.iter().map(|j| record_of(listed, j)).collect();
    // The server took none, from a cancelled job for one: then its steps are in its log.
    let without: BTreeMap<u64, &TimedJob> = jobs.iter().filter(|j| sent.needs_log(j)).map(|j| (j.id, *j)).collect();
    let ids: Vec<u64> = without.keys().copied().filter(|id| !logs.contains_key(id)).collect();
    let mut in_log: BTreeMap<u64, Programs> = BTreeMap::new();
    let mut read = |id: u64, log: &Result<Option<String>, String>| {
        let j = without[&id];
        let ran = record_step_ran(&j.steps, &j.skipped_steps);
        let steps = match log {
            Ok(Some(log)) => match sent
                .attempt
                .clone()
                .and_then(|attempt| steps_in_log(log, &j.name, run, attempt, ran))
                .map(|r| programs::view(&r))
            {
                Err(why) => Err(format!("it sent no record, and {why}")),
                Ok(none) if none == JobPrograms::default() => Err("it sent no record, and its log names no recorded step".into()),
                Ok(steps) => Ok(steps),
            },
            Ok(None) => Err("it sent no record, and the server has no log of it".into()),
            Err(e) => Err(format!("it sent no record, and its log cannot be read: {e}")),
        };
        in_log.insert(id, steps);
    };
    for id in without.keys() {
        if let Some(log) = logs.get(id) {
            read(*id, log);
        }
    }
    c.each_log(&ids, |id, log| read(id, &log));
    // per-item: an artifact is one download, and the server has no request for several
    std::iter::zip(jobs, found)
        .map(|(j, found)| {
            let Some(a) = found else {
                let unfinished = || Err("it still runs: its record comes when it ends".into());
                return in_log.remove(&j.id).unwrap_or_else(unfinished);
            };
            if a.expired {
                return Err("its record is past its 14 days".into());
            }
            let zip = c
                .artifact_zip(a.id, MAX_ARTIFACT_BYTES)?
                .ok_or("its record is gone from the server")?;
            let programs = programs::of_zip(&zip)?;
            if programs == JobPrograms::default() {
                return Err("no step of it ran through the launcher".into());
            }
            Ok(programs)
        })
        .collect()
}

/// The programs of the chosen jobs' steps.
pub fn programs_of(c: &mut Client<'_>, run: u64, wanted: &[String]) -> Result<(Value, String), String> {
    let all = jobs(c, run)?;
    let of: Vec<&TimedJob> = chosen(&all, |j| &j.name, wanted)?
        .into_iter()
        .filter(|j| j.outcome != JobOutcome::Skipped && !j.is_caller())
        .collect();
    let sent = sent(c, run);
    let found = records(c, run, &sent, &of, &Whole::new());
    // One that asks for the programs and gets none of any job has no answer.
    if !found.is_empty() && found.iter().all(Result::is_err) {
        let why = of
            .iter()
            .zip(&found)
            .filter_map(|(j, p)| Some(format!("{}: {}", j.name, p.as_ref().err()?)));
        return Err(Looked::at([(); 0], "job record", "job records").without(why).none("program"));
    }
    let (mut text, mut rows) = (Vec::new(), Vec::new());
    for (j, p) in of.iter().zip(&found) {
        text.push(j.name.clone());
        match p {
            Ok(p) => text.extend(p.text().into_iter().map(|l| format!("  {l}"))),
            Err(why) => text.push(format!("  not measured: {why}")),
        }
        rows.push(json!({"job": j.name, "programs": p.as_ref().ok().map(JobPrograms::json), "notMeasured": p.as_ref().err()}));
    }
    let skipped: Vec<&str> = all
        .iter()
        .filter(|j| j.outcome == JobOutcome::Skipped)
        .map(|j| j.name.as_str())
        .collect();
    if !skipped.is_empty() {
        text.push(format!("Not run, left out by the plan or by a condition: {}", skipped.join(", ")));
    }
    let known: Vec<(&str, &JobPrograms)> = of
        .iter()
        .zip(&found)
        .filter_map(|(j, p)| Some((j.name.as_str(), p.as_ref().ok()?)))
        .collect();
    let again = reused::again(&known);
    // A step without its programs is without what it reused as well: such a job was compared only by its steps.
    let without = of.iter().zip(&found).filter_map(|(j, p)| match p {
        Ok(p) if p.whole() => None,
        Ok(_) => Some(format!("{}: only its steps", j.name)),
        // conformance: dropped-error — the job's own lines above say why
        Err(_) => Some(j.name.clone()),
    });
    let read = known.iter().filter(|(_, p)| p.whole());
    let looked = Looked::at(read, "job record", "job records").without(without);
    text.extend(reused::again_lines(&again, &looked));
    text.push("A program's processor time and memory hold what it started: cargo holds its rustc.".into());
    Ok((
        json!({"run": run, "jobs": rows, "skipped": skipped, "again": reused::json(&again)}),
        text.join("\n"),
    ))
}

/// What the jobs of a run warned of, each warning once, the helpers that were not live first with what the compiling cost without them.
pub fn warnings_of(c: &mut Client<'_>, run: u64, wanted: &[String], helpers: &[String]) -> Result<(Value, String), String> {
    let all = jobs(c, run)?;
    let of: Vec<&TimedJob> = chosen(&all, |j| &j.name, wanted)?
        .into_iter()
        .filter(|j| j.outcome != JobOutcome::Skipped && !j.is_caller())
        .collect();
    let names: BTreeMap<u64, &str> = of.iter().map(|j| (j.id, j.name.as_str())).collect();
    let ids: Vec<u64> = names.keys().copied().collect();
    let (mut logs, mut unread) = (Vec::new(), Vec::new());
    c.each_log(&ids, |id, log| match log {
        Ok(Some(log)) => logs.push((names[&id], log.lines().map(plain).collect())),
        // says-none: the reason why a log is not read
        Ok(None) => unread.push(format!("{}: the server has no log of it", names[&id])),
        Err(e) => unread.push(format!("{}: {e}", names[&id])),
    });
    logs.sort_by_key(|(name, _): &(&str, Vec<String>)| *name);
    let looked = Looked::at(&logs, "log", "logs").without(unread.iter().cloned());
    let (found, places) = warnings::collect(logs, helpers);
    let without: Vec<&TimedJob> = of
        .iter()
        .copied()
        .filter(|j| found.iter().any(|w| w.helper && w.jobs.contains(&j.name)))
        .collect();
    let mut compiled = BTreeMap::new();
    if !without.is_empty() {
        let sent = sent(c, run);
        for (j, p) in without.iter().zip(records(c, run, &sent, &without, &Whole::new())) {
            let ms = match p.map(|p| p.compile_ms()) {
                Ok(Measured::Value(ms)) => Ok(ms),
                Ok(Measured::Not(why)) => Err(why.as_str().to_string()),
                Err(why) => Err(why),
            };
            if let Err(why) = &ms {
                unread.push(format!("{}: what it compiled: {why}", j.name));
            }
            compiled.insert(j.name.clone(), ms);
        }
    }
    let text = warnings::text(&found, &places, &compiled, &looked);
    Ok((
        json!({"run": run, "warnings": warnings::json(&found), "findingsInCode": places.count, "notMeasured": unread}),
        text.join("\n"),
    ))
}

/// Why a run is red.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedRun {
    /// What it sent beside the pages and the records of its jobs, by name.
    pub kept: Result<Vec<String>, String>,
    /// How many jobs were looked at.
    pub jobs: usize,
    /// How many of them were cancelled.
    pub cancelled: usize,
    /// How many of them are not over.
    pub going: usize,
    /// The jobs that only call others, which are listed beside them: a job that failed there is a job of its own. They are in no count here.
    pub callers: Vec<Caller>,
    /// The failed ones; one that ended with a word nobody here knows is among them.
    pub red: Vec<RedJob>,
}

/// How a job ended that the server does not call a success.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ending {
    /// Something failed.
    Failed,
    /// Nothing failed: each step that ended it says that it could not look.
    NotMeasured,
    /// The server's word for it is one nobody here knows.
    NotKnown(String),
}

/// Why a job is red. Every text is as the log has it: neither masked nor cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedJob {
    /// Its id on the server: a run can have several jobs of one name.
    pub id: u64,
    /// Its name.
    pub name: String,
    /// How it ended.
    pub ending: Ending,
    /// Its tests that could not look; `None` without its log.
    pub(crate) blinds: Option<Blinds>,
    /// Its page on the server.
    pub url: String,
    /// The step that failed; `None` when the server lists none.
    pub step: Option<String>,
    /// Its first error, or why its log says none.
    pub error: Result<FirstError, String>,
    /// How the script of the failed step begins.
    pub script: Option<String>,
    /// Whether an earlier run failed the same way, in one line, or why that is not known.
    pub seen_before: Result<String, String>,
    /// Its failed tests, in the order of the log's reader.
    pub failed: Vec<String>,
    /// Its flaky tests: a second try passed, and the job is red all the same.
    pub flaky: Vec<String>,
    /// When the first failed try of each of these tests ran, as far as its log says it.
    pub red_at: Vec<RedTest>,
    /// What each test said as it panicked, by the test with its program; by its name alone where the log has no line of nextest above it.
    pub said: BTreeMap<String, Vec<String>>,
    /// Why its tests are not known as a whole.
    pub tests_cut: Option<String>,
    /// Its log was read and names neither a failed test nor an error that says why.
    pub nothing_found: bool,
    /// The round of a repeated test run in which its first test failed, and of how many when its log says that; `None` when they ran once.
    pub round: Option<(u32, Option<u32>)>,
    /// Its programs that did not end well, and what of them is not known; or why nobody knows its programs.
    pub programs: Result<Vec<String>, String>,
    /// The last of its steps that did not end well, by its record; `None` when that has none.
    pub ended: Option<BadEnd>,
    /// Whether the machines were at fault; not known without its log.
    pub fault: Result<Fault, String>,
}

impl RedJob {
    /// What `test`, one of its failed or flaky ones, said as it panicked.
    pub fn said_of(&self, test: &str) -> &[String] {
        let name = test.rsplit(' ').next().unwrap_or(test);
        self.said.get(test).or_else(|| self.said.get(name)).map_or(&[], Vec::as_slice)
    }
}

/// A step that did not end well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadEnd {
    /// What it was for, in the word of its record (`compile`).
    pub work: String,
    /// The launcher ended it, because nothing moved any more or a limit was reached.
    pub judged: bool,
}

/// Why the run is red: of each failed job the step, its error, the failed tests and the programs that failed. `earlier` is the server's list of
/// failed jobs of at least the [`seen::DAYS`] days before the run, when the caller has it already; without it the list is asked for.
pub fn red_jobs(
    c: &mut Client<'_>,
    run: u64,
    wanted: &[String],
    earlier: Option<&Result<Vec<ListedJob>, String>>,
) -> Result<RedRun, String> {
    let jobs = jobs(c, run)?;
    Ok(red_of(&Asked::of(c, run, jobs, Whole::new(), wanted, earlier, None)?))
}

/// What the server said of a run, asked once: a view reads it first, and each of its parts takes from here and asks nothing.
pub(super) struct Asked {
    /// The run.
    run: u64,
    /// All its jobs.
    pub(super) jobs: Vec<TimedJob>,
    /// Which of them were asked about, by their ids.
    chosen: BTreeSet<u64>,
    /// The logs of the red ones among these, and those that the caller had.
    logs: Whole,
    /// What it sent, once a record was wanted.
    sent: Option<Sent>,
    /// The records that were wanted, by the job's id.
    pub(super) records: BTreeMap<u64, Programs>,
    /// Whether an earlier run failed the same way, for each red job.
    seen_before: BTreeMap<u64, Result<String, String>>,
    /// Whether the machines were at fault, for each red job.
    faults: BTreeMap<u64, Result<Fault, String>>,
}

impl Asked {
    /// All that the red ones of the jobs `wanted` need. `logs` and `sent` are what the caller has read already; the rest is asked for.
    pub(super) fn of(
        c: &mut Client<'_>,
        run: u64,
        jobs: Vec<TimedJob>,
        mut logs: Whole,
        wanted: &[String],
        earlier: Option<&Result<Vec<ListedJob>, String>>,
        sent: Option<Sent>,
    ) -> Result<Asked, String> {
        let chosen: BTreeSet<u64> = chosen(&jobs, |j| &j.name, wanted)?.iter().map(|j| j.id).collect();
        let red: Vec<&TimedJob> = jobs.iter().filter(|j| chosen.contains(&j.id) && is_red(j)).collect();
        let ids: BTreeSet<u64> = red.iter().map(|j| j.id).collect();
        let missing: Vec<u64> = ids.iter().copied().filter(|id| !logs.contains_key(id)).collect();
        c.each_log(&missing, |id, log| drop(logs.insert(id, log)));
        let before = seen_before(c, run, &red, &logs, earlier);
        let seen_before = red.iter().map(|j| j.id).zip(before).collect();
        let mut machines = Classifier::default();
        let fault = |j: &&TimedJob| match &logs[&j.id] {
            Ok(log) => (j.id, Ok(machines.classify(c, j, log.as_deref()))),
            Err(e) => (j.id, Err(format!("its log cannot be read: {e}"))),
        };
        let faults = red.iter().map(fault).collect();
        let mut asked = Asked {
            run,
            jobs,
            chosen,
            logs,
            sent,
            records: BTreeMap::new(),
            seen_before,
            faults,
        };
        asked.read_records(c, &ids);
        Ok(asked)
    }

    /// The jobs that were asked about: those that do work themselves, and those that only call others.
    fn chosen(&self) -> (Vec<&TimedJob>, Vec<Caller>) {
        let of = self.jobs.iter().filter(|j| self.chosen.contains(&j.id));
        let (callers, own): (Vec<&TimedJob>, Vec<&TimedJob>) = of.partition(|j| j.is_caller());
        let caller = |j: &TimedJob| Caller {
            name: j.name.clone(),
            good: matches!(j.outcome, JobOutcome::Passed | JobOutcome::Skipped),
        };
        (own, callers.into_iter().map(caller).collect())
    }

    /// Reads the records of the jobs `of` that are not here yet.
    pub(super) fn read_records(&mut self, c: &mut Client<'_>, of: &BTreeSet<u64>) {
        let new = |j: &&TimedJob| of.contains(&j.id) && !self.records.contains_key(&j.id);
        let jobs: Vec<&TimedJob> = self.jobs.iter().filter(new).collect();
        if jobs.is_empty() {
            return;
        }
        let sent = self.sent.get_or_insert_with(|| sent(c, self.run));
        let found = records(c, self.run, sent, &jobs, &self.logs);
        self.records.extend(jobs.iter().map(|j| j.id).zip(found));
    }
}

/// A job that only calls others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    /// Its name.
    pub name: String,
    /// The server says of it that it passed or was left out.
    pub good: bool,
}

/// Whether `j` did work and is red. An ending the server calls by a word nobody here knows is no pass either.
fn is_red(j: &TimedJob) -> bool {
    !j.is_caller() && matches!(j.outcome, JobOutcome::Failed | JobOutcome::Unknown(_))
}

/// Why the jobs that were asked about are red, from what was read.
pub(super) fn red_of(asked: &Asked) -> RedRun {
    let (of, callers) = asked.chosen();
    let count = |o: &JobOutcome| of.iter().filter(|j| j.outcome == *o).count();
    let mut out = Vec::new();
    for j in of.iter().copied().filter(|j| is_red(j)) {
        let read = &asked.logs[&j.id];
        let step = j.failed_spans.first();
        let unread = |why: String| {
            let tests = logfind::Findings {
                broken: Some(why.clone()),
                ..Default::default()
            };
            (Err(why), tests)
        };
        let (error, tests) = match read {
            Ok(Some(log)) => (Ok(whole_error(Some(log), step)), logfind::read_so_far(log)),
            // says-none: the server answered that it has none
            Ok(None) => unread("the server has no log of it".into()),
            Err(e) => unread(format!("its log cannot be read: {e}")),
        };
        let log = read.as_ref().ok().and_then(Option::as_deref);
        let record = asked.records[&j.id].as_ref();
        let programs = record.map_err(String::clone).map(|p| {
            let ends = p.steps.iter().filter_map(ended_badly);
            p.out_of_memory.iter().cloned().chain(ends).chain(p.gaps()).collect()
        });
        // conformance: dropped-error — `programs` says why there is no record
        let steps = record.map_or(&[][..], |p| &p.steps);
        let ended = steps.iter().rev().find_map(|s| {
            use paddock_run::programs::Outcome;
            let end = s.end.as_ref().filter(|e| e.outcome != Outcome::Ok)?;
            Some(BadEnd {
                work: s.work.clone(),
                judged: end.outcome == Outcome::EndedByJudge,
            })
        });
        out.push(RedJob {
            id: j.id,
            name: j.name.clone(),
            ending: ending_of(j, log, &tests),
            blinds: log.map(blinds),
            url: j.html_url.clone(),
            step: step.map(|s| s.name.clone()),
            error,
            script: log.zip(step).and_then(|(log, s)| script_of(log, s)),
            seen_before: asked.seen_before[&j.id].clone(),
            red_at: log.map(|log| red_tests(log, &tests.failed, &tests.flaky)).unwrap_or_default(),
            failed: tests.failed.into_iter().chain(tests.vitest_failed).collect(),
            flaky: tests.flaky.into_iter().collect(),
            said: log.map(panics).unwrap_or_default(),
            tests_cut: tests.broken,
            nothing_found: log.is_some_and(|log| seen::Failure::of(log, step) == seen::Failure::default()),
            round: log.and_then(first_red_round),
            programs,
            ended,
            fault: asked.faults[&j.id].clone(),
        });
    }
    RedRun {
        kept: asked
            .sent
            .as_ref()
            .map_or_else(|| Err("nobody asked what it sent".into()), Sent::kept),
        jobs: of.len(),
        cancelled: count(&JobOutcome::Cancelled),
        going: count(&JobOutcome::Unfinished),
        callers,
        red: out,
    }
}

/// How the red job `j` ended: `tests` is what its log says of its tests.
fn ending_of(j: &TimedJob, log: Option<&str>, tests: &logfind::Findings) -> Ending {
    if let JobOutcome::Unknown(word) = &j.outcome {
        return Ending::NotKnown(format!("the server calls it {word:?}"));
    }
    let no_test = tests.failed.is_empty() && tests.vitest_failed.is_empty() && tests.flaky.is_empty() && tests.broken.is_none();
    let said = |log: &str| !j.failed_spans.is_empty() && j.failed_spans.iter().all(|s| not_measured(log, s));
    match log {
        Some(log) if no_test && said(log) => Ending::NotMeasured,
        _ => Ending::Failed,
    }
}

/// What the logs of a run say about tests that could not look, a job each: those of `red` were read, the ones that passed are read here. The
/// tests of a job that was cancelled or still runs are not among them; the first line of the view counts such jobs.
fn blinds_of(c: &mut Client<'_>, passed: &[&TimedJob], red: &[RedJob]) -> Vec<(String, Blinds)> {
    let without = |why: String| Blinds {
        tests: Vec::new(),
        not_known: vec![why],
    };
    // says-none: the reason why a log is not read
    let gone = || without("the server has no log of it".into());
    let mut out: Vec<(String, Blinds)> = red
        .iter()
        .map(|j| (j.name.clone(), j.blinds.clone().unwrap_or_else(gone)))
        .collect();
    let names: BTreeMap<u64, &str> = passed.iter().map(|j| (j.id, j.name.as_str())).collect();
    let ids: Vec<u64> = names.keys().copied().collect();
    c.each_log(&ids, |id, log| {
        let read = match log {
            Ok(Some(log)) => blinds(&log),
            Ok(None) => gone(),
            Err(e) => without(format!("its log cannot be read: {e}")),
        };
        out.push((names[&id].into(), read));
    });
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The sentences about them that stand first when no job failed, and the lines.
fn blind_lines(of: &[(String, Blinds)]) -> (Vec<String>, Vec<String>) {
    let tests: usize = of.iter().map(|(_, b)| b.tests.len()).sum();
    let mut lines = Vec::new();
    for (job, b) in of.iter().filter(|(_, b)| !b.tests.is_empty()) {
        lines.push(format!("{job}: {} could not look", counted(b.tests.len(), "test", "tests")));
        lines.extend(b.tests.iter().take(BLIND).map(|t| format!("  {}: {}", t.test, t.why)));
        if b.tests.len() > BLIND {
            lines.push(format!("  and {} more tests", b.tests.len() - BLIND));
        }
    }
    let unknown: Vec<String> = of
        .iter()
        .filter(|(_, b)| !b.not_known.is_empty())
        .map(|(job, b)| format!("{job}: {}", b.not_known.join("; ")))
        .collect();
    let mut first = Vec::new();
    if tests > 0 {
        first.push(format!("{} could not look.", counted(tests, "test", "tests")));
    } else {
        let whole = of.iter().filter(|(_, b)| b.not_known.is_empty());
        let looked = Looked::at(whole, "whole log", "whole logs").without(unknown.iter().cloned());
        lines.push(looked.none("test that says it could not look"));
    }
    if !unknown.is_empty() {
        let jobs = counted(unknown.len(), "job", "jobs");
        first.push(format!("Of {jobs} it is not known whether every test could look."));
        lines.extend(unknown.iter().map(|l| format!("not known whether every test could look: {l}")));
    }
    (first, lines)
}

/// `n` things.
pub(super) fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The round in which the first test of a log failed.
fn first_red_round(log: &str) -> Option<(u32, Option<u32>)> {
    let failed = |l: &String| nextest_log::failed_try(l).is_some();
    nextest_log::iteration_of(&log.lines().map(plain).find(failed)?)
}

/// When the first failed try of each of the tests `failed` and `flaky` ran. nextest names a failed test again after its sum; that is no try.
pub(super) fn red_tests(log: &str, failed: &BTreeSet<String>, flaky: &BTreeSet<String>) -> Vec<RedTest> {
    let mut had = BTreeSet::new();
    let ended = stamped(log)
        .into_iter()
        .filter_map(|(at, l)| Some((at, nextest_log::failed_try(&l)?)));
    ended
        .filter(|(at, (test, _))| *at > 0 && (failed.contains(test) || flaky.contains(test)) && had.insert(test.clone()))
        .filter_map(|(at, (test, secs))| {
            let took = (secs? * 1e6) as Micros;
            Some(RedTest {
                test,
                ran: (at - took, at),
            })
        })
        .collect()
}

/// The jobs that a machine worked on.
fn that_ran(all: &[TimedJob]) -> Vec<&TimedJob> {
    let ran = |j: &&TimedJob| j.outcome != JobOutcome::Skipped && !j.is_caller() && !j.never_ran();
    all.iter().filter(ran).collect()
}

/// The machines of the run while the tests of `red` failed, for each of these jobs. The records of all jobs that ran have to be there.
pub(super) fn machines_at_red(asked: &Asked, red: &[RedJob]) -> Vec<Vec<AtRed>> {
    let micros = |ms: Option<f64>| ms.map(|ms| (ms * 1000.0) as Micros);
    let on: Vec<JobOn<'_>> = that_ran(&asked.jobs)
        .into_iter()
        .map(|j| JobOn {
            job: &j.name,
            machine: j.runner.as_deref(),
            ran: (micros(j.start), micros(j.end)),
            record: asked
                .records
                .get(&j.id)
                .map_or(Err("its record was not read"), |r| r.as_ref().map_err(String::as_str)),
        })
        .collect();
    red.iter().map(|j| machines::at_red(&on, &j.name, &j.red_at)).collect()
}

/// [`red_jobs`] as `runs log --errors` prints it.
pub fn errors(c: &mut Client<'_>, run: u64, wanted: &[String]) -> Result<(Value, String), String> {
    let jobs = jobs(c, run)?;
    let mut asked = Asked::of(c, run, jobs, Whole::new(), wanted, None, None)?;
    let RedRun {
        kept: _,
        jobs,
        cancelled,
        going,
        callers,
        red,
    } = red_of(&asked);
    // Every job of the run is read for it, so only when a test failed.
    if red.iter().any(|j| !j.red_at.is_empty()) {
        let ran = that_ran(&asked.jobs).iter().map(|j| j.id).collect();
        asked.read_records(c, &ran);
    }
    let machines = machines_at_red(&asked, &red);
    let (of, _) = asked.chosen();
    let passed: Vec<&TimedJob> = of.iter().copied().filter(|j| j.outcome == JobOutcome::Passed).collect();
    let left_out = of.iter().filter(|j| j.outcome == JobOutcome::Skipped).count();
    let blinds = blinds_of(c, &passed, &red);
    let count = |is: &dyn Fn(&Ending) -> bool| red.iter().filter(|j| is(&j.ending)).count();
    let failed = count(&|e| *e == Ending::Failed);
    let blind = count(&|e| *e == Ending::NotMeasured);
    let unknown = count(&|e| matches!(e, Ending::NotKnown(_)));
    let mut text = vec![format!(
        "run {run}: {failed} of {jobs} jobs failed, {} passed, {blind} not measured, {unknown} not known, {cancelled} cancelled, \
         {left_out} did not run, {going} not finished",
        passed.len()
    )];
    let (could_not, blind_text) = blind_lines(&blinds);
    let none_failed = (failed == 0).then(|| {
        let not_over = of.iter().filter_map(|j| match j.outcome {
            JobOutcome::Cancelled => Some(format!("{}: cancelled", j.name)),
            JobOutcome::Unfinished => Some(format!("{}: not finished", j.name)),
            _ => None,
        });
        let red = red.iter().map(|j| match j.ending {
            Ending::NotKnown(_) => format!("{}: not known", j.name),
            Ending::Failed | Ending::NotMeasured => format!("{}: not measured", j.name),
        });
        // The jobs it calls say why; when none of them is red, this is all that is known.
        let called = callers.iter().filter(|c| !c.good);
        let called = called.map(|c| format!("{}: it only calls other jobs, and has not passed", c.name));
        let looked = Looked::at(&passed, "job", "jobs").without(red.chain(not_over).chain(called));
        format!("{}.", looked.none("failed job"))
    });
    text.extend(none_failed.map(|none| std::iter::once(none).chain(could_not).collect::<Vec<_>>().join(" ")));
    if of.is_empty() && !callers.is_empty() {
        let names: Vec<&str> = callers.iter().map(|c| c.name.as_str()).collect();
        text.push(format!(
            "These jobs only call other jobs, which the run lists by their own names: {}",
            names.join("; ")
        ));
    }
    let mut rows = Vec::new();
    for (j, at_red) in red.iter().zip(machines) {
        let reason = match &j.error {
            Ok(error) => error.to_string(),
            Err(why) => format!("not measured: {why}"),
        };
        text.push(String::new());
        text.push(format!(
            "{}: {}",
            j.name,
            match (&j.ending, &j.step) {
                (Ending::NotKnown(why), _) => format!("how it ended is not known: {why}"),
                (_, None) => "not measured: the server lists no failed step".into(),
                (Ending::Failed, Some(s)) => format!("step {s:?} failed"),
                (Ending::NotMeasured, Some(s)) => format!("not measured, nothing failed: step {s:?} says that it could not look"),
            }
        ));
        text.push(format!("  {reason}"));
        text.extend(j.script.iter().map(|c| format!("  its script begins with: {c}")));
        text.push(format!("  {}", j.seen_before()));
        let failed = j.failed.iter().map(|t| (t, "failed test"));
        // It makes the job red too, though a second try passed.
        let flaky = j.flaky.iter().map(|t| (t, "flaky test"));
        for (t, how) in failed.chain(flaky).take(TESTS) {
            text.push(format!("  {how}: {t}"));
            text.extend(j.said_of(t).iter().map(|l| format!("    {l}")));
        }
        let tests = j.failed.len() + j.flaky.len();
        if tests > TESTS {
            text.push(format!("  and {} more tests", tests - TESTS));
        }
        if let Some(why) = &j.tests_cut {
            text.push(format!("  its tests are not measured as a whole, more may have failed: {why}"));
        }
        text.extend(machines::lines(&at_red).iter().map(|l| format!("  {l}")));
        if j.nothing_found {
            // The job is red all the same, and its own error line above says only that something failed.
            text.push(format!(
                "  why it is red is not measured: its log names neither a failed test nor an error that says why. Read it: {}",
                j.url
            ));
        }
        let programs = j.programs.clone();
        // The line holds the reason
        let programs = programs.unwrap_or_else(|why| vec![format!("its programs are not measured: {why}")]);
        text.extend(programs.iter().map(|l| format!("  {l}")));
        text.push(format!("  all of it: ./dev runs log {run} --job {:?}", j.name));
        let ending = match &j.ending {
            Ending::Failed => "failed",
            Ending::NotMeasured => "not measured",
            Ending::NotKnown(_) => "not known",
        };
        // conformance: dropped-error — the reason beside it says why the error was not read
        let found = matches!(j.error, Ok(FirstError::Cause(_) | FirstError::Failed(_)));
        rows.push(json!({
            "job": j.name, "ending": ending, "step": j.step, "reason": reason,
            "errorFound": found, "seenBefore": j.seen_before(), "failedTests": j.failed,
            "flakyTests": j.flaky, "testsNotMeasured": j.tests_cut, "programs": programs, "log": j.url, "machines": machines::json(&at_red),
        }));
    }
    text.push(String::new());
    text.extend(blind_text);
    let (failed, others): (Vec<Value>, Vec<Value>) = rows.into_iter().partition(|r| r["ending"] == "failed");
    let blinds: Vec<Value> = blinds
        .iter()
        .map(|(job, b)| {
            let tests: Vec<Value> = b.tests.iter().map(|t| json!({"test": t.test, "why": t.why})).collect();
            json!({"job": job, "couldNotLook": tests, "notKnown": b.not_known})
        })
        .collect();
    let value = json!({
        "run": run, "jobs": jobs, "passed": passed.len(), "cancelled": cancelled, "didNotRun": left_out,
        "onlyCallOthers": callers.iter().map(|c| &c.name).collect::<Vec<_>>(), "notFinished": going, "failed": failed,
        "notMeasuredOrNotKnown": others, "tests": blinds,
    });
    Ok((value, text.join("\n")))
}

/// How the script of a step that failed begins, as its job's log shows it: `::group::Run <its first line>`, then the script. Which of its lines
/// failed the log does not say. It is the last script before the runner's line about the exit code: the step's time holds lines of its neighbours too. `None` without that line. A comment
/// and a `set` of the shell's options say nothing of what ran, and are passed over.
fn script_of(log: &str, step: &StepSpan) -> Option<String> {
    let lines = step_lines(log, step)?;
    let left = exit_line(&lines)?;
    let group = script_group(&lines[..left])?;
    let first = lines[group.at].trim_start().strip_prefix(step_log::SCRIPT)?;
    let script = group.shell.map_or(&[][..], |shell| &lines[group.at + 1..shell]);
    std::iter::once(first)
        .chain(script.iter().map(String::as_str))
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("set -"))
        .map(String::from)
}

impl RedJob {
    /// The line about [`RedJob::seen_before`].
    fn seen_before(&self) -> String {
        match &self.seen_before {
            Ok(line) => line.clone(),
            Err(why) => format!("whether it was seen before is not measured: {why}"),
        }
    }
}

/// Of each red job whether an earlier run failed the same way, in one line.
fn seen_before(
    c: &mut Client<'_>,
    run: u64,
    red: &[&TimedJob],
    logs: &BTreeMap<u64, Result<Option<String>, String>>,
    earlier: Option<&Result<Vec<ListedJob>, String>>,
) -> Vec<Result<String, String>> {
    let not = |why: &str| Err(why.to_string());
    let Some(until) = red.iter().filter_map(|j| j.start).reduce(f64::max) else {
        return red.iter().map(|_| not("the server gives no start of it")).collect();
    };
    let until = (until * 1000.0) as Micros;
    let days = until - seen::DAYS * 86_400_000_000..=until;
    let asked;
    let earlier = if let Some(earlier) = earlier {
        earlier
    } else {
        asked = c.failed_jobs_between(*days.start(), *days.end());
        &asked
    };
    let all: Vec<&ListedJob> = match earlier {
        Ok(all) => all.iter().filter(|j| j.times.created.is_some_and(|t| days.contains(&t))).collect(),
        Err(e) => return red.iter().map(|_| not(e)).collect(),
    };
    let of: Vec<Vec<&ListedJob>> = red.iter().map(|j| seen::candidates(all.iter().copied(), run, &j.name)).collect();
    let wanted: BTreeMap<u64, &ListedJob> = of.iter().flatten().map(|j| (j.times.id, *j)).collect();
    let ids: Vec<u64> = wanted.keys().copied().collect();
    let mut failures: BTreeMap<u64, seen::Failure> = BTreeMap::new();
    c.each_log(&ids, |id, log| {
        // conformance: dropped-error — `seen::compared` says how many of them could not be compared
        if let Ok(Some(log)) = log {
            failures.insert(id, seen::Failure::of(&log, failed_step(&wanted[&id].times).as_ref()));
        }
    });
    red.iter()
        .zip(&of)
        .map(|(j, of)| {
            let Ok(Some(log)) = &logs[&j.id] else {
                return not("the server has no log of it");
            };
            let own = seen::Failure::of(log, j.failed_spans.first());
            if own == seen::Failure::default() {
                return not("its log names neither a failed test nor an error that says why");
            }
            let name = |b: &ListedJob| format!("{} {}", b.run, b.times.name);
            let before: Vec<(String, Option<&seen::Failure>)> = of.iter().map(|b| (name(b), failures.get(&b.times.id))).collect();
            let same = before.iter().filter(|(_, f)| f.is_some_and(|f| own.same(f)));
            let places: Vec<String> = same.map(|(name, _)| name.clone()).collect();
            Ok(seen::text(&places, &seen::compared(&before)))
        })
        .collect()
}

/// The first failed step of a listed job, as the first-error reader takes it.
fn failed_step(j: &JobTimes) -> Option<StepSpan> {
    // The server counts in whole seconds.
    let second = |at: Option<Micros>| Some(format!("{}Z", rfc3339_micros(u64::try_from(at?).ok()?).get(..19)?));
    let s = j.steps.iter().find(|s| s.conclusion == "failure")?;
    Some(StepSpan {
        name: s.name.clone(),
        started: second(s.started),
        completed: second(s.completed),
    })
}

/// What each test of a log said as it panicked (see [`RedJob::said`]): the place and the first lines of the message, of its first try, and how many
/// lines of it are left out.
fn panics(log: &str) -> BTreeMap<String, Vec<String>> {
    const MESSAGE: usize = 3;
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let over = |l: &String| {
        let l = l.trim_start();
        l.is_empty() || ["note: run with", "thread '"].iter().any(|s| l.starts_with(s)) || nextest_log::is_own_line(l)
    };
    let mut lines = log.lines().map(plain).peekable();
    // The test that nextest named last.
    let mut named: Option<String> = None;
    while let Some(l) = lines.next() {
        named = nextest_log::test_of(&l).or(named);
        // thread '<test>' (<number>) panicked at <file>:<line>:<column>:
        let Some((test, at)) = l
            .trim_start()
            .strip_prefix("thread '")
            .and_then(|r| r.split_once('\''))
            .and_then(|(test, r)| Some((test, r.split_once(" panicked at ")?.1)))
        else {
            continue;
        };
        let mut said = vec![at.to_string()];
        while said.len() <= MESSAGE
            && let Some(l) = lines.next_if(|l| !over(l))
        {
            said.push(l.trim().to_string());
        }
        let mut more = 0;
        while lines.next_if(|l| !over(l)).is_some() {
            more += 1;
        }
        if more > 0 {
            said.push(format!("(and {} of its message)", counted(more, "more line", "more lines")));
        }
        let whole = named.as_ref().filter(|n| n.rsplit(' ').next() == Some(test));
        out.entry(whole.map_or(test, |n| n).into()).or_insert(said);
    }
    out
}

/// The line of a recorded step that did not end well, with its last sign of life.
fn ended_badly(s: &programs::StepView) -> Option<String> {
    let Some(end) = &s.end else {
        return Some(format!("{}: its end is not in the record", s.title));
    };
    if matches!(end.outcome, paddock_run::programs::Outcome::Ok) {
        return None;
    }
    let quiet = match end.used.longest_quiet_ms {
        Ok(ms) if ms >= 60_000 => format!("; longest time without a sign of life {}", human((ms * 1000) as Micros)),
        Ok(_) | Err(Unread::NotOffered) => String::new(),
        Err(why) => format!("; its longest time without a sign of life is not measured ({})", why.word()),
    };
    let took = human(Micros::try_from(end.duration_ms.saturating_mul(1000)).unwrap_or(Micros::MAX));
    Some(format!("{}: {} after {took}{quiet}", s.title, programs::ending(end)))
}

/// What the following of a run knows of a job.
#[derive(Default)]
struct Seen {
    /// Lines of its log that were shown or passed over.
    lines: usize,
    /// The step it was last seen in.
    step: String,
    /// Its end was shown.
    over: bool,
}

/// The state of a run that is followed: [`Follow::turn`] gives what is new since the last one.
pub struct Follow {
    run: u64,
    wanted: Vec<String>,
    seen: BTreeMap<u64, Seen>,
    first: bool,
}

impl Follow {
    /// Follows the jobs of `run` that `wanted` names.
    pub fn new(run: u64, wanted: &[String]) -> Follow {
        Follow {
            run,
            wanted: wanted.to_vec(),
            seen: BTreeMap::new(),
            first: true,
        }
    }

    /// The new lines, and whether the run is over. The server gives a log only whole, so a turn reads the logs of the jobs that run, and of one
    /// that has ended once more. Before the first turn only the last lines of a running job are new.
    pub fn turn(&mut self, c: &mut Client<'_>) -> Result<(Vec<String>, bool), String> {
        // First, so that a job that ends between the two reads is not missed.
        let over = c.run(self.run)?.ok_or("the server has no such run")?.finished();
        let all = c.job_times(self.run)?.ok_or("the server has no such run")?;
        let of = match chosen(&all, |j| &j.name, &self.wanted) {
            Ok(of) => of,
            Err(e) if over => return Err(e),
            // conformance: dropped-error — a job whose name is not made yet has none to choose by; it comes with a later turn, and the last one says it
            Err(_) => Vec::new(),
        };
        let first = std::mem::take(&mut self.first);
        let mut out = Vec::new();
        let mut ask: BTreeMap<u64, &JobTimes> = BTreeMap::new();
        for j in of {
            let ended = !j.conclusion.is_empty();
            let seen = self.seen.entry(j.id).or_default();
            if seen.over || j.started.is_none() || (ended && j.conclusion == "skipped") {
                continue;
            }
            if first && ended {
                // It was over before anybody looked: its end is news, its log is not.
                seen.over = true;
                out.push(end_of(j));
                continue;
            }
            ask.insert(j.id, j);
        }
        let ids: Vec<u64> = ask.keys().copied().collect();
        let seen = &mut self.seen;
        c.each_log(&ids, |id, text| {
            let (j, s) = (ask[&id], seen.entry(id).or_default());
            if let Some(step) = j.steps.iter().rev().find(|s| s.started.is_some() && s.completed.is_none())
                && s.step != step.name
            {
                s.step.clone_from(&step.name);
                out.push(format!("{} {} | step: {}", clock(step.started.unwrap_or(0)), j.name, step.name));
            }
            match text {
                Ok(Some(t)) => {
                    let lines = stamped(&t);
                    let from = if first { lines.len().saturating_sub(LAST) } else { s.lines };
                    out.extend(lines.iter().skip(from).map(|(at, l)| format!("{} {} | {l}", clock(*at), j.name)));
                    s.lines = lines.len().max(s.lines);
                }
                // The next turn asks again, but not for a job that is over.
                Ok(None) if j.conclusion.is_empty() => {}
                Ok(None) => out.push(format!("{} | not measured: it ended and the server has no log of it", j.name)),
                Err(e) => out.push(format!("{} | its log cannot be read now: {e}", j.name)),
            }
            if !j.conclusion.is_empty() {
                s.over = true;
                out.push(end_of(j));
            }
        });
        Ok((out, over))
    }
}

fn end_of(j: &JobTimes) -> String {
    let took = j
        .completed
        .zip(j.started)
        .map_or_else(String::new, |(to, from)| format!(" after {}", human(to - from)));
    format!("{} {} | job ended: {}{took}", clock(j.completed.unwrap_or(0)), j.name, j.conclusion)
}

/// Why the following of a run stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// The run is over.
    Over,
    /// The time is.
    Time,
    /// Nobody reads any more.
    Reader,
}

/// Follows a run, giving each line to `say`, which says whether somebody still reads. Between two turns `pause` waits; it answers `false` when
/// the time is over. A turn that fails is said and tried again: a server that is away for a moment ends nothing.
pub fn follow(c: &mut Client<'_>, mut run: Follow, pause: &mut dyn FnMut() -> bool, say: &mut dyn FnMut(&str) -> bool) -> Stopped {
    loop {
        let (lines, over) = run
            .turn(c)
            .unwrap_or_else(|e| (vec![format!("not measured: the server could not be asked: {e}")], false));
        if !lines.iter().all(|l| say(l)) {
            return Stopped::Reader;
        }
        if over {
            return Stopped::Over;
        }
        if !pause() {
            return Stopped::Time;
        }
    }
}
