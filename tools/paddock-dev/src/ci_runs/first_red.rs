//! The first real red of a run that still goes on (decision 933, roadmap 1994).
//!
//! A run goes on for up to half an hour after its first job failed. Whoever waits for it wants to know at once, and a landing wants to stop then.
//! [`judge`] says of one failed job whether it is a real red, and [`act`] what follows from that for a run of this role. Both are pure: a job's
//! facts go in, a typed answer comes out. [`Watch`] is the reader around them: it looks at a run's jobs and reads each newly failed job once.
//! [`shown`] asks the same of a run that was stopped.
//!
//! A real red needs proof. The job's log must be there and read to its end, with a test that failed both tries or a step that says what failed.
//! A fault of the server or a runner ends nothing. What can't be read is "not known": it is looked at again for a while, and the run goes on.

use super::client::{Client, RunInfo, TimedJob};
use super::green::{Reach, Touched};
use super::infra::{self, Fault};
use super::job_record::{LogShows, log_shows};
use super::logfind::Findings;
use super::role::{self, Role};
use super::step_log::{self, FirstError};
use super::{results, step};
use crate::job_outcome::JobOutcome;
use crate::plan_since::{StepProblem, failure_is_tests, job_key};
use std::collections::{BTreeMap, BTreeSet};

/// What is known of one failed job, read before it is judged.
#[derive(Debug, Clone)]
pub struct Facts {
    /// What its log shows about its end.
    pub shows: LogShows,
    /// Whether the infrastructure was at fault ([`infra::Classifier`]).
    pub fault: Fault,
    /// Whether it only reports another job's failure ([`infra::follows`]).
    pub follows: bool,
    /// Whether its first failed step had no action to run, because the server did not give it ([`infra::action_not_fetched_first`]).
    pub began_without_action: bool,
    /// Its tests.
    pub findings: Findings,
    /// Why it could not look, when it says so.
    pub blind: Option<String>,
    /// Whether only test steps failed; asked when no test failed both tries.
    pub only_tests: Result<(), StepProblem>,
    /// Why it is red: the error of its first failed step when that says why, then what the first failed test said.
    pub error: FirstError,
}

/// What one failed job is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Judgement {
    /// The code is at fault. Tests that failed both tries, or none when another step failed.
    Real {
        /// The tests that failed both tries.
        tests: Vec<String>,
        /// The first error.
        error: String,
        /// Whether the log says why. `false`: a step without tests failed, and only that is known.
        cause_known: bool,
    },
    /// Every failed test passed at its second try. Whether that blocks depends on what the change reaches.
    Flaky(Vec<String>),
    /// The infrastructure was at fault, or another job's failure is only reported.
    Infra(String),
    /// It can't be told from what is there.
    NotKnown {
        /// Why.
        why: String,
        /// Whether a later look can tell more (a log that isn't there yet).
        again: bool,
    },
}

/// What follows for the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// The run goes on, and nothing ends.
    Go,
    /// Whoever waits is told; the run goes on.
    Tell,
    /// Whoever waits is told, and the one that started the run stops it.
    Stop,
}

/// Judges one failed job.
pub fn judge(f: &Facts) -> Judgement {
    let unknown = |why: &str, again| Judgement::NotKnown { why: why.into(), again };
    match &f.fault {
        Fault::Infra(_) | Fault::RunnerLost(_) => return Judgement::Infra(f.fault.to_string()),
        Fault::RunnerNotKnown(_) | Fault::LogNotRead => return unknown(&f.fault.to_string(), true),
        Fault::Real => {}
    }
    match &f.shows {
        LogShows::Missing => return unknown("it has no log yet", true),
        LogShows::Unfinished(why) => return unknown(why, true),
        LogShows::Passed => return unknown("the server calls it failed and its log shows no failure", false),
        LogShows::Failure(_) => {}
    }
    if f.follows {
        return Judgement::Infra("it only reports the failure of another job".into());
    }
    if f.began_without_action {
        return unknown(
            "the server did not give its first failed step the action to run, so what failed after that says nothing about the code",
            false,
        );
    }
    if let Some(why) = &f.findings.broken {
        return unknown(&format!("its test report can't be read: {why}"), true);
    }
    let failed: Vec<String> = f.findings.failed.iter().chain(&f.findings.vitest_failed).cloned().collect();
    if !failed.is_empty() {
        return Judgement::Real {
            tests: failed,
            error: f.error.to_string(),
            cause_known: true,
        };
    }
    if let Some(why) = &f.blind {
        return unknown(why, false);
    }
    if !f.findings.flaky.is_empty() {
        match &f.only_tests {
            Ok(()) => return Judgement::Flaky(f.findings.flaky.iter().cloned().collect()),
            Err(StepProblem::Unknown(why)) => return unknown(why, false),
            Err(StepProblem::Other(_)) => {}
        }
    }
    match &f.error {
        FirstError::Cause(error) | FirstError::Failed(error) => Judgement::Real {
            tests: Vec::new(),
            error: error.clone(),
            cause_known: matches!(f.error, FirstError::Cause(_)),
        },
        FirstError::NotFound(why) => unknown(why, false),
    }
}

/// What a judged job means for a run of this role. `reached`: whether the change reaches a flaky test; `None` when that is not known.
///
/// A landing is stopped only for a red whose reason is known: a step that failed without saying why could have met a server that was gone.
pub fn act(role: Role, judged: &Judgement, reached: Option<bool>) -> Act {
    match (role, judged) {
        // These runs are there to find everything, and nobody repairs them while they go.
        (Role::Main | Role::Scheduled | Role::Rule54, _) => Act::Go,
        (Role::Landing, Judgement::Real { cause_known: true, .. }) => Act::Stop,
        (Role::Landing, _) => Act::Go,
        (Role::Trial | Role::Other, Judgement::Real { .. }) => Act::Tell,
        (Role::Trial | Role::Other, Judgement::Flaky(_)) if reached == Some(true) => Act::Tell,
        (Role::Trial | Role::Other, _) => Act::Go,
    }
}

/// A red that is told, with where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Red {
    /// The run.
    pub run: u64,
    /// The job.
    pub job: String,
    /// The job's id.
    pub job_id: u64,
    /// The job's page.
    pub url: String,
    /// What failed, in one line: the tests and the first error.
    pub what: String,
}

impl Red {
    fn of(run: &RunInfo, job: &TimedJob, judged: &Judgement) -> Red {
        Red {
            run: run.id,
            job: job.name.clone(),
            job_id: job.id,
            url: job.html_url.clone(),
            what: what(judged),
        }
    }

    /// The sentence that a wait and a landing print.
    pub fn line(&self) -> String {
        format!(
            "run {} has its first real red: job {:?}: {} ({})",
            self.run, self.job, self.what, self.url
        )
    }
}

/// How many tests a line names; the count says how many more there are.
const TESTS_NAMED: usize = 3;

fn what(judged: &Judgement) -> String {
    let named = |tests: &[String]| {
        let more = tests.len().saturating_sub(TESTS_NAMED);
        let first = tests[..tests.len().min(TESTS_NAMED)].join(", ");
        if more > 0 { format!("{first} and {more} more") } else { first }
    };
    match judged {
        Judgement::Real { tests, error, .. } if tests.is_empty() => error.clone(),
        Judgement::Real { tests, error, .. } => format!("failed both tries: {}; first error: {error}", named(tests)),
        Judgement::Flaky(tests) => format!("passed only at the second try, and the change reaches it: {}", named(tests)),
        Judgement::Infra(why) => why.clone(),
        Judgement::NotKnown { why, .. } => why.clone(),
    }
}

/// How often a job that can't be judged yet is looked at again: 20 looks are 5 minutes at the 15 seconds of `wait --ci-run`.
const LOOKS: u32 = 20;

/// What one look at a run found.
#[derive(Debug, Default)]
pub struct Look {
    /// The first real red, by the time the jobs ended.
    pub red: Option<Red>,
    /// What was seen and ends nothing, one line each; every line comes once.
    pub notes: Vec<String>,
}

/// What a change touched, asked for only when a flaky test needs it. `None`: not known.
pub type Reaches<'a> = &'a dyn Fn(&mut Client, &RunInfo) -> Option<Touched>;

/// The reader: it remembers which failed jobs of a run it has judged, so each log is read once.
#[derive(Default)]
pub struct Watch {
    /// Looks at each failed job so far; `None` when it is settled.
    seen: BTreeMap<u64, Option<u32>>,
    classifier: infra::Classifier,
    said_unread: bool,
    so_far: super::so_far::SoFar,
    looks: u32,
}

impl Watch {
    /// Looks at the ended jobs of `run`. An unread job list is a note and no answer: it must not end a wait that works without it.
    pub fn look(&mut self, client: &mut Client, run: &RunInfo, reaches: Reaches<'_>) -> Look {
        let mut found = Look::default();
        let role = role::of_run(run);
        if matches!(role, Role::Main | Role::Scheduled | Role::Rule54) {
            return found;
        }
        let jobs = match client
            .all_jobs(run.id)
            .and_then(|j| j.ok_or_else(|| "the server has no list of them".to_string()))
        {
            Ok(jobs) => jobs,
            Err(why) => {
                if !std::mem::replace(&mut self.said_unread, true) {
                    found.notes.push(format!(
                        "the jobs of run {} can't be read ({why}), so whether one is red is not known; they are looked at again",
                        run.id
                    ));
                }
                return found;
            }
        };
        self.said_unread = false;
        // Once a minute: each job that runs costs one question, and a trial has a dozen of them.
        if self.looks.is_multiple_of(STILL_EVERY) {
            found.notes.extend(self.so_far.look(client, &jobs));
        }
        self.looks += 1;
        for job in failed_in_order(&jobs) {
            let looks = match self.seen.get(&job.id) {
                Some(None) => continue,
                Some(Some(n)) => *n + 1,
                None => 1,
            };
            // per-item: the server has no bulk log call, and a failed job is read once, or a few times until its log is there
            let judged = judge_job(client, &mut self.classifier, run, job).unwrap_or_else(|why| Judgement::NotKnown {
                why: format!("its log can't be read: {why}"),
                again: true,
            });
            if let Judgement::NotKnown { again: true, why } = &judged {
                self.seen.insert(job.id, (looks < LOOKS).then_some(looks));
                if looks == 1 || looks == LOOKS {
                    let then = if looks == 1 {
                        "it is looked at again"
                    } else {
                        "it is not looked at any more"
                    };
                    found.notes.push(format!(
                        "job {:?} failed; whether the code is at fault is not known: {why}; {then}, and the run goes on",
                        job.name
                    ));
                }
                continue;
            }
            self.seen.insert(job.id, None);
            let reached = match &judged {
                Judgement::Flaky(tests) if role == Role::Trial => reaches_one(client, run, &jobs, job, tests, reaches),
                _ => None,
            };
            let act = act(role, &judged, reached);
            let what = what(&judged);
            if act == Act::Go {
                found.notes.push(match &judged {
                    Judgement::Flaky(tests) => format!(
                        "job {:?} failed only on tests that passed at their second try ({}); {}; the run goes on",
                        job.name,
                        tests.join(", "),
                        match reached {
                            Some(false) => "the change does not reach them",
                            _ => "whether they block is judged at the run's end",
                        }
                    ),
                    Judgement::NotKnown { .. } => {
                        format!(
                            "job {:?} failed; whether the code is at fault is not known: {what}; the run goes on",
                            job.name
                        )
                    }
                    Judgement::Infra(_) => format!("job {:?} failed, and not because of the code: {what}; the run goes on", job.name),
                    Judgement::Real { .. } => {
                        format!(
                            "job {:?} failed and does not say why: {what}; the landing is not stopped for that",
                            job.name
                        )
                    }
                });
                continue;
            }
            found.red = Some(Red::of(run, job, &judged));
            break;
        }
        found
    }
}

/// The real red that a run had shown, whatever became of the run after it: the first by the time the jobs ended. A run that is stopped or
/// replaced ends "cancelled", and only its jobs still know. A job that proves nothing is a note; a log that could not be read is an error,
/// unless another job is really red.
///
/// A step that failed without a reason is no proof here: a stop makes steps fail like that.
pub fn shown(client: &mut Client, run: &RunInfo) -> Result<Look, String> {
    let jobs = client
        .all_jobs(run.id)?
        .ok_or_else(|| format!("the server has no list of the jobs of run {}", run.id))?;
    let mut classifier = infra::Classifier::default();
    let mut found = Look::default();
    let mut unread = None;
    for job in failed_in_order(&jobs) {
        // per-item: the server has no bulk log call; it ends at the first real red
        let judged = match judge_job(client, &mut classifier, run, job) {
            Ok(judged) => judged,
            Err(why) => {
                unread.get_or_insert(format!("the log of job {:?} can't be read: {why}", job.name));
                continue;
            }
        };
        if matches!(judged, Judgement::Real { cause_known: true, .. }) {
            found.red = Some(Red::of(run, job, &judged));
            break;
        }
        found.notes.push(format!(
            "job {:?} of run {} failed, and it proves no red: {}",
            job.name,
            run.id,
            what(&judged)
        ));
    }
    match unread {
        Some(why) if found.red.is_none() => Err(why),
        _ => Ok(found),
    }
}

/// Whether a job of `run` failed because of the code, a test that passed its second try included; the run may still go, or was stopped.
pub fn tests_failed(client: &mut Client, run: &RunInfo) -> Result<bool, String> {
    let jobs = client
        .all_jobs(run.id)?
        .ok_or_else(|| format!("the server has no list of the jobs of run {}", run.id))?;
    let mut classifier = infra::Classifier::default();
    for job in failed_in_order(&jobs) {
        // per-item: the server has no bulk log call; it ends at the first such job
        match judge_job(client, &mut classifier, run, job)? {
            Judgement::Real { cause_known: true, .. } | Judgement::Flaky(_) => return Ok(true),
            Judgement::Real { cause_known: false, .. } | Judgement::Infra(_) | Judgement::NotKnown { .. } => {}
        }
    }
    Ok(false)
}

/// The failed jobs, the first to end first.
fn failed_in_order(jobs: &[TimedJob]) -> Vec<&TimedJob> {
    let mut failed: Vec<&TimedJob> = jobs.iter().filter(|j| j.outcome == JobOutcome::Failed && !j.is_caller()).collect();
    failed.sort_by(|a, b| a.end.unwrap_or(f64::MAX).total_cmp(&b.end.unwrap_or(f64::MAX)));
    failed
}

/// Tells `./dev wait --ci-run` of the first real red.
pub struct Teller<'a> {
    watch: Watch,
    reaches: Reaches<'a>,
    /// Looks so far, and what was said last of a run that stands still.
    looks: u32,
    said: Option<String>,
    now: fn() -> i64,
}

/// Every so many looks it is asked whether the run stands still, and what the jobs that run have shown: once a minute at the 15 seconds of
/// `wait --ci-run`.
const STILL_EVERY: u32 = 4;

impl<'a> Teller<'a> {
    /// `reaches` says what a trial changed.
    pub fn new(reaches: Reaches<'a>) -> Teller<'a> {
        Teller {
            watch: Watch::default(),
            reaches,
            looks: 0,
            said: None,
            now: super::forgotten::now,
        }
    }
}

impl crate::wait::RunLook for Teller<'_> {
    fn look(&mut self, on: crate::wait::OnServer<'_>, run: &serde_json::Value) -> crate::wait::Seen {
        let mut client = Client::new(on.http, on.server, on.repo, on.token);
        let run = RunInfo::from_json(run);
        let mut look = self.watch.look(&mut client, &run, self.reaches);
        if self.looks.is_multiple_of(STILL_EVERY)
            && let Some(still) = super::forgotten::told(&mut client, &run, (self.now)())
            && self.said.as_ref() != Some(&still)
        {
            look.notes.push(still.clone());
            self.said = Some(still);
        }
        self.looks += 1;
        crate::wait::Seen {
            told: look.red.map(|red| red.line()),
            notes: look.notes,
        }
    }
}

/// Whether the change of a trial reaches one of the flaky `tests` of `job`; a test that can't be placed counts as reached, as at the run's end.
fn reaches_one(
    client: &mut Client,
    run: &RunInfo,
    jobs: &[TimedJob],
    job: &TimedJob,
    tests: &[String],
    reaches: Reaches<'_>,
) -> Option<bool> {
    let touched = reaches(client, run)?;
    let touched = Touched {
        expected: super::verdict::run_expected(client, jobs),
        ..touched
    };
    Some(
        tests
            .iter()
            .any(|t| !matches!(touched.reaches_test(&job.name, t), Reach::Untouched(_))),
    )
}

/// The most characters of what a failed test said.
const WORDS: usize = 300;

/// What the first of the `failed` tests that says anything said in `log` as it panicked: the place and its message. The step's own last line is
/// "test run failed" whatever failed.
fn own_words(log: &str, failed: &BTreeSet<String>) -> Option<String> {
    let said = crate::nextest_log::Panics::of(log);
    let (at, message) = failed.iter().find_map(|test| said.of_test(test).split_first())?;
    let words = if message.is_empty() {
        at.clone()
    } else {
        format!("{at} {}", message.join("; "))
    };
    Some(step_log::clip(&format!("panicked at {words}"), WORDS))
}

/// Judges one failed job from what the server has of it. An error: its log could not be read this time, which says nothing about the job. A log
/// that is not there is an answer.
fn judge_job(client: &mut Client, classifier: &mut infra::Classifier, run: &RunInfo, job: &TimedJob) -> Result<Judgement, String> {
    let log = client.log(job.id)?;
    let fault = classifier.classify(client, job, log.as_deref());
    let shows = log_shows(log.as_deref());
    let whole = log
        .as_deref()
        .filter(|_| matches!(shows, LogShows::Failure(_)) && fault == Fault::Real);
    let (findings, blind, only_tests) = match whole {
        None => (
            Findings::default(),
            None,
            Err(StepProblem::Unknown("its log was not read to its end".into())),
        ),
        Some(log) => (
            results::of_job(client, run.id, run.run_attempt.max(1), &job.name, log).findings,
            step::looks::said_in(log).or_else(|| {
                let step = job.failed_spans.first()?;
                step_log::not_measured(log, step).then(|| format!("step {:?} could not look", step.name))
            }),
            job_key(log)
                .ok_or_else(|| StepProblem::Unknown(format!("the log of job {:?} names no workflow job", job.name)))
                .and_then(|key| failure_is_tests(run.workflow(), &key, &job.failed_steps, log)),
        ),
    };
    let of_step = step_log::first_error(log.as_deref(), job.failed_spans.first());
    let error = match (of_step, whole.and_then(|log| own_words(log, &findings.failed))) {
        // An earlier step, a lint for example, can be red as well: tests go on after it.
        (FirstError::Cause(why), Some(words)) => FirstError::Cause(format!("{why}; then a test {words}")),
        (_, Some(words)) => FirstError::Cause(words),
        (of_step, None) => of_step,
    };
    Ok(judge(&Facts {
        shows,
        fault,
        follows: infra::follows(job, log.as_deref()),
        began_without_action: infra::action_not_fetched_first(job, log.as_deref()),
        findings,
        blind,
        only_tests,
        error,
    }))
}

/// What a trial's change touched: the plan of its merge commit against its first parent, read in the clone at `root`.
pub fn trial_touched(root: &std::path::Path, client: &mut Client, run: &RunInfo) -> Option<Touched> {
    let not_known = format!("the parents of {} are not known", crate::git::short(&run.head_sha));
    let parents = crate::log_text::or_warn(client.commit_parents(&run.head_sha), &not_known).flatten()?;
    super::green::plan_touched_range(root, parents.first()?, &run.head_sha)
}

#[cfg(test)]
mod tests;
