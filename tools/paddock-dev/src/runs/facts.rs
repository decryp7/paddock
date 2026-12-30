// ci-runs-reader: takes the client's types; it asks no server and gives no verdict on a commit
//! The [`Report`] of one run from what was read of it ([`Raw`]). Pure: it asks nothing and reads no clock.

use super::advice::{self, Advice, NoPlace, Spent};
use super::before::{self, Earlier};
use super::compare;
use super::dev_waits::{self, Did, On, Waited};
use super::load;
use super::log::{Ending, RedRun, stamped};
use super::machines::AtRed;
use super::model::Micros;
use super::needs::{Files, Row, Said};
use super::page;
use super::programs::JobPrograms;
use super::repeat;
use super::report::{
    Asked, Blind, BlindTest, BusyShare, CacheUse, Cause, Chain, Counted, Curve, Failure, Gap, Here, Holder, Job, JobAt, JobLoad, Kind,
    LastLine, LeftOut, Link, Load, Machine, NotMeasured, OtherWork, Outcome, Places, Program, Quiet, Repeat, Report, Run, RunOutcome,
    Share, Step, Time, TimePart, Used, Wait, WaitedFor, Warned,
};
use super::schedule;
use super::step_begin;
use super::warnings;
use super::worklog::{self, Kinds, Span};
use crate::ci_runs::client::{JobTimes, ListedJob, RunInfo, WholeJob};
use crate::ci_runs::job_record::RECORD_STEP;
use crate::ci_runs::step::looks::{self, Blinds, blinds, warns};
use crate::job_outcome::JobOutcome;
use crate::nextest_log;
use crate::run_scope::Declared;
use crate::shown::{Known, Shown, log_text, safe};
use paddock_cli::outcome::Measured;
use paddock_run::mask::Secrets;
use regex::Regex;
use std::collections::BTreeMap;
use std::sync::LazyLock;

/// A job that begins this soon after the one that it needs has waited for nothing else.
const PROMPT: Micros = 20_000_000;

/// What was read of a run, each part with the reason when it could not be read.
pub(super) struct Raw {
    /// The run.
    pub run: RunInfo,
    /// Its page on the server.
    pub url: String,
    /// The jobs of its newest attempt, in the order of the report ([`in_order`]).
    pub jobs: Vec<WholeJob>,
    /// Its workflow file and the ones it calls.
    pub files: Files,
    /// The workflow file whose jobs the plan chooses.
    pub planned: String,
    /// Every job of the server around its time, for the ones that held a place.
    pub near: Result<Vec<ListedJob>, String>,
    /// What the logs said, by job: of its own jobs that ran, and of others that may have held one up.
    pub logs: BTreeMap<u64, Result<Digest, String>>,
    /// Why its red jobs are red.
    pub red: Result<RedRun, String>,
    /// How the machines were while its tests failed, for each red job.
    pub machines: Result<Vec<Vec<AtRed>>, String>,
    /// The record of each job that ran, or why it was not read, for the job or for all.
    pub records: Result<BTreeMap<u64, Result<JobPrograms, String>>, String>,
    /// The runs before it that say whether its tests could look there.
    pub earlier: Result<Vec<Earlier>, String>,
    /// The pages of earlier runs that its times can stand beside.
    pub usual: Result<Vec<Report>, String>,
    /// Words of a warning about a helper that should work, in lower case.
    pub helpers: Vec<String>,
    /// What its plan chose; `None` when it kept none.
    pub scope: Result<Option<Declared>, String>,
    /// The first line of the commit; `None` when the server has no such commit.
    pub message: Result<Option<String>, String>,
    /// What must not be shown.
    pub secrets: Secrets,
    /// When the server was asked.
    pub now: Micros,
}

/// What the page needs of a log. A run has up to 30 MB of them.
#[derive(Debug, Clone, Default)]
pub(super) struct Digest {
    /// What the job did, one after the other.
    pub work: Vec<Span>,
    /// The steps that did something, by their beginning in the log.
    pub steps: Vec<(Micros, String)>,
    /// When the last of them was over.
    pub over: Option<Micros>,
    /// The waits that `./dev` tells of.
    pub waits: Vec<Waited>,
    /// What others may have waited for.
    pub did: Vec<Did>,
    /// Its last line.
    pub last: Option<(Micros, String)>,
    /// How far the machine's clock was from the server's, when that is too much for the times above to be used.
    pub clock_off: Option<Micros>,
    /// Why it is not whole, when it shows that.
    pub cut: Option<String>,
    /// Its lines that are warnings.
    pub warned: Vec<String>,
    /// Its tests that could not look.
    pub blinds: Blinds,
    /// Its tests that ended well, each as often as it did: a test that could not look is among them.
    pub passed: Vec<String>,
    /// How many tests its test runs ran and left out; `None` when no test run has a sum.
    pub tests: Option<Counted>,
}

static SUM: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\s+Summary \[[^\]]*\]\s+(\d+)(?:/\d+)? tests? run: .*?(?:, (\d+) skipped)?$").ok());

/// A job's log begins this soon after the server gave the job to its machine: 4 seconds were the most in 163 logs. More is a clock that is off.
const CLOCK: Micros = 60_000_000;

/// Reads the log of `job`.
pub(super) fn digest(log: &str, job: &JobTimes, kinds: &Kinds) -> Digest {
    let lines = stamped(log);
    let (start, end) = (job.started.unwrap_or(0), job.completed.unwrap_or(0));
    let mut tests: Option<Counted> = None;
    for sum in lines.iter().filter_map(|(_, l)| SUM.as_ref()?.captures(l)) {
        // A number too large to read is none that nextest wrote.
        let number = |n: usize| sum.get(n).map_or(Some(0), |m| m.as_str().parse::<u64>().ok());
        if let (Some(ran), Some(left)) = (number(1), number(2)) {
            let all = tests.get_or_insert(Counted { ran: 0, left_out: 0 });
            (all.ran, all.left_out) = (all.ran + ran, all.left_out + left);
        }
    }
    let with_steps = step_begin::put_in(lines.clone(), &step_begin::worked(&job.steps));
    let blinds = blinds(log);
    Digest {
        work: worklog::spans(&with_steps.lines, kinds, start, end),
        steps: with_steps.steps,
        over: with_steps.over,
        waits: dev_waits::waits(&lines, end),
        did: dev_waits::did(&lines),
        last: last_line(log, &lines),
        clock_off: job.started.and_then(|start| {
            let first = lines.iter().map(|(at, _)| *at).find(|at| *at > 0)?;
            Some(first - start).filter(|off| off.abs() > CLOCK)
        }),
        cut: crate::ci_runs::logfind::read(log).broken,
        // The page names the tests that could not look in a section of their own.
        warned: warnings::lines(log)
            .into_iter()
            .filter(|l| blinds.tests.is_empty() || !warns(l))
            .collect(),
        blinds,
        passed: nextest_log::passes(log),
        tests,
    }
}

/// The last of a log's `lines` that says something. A log that was cut off can end inside the time that stands before each line; those few
/// digits are no line.
fn last_line(log: &str, lines: &[(Micros, String)]) -> Option<(Micros, String)> {
    const TIME: &str = "0000-00-00T00:00:00.0000000Z";
    let torn = !log.ends_with('\n')
        && log.lines().next_back().is_some_and(|l| {
            let as_form = |b: u8| if b.is_ascii_digit() { b'0' } else { b };
            let form: Vec<u8> = l.bytes().map(as_form).collect();
            TIME.as_bytes().starts_with(&form)
        });
    let whole = &lines[..lines.len() - usize::from(torn)];
    whole.iter().rev().find(|(at, l)| *at > 0 && !l.trim().is_empty()).cloned()
}

/// The jobs as the report has them: by their start, those without one last.
pub(super) fn in_order(mut jobs: Vec<WholeJob>) -> Vec<WholeJob> {
    jobs.sort_by_key(|j| (!ran(j), j.times.started, j.times.id));
    jobs
}

/// Whether a machine worked on it: it has a log, and a place in the time.
pub(super) fn ran(j: &WholeJob) -> bool {
    did_something(j) && j.times.started.is_some()
}

/// Whether a machine worked on it, also when the server does not say since when.
fn did_something(j: &WholeJob) -> bool {
    j.timed.outcome != JobOutcome::Skipped && !j.times.is_caller() && !j.timed.never_ran()
}

/// Why a job that ran has no place in the schedule: its start or its machine is missing.
fn lost(job: &Job) -> Option<Shown> {
    let started = job.started.as_ref().err();
    started.or(job.machine.as_ref().err()).cloned()
}

/// The job as the reader of the workflow files takes it.
pub(super) fn row(j: &WholeJob) -> Row<'_> {
    Row {
        id: j.times.id,
        name: &j.times.name,
        created: j.times.created,
        ended: j.times.completed,
        runs: ran(j) && j.times.completed.is_none(),
        calls: j.times.is_caller(),
    }
}

/// The report of the run.
pub(super) fn report(raw: &Raw) -> Report {
    let f = Facts::of(raw);
    let mut report = Report {
        run: f.run(),
        jobs: (0..raw.jobs.len()).map(|i| f.job(i)).collect(),
        chain: Err("it is not worked out yet".into()),
        time: Err("it is not worked out yet".into()),
        failures: f.failures(),
        not_measured: Ok(f.not_measured()),
        load: Ok(f.load()),
        here: Here::NotAsked,
        repeat: Ok(f.repeat()),
        beside: Err("it is not worked out yet".into()),
        advice: Err("it is not worked out yet".into()),
    };
    let ended = report.ended();
    (report.chain, report.time) = match ended.and_then(|ended| f.chain(&report.jobs, ended)) {
        Ok(chain) => {
            let time = f.time(&chain);
            (Ok(chain), time)
        }
        Err(why) => (Err(why.clone()), Err(why)),
    };
    // It takes the waits of the run from its time.
    report.beside = compare::of(&report, &raw.usual, &raw.secrets);
    report.advice = Ok(f.advice(&report));
    report
}

/// The tests of the run that could not look.
pub(super) fn could_not_look(raw: &Raw) -> Vec<before::Asked> {
    let f = Facts::of(raw);
    // conformance: dropped-error — a log that can't be read names no test, and "Not measured" counts it
    let blinds = |i: usize| f.of_log(i).ok().flatten().map(|d| &d.blinds.tests[..]).unwrap_or_default();
    let all = (0..raw.jobs.len()).flat_map(|i| blinds(i).iter().map(move |b| (i, b)));
    all.map(|(i, b)| f.asked_of(i, b)).collect()
}

/// Whether something of the report asks for the jobs of other runs: a job of the chain waited for a place on its machine, or a job for a work
/// that no log of this run tells of.
pub(super) fn asks_for_others(raw: &Raw) -> bool {
    let f = Facts::of(raw);
    let report = report(raw);
    let place = |l: &Link| matches!(l.cause, Cause::Place { .. });
    // conformance: dropped-error — a chain that nobody can work out has no place in it
    let place = report.chain.is_ok_and(|c| c.links.iter().any(place));
    let alone = |i: usize| {
        // conformance: dropped-error — a log that can't be read tells of no wait, and the job itself has the reason
        let waits = f.of_log(i).ok().flatten().map_or(&[][..], |d| &d.waits);
        waits.iter().any(|w| dev_waits::may_be_told(w) && f.held_by(i, w).is_err())
    };
    place || (0..raw.jobs.len()).any(alone)
}

/// The raw facts with what each job waited for and how it ended.
struct Facts<'a> {
    raw: &'a Raw,
    said: Vec<Said>,
    outcomes: Vec<Outcome>,
    /// The run's jobs by their places, then every other job that ran around it.
    all: Vec<schedule::Job>,
}

impl<'a> Facts<'a> {
    fn of(raw: &'a Raw) -> Facts<'a> {
        let rows: Vec<Row<'_>> = raw.jobs.iter().map(row).collect();
        let said = raw.files.say(&rows, micros(&raw.run.created_at));
        let mut f = Facts {
            raw,
            said,
            outcomes: Vec::new(),
            all: Vec::new(),
        };
        f.outcomes = f.outcomes();
        f.all = f.all();
        f
    }

    fn safe(&self, text: &str) -> Shown {
        safe(&self.raw.secrets, text)
    }

    fn known<T>(&self, value: Result<T, String>) -> Known<T> {
        value.map_err(|e| self.safe(&e))
    }

    fn run(&self) -> Run {
        let r = &self.raw.run;
        let branch = Some(r.git_ref()).filter(|g| !g.is_empty()).unwrap_or(&r.head_branch);
        let branch = ["refs/heads/", "refs/tags/"]
            .iter()
            .find_map(|p| branch.strip_prefix(p))
            .unwrap_or(branch);
        let named = |name: &str, none: &'static str| if name.is_empty() { Err(none.into()) } else { Ok(self.safe(name)) };
        Run {
            id: r.id,
            attempt: r.run_attempt.max(1),
            url: self.safe(&self.raw.url),
            workflow: self.safe(r.workflow().rsplit('/').next().unwrap_or_default()),
            role: crate::ci_runs::role::of_run(r),
            title: match &self.raw.message {
                Ok(Some(message)) => match self.safe(message.lines().next().unwrap_or_default()) {
                    shown if shown.as_str().trim().is_empty() => Err("it is empty, or has only characters that nobody sees".into()),
                    shown => Ok(shown),
                },
                Ok(None) => Err("the server has no such commit".into()),
                Err(why) => Err(self.safe(why)),
            },
            commit: self.safe(&r.head_sha),
            // says-none: the server answered, and its answer lacks this
            git_ref: named(branch, "the server names no branch"),
            asked: repeat::asked(r),
            compared_with: match &self.raw.scope {
                Ok(Some(d)) => match &d.base {
                    Some(base) => Ok(Some(self.safe(base))),
                    None if d.need_whole && repeat::ran_whole(r) => Ok(None),
                    None => Err("its plan names no commit that it compared with".into()),
                },
                Ok(None) => Err("the run kept no plan".into()),
                Err(why) => Err(self.safe(why)),
            },
            created: micros(&r.created_at).ok_or_else(|| "the server gives no time".into()),
            as_of: self.raw.now,
        }
    }

    /// How each job ended. A calling job is red with the jobs that it called, so it is told from them.
    fn outcomes(&self) -> Vec<Outcome> {
        let red: BTreeMap<u64, &Ending> = match &self.raw.red {
            Ok(red) => red.red.iter().map(|j| (j.id, &j.ending)).collect(),
            // The section of the red jobs gives the reason; the server's word stays below
            Err(_) => BTreeMap::new(),
        };
        let own = |i: usize| match &self.raw.jobs[i].timed.outcome {
            JobOutcome::Passed => Outcome::Passed,
            JobOutcome::Cancelled => Outcome::Cancelled,
            JobOutcome::Unfinished => Outcome::Open,
            JobOutcome::Unknown(word) => Outcome::NotKnown(self.safe(&format!("the server calls it {word:?}"))),
            JobOutcome::Skipped => Outcome::DidNotRun(self.why_not(i)),
            JobOutcome::Failed => match red.get(&self.raw.jobs[i].times.id) {
                Some(Ending::NotMeasured) => Outcome::NotMeasured,
                Some(Ending::NotKnown(why)) => Outcome::NotKnown(self.safe(why)),
                Some(Ending::Failed) | None => Outcome::Failed,
            },
        };
        let own: Vec<Outcome> = (0..self.raw.jobs.len()).map(own).collect();
        let whole = |i: usize| match (&own[i], &self.said[i].needs) {
            (Outcome::Failed, Ok(called)) if self.raw.jobs[i].times.is_caller() => {
                let any = |o: Outcome| called.iter().any(|k| own[*k] == o);
                match any(Outcome::NotMeasured) && !any(Outcome::Failed) {
                    true => Outcome::NotMeasured,
                    false => Outcome::Failed,
                }
            }
            (o, _) => (*o).clone(),
        };
        (0..own.len()).map(whole).collect()
    }

    /// Why the job was left out.
    fn why_not(&self, i: usize) -> Known<Shown> {
        let name = &self.raw.jobs[i].times.name;
        let (file, conditional) = self.said[i].declared.clone().unwrap_or_default();
        // Why there is no plan stands with the run; without it only the needs can tell
        let plan = self
            .raw
            .scope
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            // It says nothing of the jobs of another file.
            .filter(|d| !d.expected.is_empty() && file == self.raw.planned);
        if let Some(plan) = plan
            && !plan.expected.contains_key(name)
        {
            return Ok(match repeat::asked(&self.raw.run) {
                Asked::Whole => "the plan left it out: the change does not reach it".into(),
                Asked::FailedOf(run) => self.safe(&format!("the run was started only for what had failed in run {run}")),
                Asked::Part => "the run was started for a part of the work".into(),
            });
        }
        let needs = match &self.said[i].needs {
            Ok(needs) => needs,
            Err(why) => return Err(self.safe(why)),
        };
        // A job is left out when one that it needs did not pass, unless its condition says otherwise. One that ran explains more than one that
        // was left out itself.
        let needs = || needs.iter().map(|k| &self.raw.jobs[*k]);
        let red = needs().find(|k| !matches!(k.timed.outcome, JobOutcome::Passed | JobOutcome::Skipped));
        let left_out = needs().find(|k| k.timed.outcome == JobOutcome::Skipped).filter(|_| !conditional);
        match red.or(left_out) {
            // says-none: the needed job was read, with its ending
            Some(k) => Ok([self.safe(&k.times.name), ", which it needs, did not pass".into()].into()),
            None if conditional => {
                let file = file.rsplit('/').next().unwrap_or_default();
                Ok(self.safe(&format!("its condition in {file} was not met")))
            }
            None => Err("everything that it needs passed, and the run kept no reason".into()),
        }
    }

    fn job(&self, i: usize) -> Job {
        let WholeJob { timed, times } = &self.raw.jobs[i];
        let outcome = self.outcomes[i].clone();
        let calls = times.is_caller();
        // One that never began, or is not over, has no such time; of every other one it is missing.
        let not_begun = matches!(outcome, Outcome::DidNotRun(_) | Outcome::Open | Outcome::Cancelled) || calls;
        let time = |t: Option<Micros>, may_lack: bool, what: &'static str| match t {
            None if !may_lack => Err(what.into()),
            t => Ok(t),
        };
        let machine = |name: &String| Machine {
            name: self.safe(name),
            labels: timed.labels.iter().map(|l| self.safe(l)).collect(),
        };
        Job {
            id: times.id,
            name: self.safe(&times.name),
            url: self.safe(&timed.html_url),
            calls,
            optional: self.known(self.said[i].optional.clone()),
            machine: match &times.runner {
                None if !not_begun => Err("the server names no machine".into()),
                name => Ok(name.as_ref().map(machine)),
            },
            created: match times.created {
                None => Err("the server gives no time".into()),
                Some(at) if times.started.is_some_and(|began| began < at) => Err("a later try listed it again".into()),
                Some(at) => Ok(at),
            },
            // says-none: the server answered, and its answer lacks this
            started: time(times.started, not_begun, "the server gives no start"),
            ended: time(times.completed, not_begun, "the server gives no end"),
            needs: match &self.said[i].needs {
                Ok(needs) => Ok(needs.iter().map(|k| JobAt(*k)).collect()),
                Err(why) => Err(self.safe(why)),
            },
            steps: self.steps(i),
            waits: self.waits(i),
            last_line: self.of_log(i).map(|d| {
                let d = d?;
                let (at, text) = d.last.as_ref()?;
                Some(LastLine {
                    at: self.clock(d).map(|()| *at),
                    text: log_text(&self.raw.secrets, text),
                    cut: d.cut.as_ref().map(|why| log_text(&self.raw.secrets, why)),
                })
            }),
            tests: self.of_log(i).and_then(|d| match d {
                Some(Digest { cut: Some(why), .. }) => Err(log_text(&self.raw.secrets, why)),
                d => Ok(d.and_then(|d| d.tests)),
            }),
            outcome,
        }
    }

    fn steps(&self, i: usize) -> Vec<Step> {
        let step = |s: &crate::ci_runs::client::StepTimes| {
            let outcome = match JobOutcome::from_api(&s.conclusion) {
                JobOutcome::Passed => Outcome::Passed,
                JobOutcome::Failed => Outcome::Failed,
                JobOutcome::Cancelled => Outcome::Cancelled,
                JobOutcome::Skipped => Outcome::DidNotRun(Err("the server does not say why".into())),
                JobOutcome::Unfinished => Outcome::Open,
                JobOutcome::Unknown(word) => Outcome::NotKnown(self.safe(&format!("the server calls it {word:?}"))),
            };
            let may_lack = matches!(outcome, Outcome::DidNotRun(_) | Outcome::Open | Outcome::Cancelled);
            let time = |t: Option<Micros>, what: &'static str| if t.is_none() && !may_lack { Err(what.into()) } else { Ok(t) };
            Step {
                name: self.safe(&s.name),
                // says-none: the server answered, and its answer lacks this
                started: time(s.started, "the server gives no start"),
                ended: time(s.completed, "the server gives no end"),
                outcome,
            }
        };
        self.raw.jobs[i].times.steps.iter().map(step).collect()
    }

    /// What the log of `i` said; `None` when it did not run.
    fn of_log(&self, i: usize) -> Known<Option<&Digest>> {
        let j = &self.raw.jobs[i];
        match self.raw.logs.get(&j.times.id) {
            Some(Ok(d)) => Ok(Some(d)),
            Some(Err(why)) => Err(self.safe(why)),
            None if ran(j) => Err("its log was not read".into()),
            None => Ok(None),
        }
    }

    /// The times of a log are those of its machine.
    fn clock(&self, d: &Digest) -> Known<()> {
        let off = |off: Micros| Err(self.safe(&format!("the machine's clock is {} s off", off / 1_000_000)));
        d.clock_off.map_or(Ok(()), off)
    }

    fn waits(&self, i: usize) -> Known<Vec<Wait>> {
        let Some(d) = self.of_log(i)? else { return Ok(Vec::new()) };
        self.clock(d)?;
        let wait = |w: &Waited| Wait {
            from: w.from,
            to: if w.said {
                Ok(w.to)
            } else {
                Err("its log does not say when that was over".into())
            },
            on: match &w.on {
                On::Room => WaitedFor::Room,
                On::Work(work) => WaitedFor::Other(OtherWork {
                    what: self.work_words(work),
                    held_by: self.held_by(i, w),
                }),
            },
        };
        Ok(d.waits.iter().map(wait).collect())
    }

    /// The words for a work. A key of 40 characters says no more to a person than its beginning.
    fn work_words(&self, work: &str) -> Shown {
        self.safe(&work.split(' ').map(short_key).collect::<Vec<_>>().join(" "))
    }

    /// The job on the same machine whose log says that it did what `i` waited for.
    fn held_by(&self, i: usize, w: &Waited) -> Known<Holder> {
        let did_it = |k: &usize| {
            let digest = self.raw.logs.get(&self.all[*k].id);
            // A log that can't be read names nobody, and then the holder is not known.
            digest.is_some_and(|d| d.as_ref().is_ok_and(|d| d.did.iter().any(|did| dev_waits::held(w, did))))
        };
        let on_it = |k: &usize| *k != i && self.all[*k].pool == self.all[i].pool;
        let who = (0..self.all.len()).filter(on_it).find(did_it);
        match who {
            Some(k) => Ok(self.holder(k)),
            None => Err("no log that was read names it".into()),
        }
    }

    fn holder(&self, k: usize) -> Holder {
        if k < self.raw.jobs.len() {
            return Holder::Job(JobAt(k));
        }
        Holder::OtherRun {
            run: self.all[k].run,
            job: self.safe(&self.all[k].name),
        }
    }

    /// The run's jobs, each at its place, then the other ones that ran around it.
    fn all(&self) -> Vec<schedule::Job> {
        let run = self.raw.run.id;
        let job = |j: &JobTimes, run: u64, past: bool| {
            let start = j.started?;
            Some(schedule::Job {
                id: j.id,
                run,
                name: j.name.clone(),
                pool: j.runner.clone()?,
                created: start,
                start,
                end: j.completed?.max(start),
                needs: Vec::new(),
                red: false,
                again: false,
                past,
            })
        };
        let own = self.raw.jobs.iter().enumerate().map(|(i, j)| {
            let there = job(&j.times, run, false).filter(|_| ran(j));
            // One that did not run keeps its place in the list and is no part of the schedule.
            let mut own = there.unwrap_or_else(|| schedule::Job {
                id: j.times.id,
                run,
                name: j.times.name.clone(),
                pool: String::new(),
                created: 0,
                start: 0,
                end: 0,
                needs: Vec::new(),
                red: false,
                again: false,
                past: true,
            });
            if !own.past {
                // A job that an earlier try ran keeps the times of that one, and began before it was listed again.
                own.created = j.times.created.unwrap_or(own.start).min(own.start);
                own.again = self.raw.run.run_attempt > 1 && j.times.created.is_some_and(|c| c <= own.start);
                // The chain ends at a job whose needs are not known, and says why
                let needs = self.said[i].needs.as_deref().unwrap_or_default();
                own.needs = needs.iter().copied().filter(|k| ran(&self.raw.jobs[*k])).collect();
            }
            own
        });
        let own: Vec<schedule::Job> = own.collect();
        let mut all = own;
        // `place` gives the reason where nobody is found
        let near = self.raw.near.as_deref().unwrap_or_default();
        let others = super::why::executions(near).into_iter().filter(|(j, past)| j.run != run || *past);
        all.extend(others.filter_map(|(j, _)| job(&j.times, j.run, true)));
        all
    }

    fn chain(&self, jobs: &[Job], ended: Micros) -> Known<Chain> {
        let own = || (0..jobs.len()).filter(|i| !self.all[*i].past);
        let failed = |i: &usize| jobs[*i].outcome == Outcome::Failed && jobs[*i].optional == Ok(false);
        let first_failure = own().filter(failed).min_by_key(|i| self.all[*i].end);
        let last = first_failure.or_else(|| own().max_by_key(|i| self.all[*i].end));
        let last = last.ok_or("none of its jobs ran")?;
        if let Some(why) = self.may_be_another(jobs, first_failure, last) {
            return Err(why);
        }
        let mut links = Vec::new();
        for link in schedule::chain_to(&self.all, last).into_iter().rev() {
            let (cause, goes_on) = self.cause(jobs, &link);
            links.push(Link {
                job: JobAt(link.job),
                cause,
            });
            if !goes_on {
                break;
            }
        }
        links.reverse();
        Ok(Chain {
            links,
            ran_on: (ended - self.all[last].end).max(0),
        })
    }

    /// Why a job that the schedule lacks, or of which it is not known whether it counts, may have failed before `first` or ended after `last`.
    /// Every end is known here, or there would be no chain.
    fn may_be_another(&self, jobs: &[Job], first: Option<usize>, last: usize) -> Option<Shown> {
        let end = |i: usize| self.raw.jobs[i].times.completed;
        let before = |i: usize| first.is_none_or(|first| end(i) <= end(first));
        let why = |i: usize| -> Option<Shown> {
            let job = &jobs[i];
            if job.calls || job.optional == Ok(true) && job.outcome == Outcome::Failed {
                return None;
            }
            match &job.outcome {
                Outcome::Failed if before(i) => match &job.optional {
                    Err(why) => Some(["it failed, and whether it may is not known: ".into(), why.clone()].into()),
                    Ok(_) => lost(job),
                },
                Outcome::NotKnown(why) if first.is_some() && before(i) => {
                    Some(["it may have failed first, for how it ended is not known: ".into(), why.clone()].into())
                }
                _ if first.is_none() && end(i) >= end(last) => lost(job),
                _ => None,
            }
        };
        (0..jobs.len()).find_map(|i| Some([jobs[i].name.clone(), ": ".into(), why(i)?].into()))
    }

    /// Why a job of the chain did not begin earlier, and whether the chain goes on behind it.
    fn cause(&self, jobs: &[Job], link: &schedule::Link) -> (Cause, bool) {
        let i = link.job;
        let job = &self.all[i];
        if let Err(why) = &self.said[i].needs {
            return (Cause::NotKnown(self.safe(why)), false);
        }
        // One that it needs and that the schedule lacks may be the one that it waited for.
        let end = |k: usize| self.raw.jobs[k].times.completed;
        let known = job.needs.iter().map(|k| end(*k)).max().flatten();
        let missing = |k: &usize| Some([jobs[*k].name.clone(), ": ".into(), lost(&jobs[*k]).filter(|_| end(*k) >= known)?].into());
        if let Some(why) = self.said[i].needs.iter().flatten().find_map(missing) {
            return (Cause::NotKnown(why), false);
        }
        // What it needs belongs to the earlier try: nothing of this one came before it.
        let needed = job.needs.iter().map(|n| self.all[*n].end).max();
        let fresh = job.again && needed.is_some_and(|end| job.created - end > PROMPT);
        let place = |waited: Micros, held_by| Cause::Place { waited, held_by };
        match link.cause {
            schedule::Cause::First
                if job.again
                    && self
                        .all
                        .iter()
                        .any(|j| j.run == job.run && j.end < job.created && j.id != job.id && j.end > 0) =>
            {
                (Cause::StartedAgain, false)
            }
            schedule::Cause::First => (Cause::First, false),
            schedule::Cause::Needed(_) if fresh => (Cause::StartedAgain, false),
            schedule::Cause::Needed(n) => (Cause::Needed(JobAt(n)), true),
            // Its own run's job explains it, and the chain goes on with that one.
            schedule::Cause::Slot(k, waited) if k < self.raw.jobs.len() => (place(waited, Ok(self.holder(k))), true),
            schedule::Cause::Slot(k, waited) => (place(waited, Ok(self.holder(k))), !fresh),
            schedule::Cause::Unknown(waited) => {
                let why = match &self.raw.near {
                    // says-none: every job around it was read, and the sentence is about those
                    Ok(_) => "no job that was read left the machine then".into(),
                    Err(why) => self.safe(&format!("the jobs around it can't be read: {why}")),
                };
                (place(waited, Err(why)), !fresh)
            }
        }
    }

    /// What the time from the run's creation to the end of the chain went into. Every moment is in one part.
    fn time(&self, chain: &Chain) -> Known<Time> {
        let created = micros(&self.raw.run.created_at).ok_or_else(|| Shown::from("the server does not say when the run was made"))?;
        let mut parts = Parts {
            at: created,
            parts: BTreeMap::new(),
        };
        for (nth, link) in chain.links.iter().enumerate() {
            let job = &self.all[link.job.0];
            if nth == 0 && job.again {
                parts.until(job.created, Work::EarlierTry, None);
            }
            let before = match &link.cause {
                Cause::NotKnown(_) => Work::NotKnown,
                _ => Work::WaitedForMachine,
            };
            parts.until(job.start, before, None);
            self.work(link.job.0, &mut parts);
        }
        let length = parts.at - created;
        let mut parts: Vec<TimePart> = parts
            .parts
            .into_iter()
            .map(|(work, (took, steps))| {
                // Of two that took as long the first one counts.
                let longest = steps.into_iter().rev().max_by_key(|(_, took)| *took);
                (work, took, longest)
            })
            .map(|(work, took, longest)| TimePart {
                kind: match work {
                    Work::WaitedForMachine => Kind::WaitedForMachine,
                    Work::WaitedForJob => Kind::WaitedForJob,
                    Work::EarlierTry => Kind::EarlierTry,
                    Work::Known(kind) if kind == worklog::REST => Kind::Other,
                    Work::Known(kind) => Kind::Work(self.safe(&kind)),
                    Work::NotKnown => Kind::NotKnown,
                },
                took,
                longest_step: longest.as_ref().map(|((_, step), _)| self.safe(step)),
                longest_took: Ok(longest.map(|(_, took)| took)),
            })
            .collect();
        parts.sort_by_key(|p| std::cmp::Reverse(p.took));
        Ok(Time { length, parts })
    }

    /// Adds what the job at `i` did, its waits laid over its work.
    fn work(&self, i: usize, parts: &mut Parts) {
        // conformance: dropped-error — a log that can't be read is a part of its own
        if let Ok(Some(d)) = self.of_log(i)
            && d.clock_off.is_none()
        {
            let ends = d.steps.iter().skip(1).map(|(at, _)| *at).chain([d.over.unwrap_or(self.all[i].end)]);
            let steps: Vec<(Micros, Micros, &str)> = d
                .steps
                .iter()
                .zip(ends)
                .map(|((at, name), end)| (*at, end, name.as_str()))
                .collect();
            for span in &d.work {
                let waits = d.waits.iter().filter(|w| w.to > span.from && w.from < span.to);
                for w in waits {
                    parts.until(w.from.min(span.to), Work::Known(span.kind.clone()), Some(&steps));
                    let waited = match w.on {
                        On::Room => Work::WaitedForMachine,
                        On::Work(_) => Work::WaitedForJob,
                    };
                    parts.until(w.to.min(span.to), waited, None);
                }
                parts.until(span.to, Work::Known(span.kind.clone()), Some(&steps));
            }
        }
        parts.until(self.all[i].end, Work::NotKnown, None);
    }

    fn failures(&self) -> Known<Vec<Failure>> {
        let red = self.raw.red.as_ref().map_err(|why| self.safe(why))?;
        let at = |id: u64| self.raw.jobs.iter().position(|j| j.times.id == id).map(JobAt);
        page::failure::of(red, &self.raw.machines, at, &self.raw.secrets)
    }

    fn repeat(&self) -> Repeat {
        let counts = |id: u64| {
            let i = self.raw.jobs.iter().position(|j| j.times.id == id);
            i.is_none_or(|i| self.said[i].optional != Ok(true))
        };
        let red = self.raw.red.as_ref().map(|red| red.red.iter().any(|j| counts(j.id)));
        let tools = self.raw.records.as_ref().map(|records| {
            let of = |j: &'a WholeJob| {
                let machine = j.times.runner.as_deref()?;
                let read = records.get(&j.times.id)?;
                Some((machine, read.as_ref().map_err(Clone::clone).and_then(|r| r.tools.clone())))
            };
            self.raw.jobs.iter().filter_map(of).collect()
        });
        repeat::of(
            &self.raw.run,
            red.map_err(String::as_str),
            self.raw.message.as_ref().map(Option::as_deref).map_err(String::as_str),
            tools.map_err(String::as_str),
            &self.raw.secrets,
        )
    }

    /// What would have made the run shorter, and what it did more than once.
    fn advice(&self, report: &Report) -> Advice {
        let (keep, _) = self.keep_a_record();
        let record = |i: &usize| {
            // conformance: dropped-error — the section says how many records it compared, and "Not measured" names the others
            let record = self.record(*i).ok()?;
            Some((self.raw.jobs[*i].times.name.as_str(), record))
        };
        let read: Vec<(&str, &JobPrograms)> = keep.iter().filter_map(record).collect();
        let ran = || (0..self.raw.jobs.len()).filter(|i| ran(&self.raw.jobs[*i]));
        let log = |i: usize| {
            // conformance: dropped-error — the same for the logs
            let log = self.of_log(i).ok()??;
            log.clock_off.is_none().then_some((i, log))
        };
        let logs = || ran().filter_map(log);
        let passed = matches!(report.outcome(), RunOutcome::Passed | RunOutcome::PassedBut { .. });
        Advice {
            faster: passed.then(|| self.faster(report, logs())),
            logs: Share {
                read: logs().count(),
                of: ran().count(),
            },
            again: advice::again(&read, |t| self.safe(t)),
            records: Share {
                // A step without its programs lacks what it reused as well: such a job was compared only by its steps.
                read: read.iter().filter(|(_, p)| p.whole()).count(),
                of: keep.len(),
            },
        }
    }

    fn faster<'b>(&self, report: &Report, logs: impl Iterator<Item = (usize, &'b Digest)>) -> Known<Vec<advice::Tip>> {
        let chain = report.chain.as_ref().map_err(Clone::clone)?;
        let lacks = |i: usize| -> Option<Shown> {
            let needs = self.said[i].needs.as_ref().err().map(|why| self.safe(why));
            Some([report.jobs[i].name.clone(), ": ".into(), needs.or(lost(&report.jobs[i]))?].into())
        };
        let mut worked = (0..self.raw.jobs.len()).filter(|i| did_something(&self.raw.jobs[*i]));
        if let Some(why) = worked.find_map(lacks) {
            return Err(why);
        }
        let mut spent = Vec::new();
        for (job, d) in logs {
            let waits = d.waits.iter().filter_map(|w| match &w.on {
                On::Work(what) if dev_waits::may_be_there_before(what) => Some((what, w.to - w.from, w.said)),
                _ => None,
            });
            let all = waits.chain(d.did.iter().map(|w| (&w.what, w.to - w.from, true)));
            spent.extend(all.map(|(what, took, said)| Spent {
                job,
                what: what.clone(),
                took,
                said,
            }));
        }
        let curves = report
            .load
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|l| l.machines.as_ref().map_err(Clone::clone));
        let place = |l: &Link| {
            let Cause::Place { waited, .. } = l.cause else { return None };
            let job = &self.all[l.job.0];
            let curve = curves.clone().and_then(|all| {
                let machine = self.safe(&job.pool);
                // says-none: the curves of all machines were made, and this one has none
                all.iter()
                    .find(|c| c.machine == machine)
                    .ok_or_else(|| "none of its jobs has a record that says it".into())
            });
            Some(NoPlace {
                job: l.job.0,
                room: curve.and_then(|c| advice::had_room(c, job.start - waited, job.start)),
            })
        };
        let places: Vec<NoPlace> = chain.links.iter().filter_map(place).collect();
        advice::faster(&self.all, self.raw.run.id, &spent, &places, |t| self.work_words(t))
    }

    /// The jobs that ran and keep a record of their programs, and those that keep none.
    fn keep_a_record(&self) -> (Vec<usize>, Vec<usize>) {
        let keeps = |j: &WholeJob| j.times.steps.iter().any(|s| s.name == RECORD_STEP);
        (0..self.raw.jobs.len())
            .filter(|i| ran(&self.raw.jobs[*i]))
            .partition(|i| keeps(&self.raw.jobs[*i]))
    }

    /// The record of a job that keeps one.
    fn record(&self, i: usize) -> Result<&JobPrograms, Shown> {
        let all = self.raw.records.as_ref().map_err(|why| self.safe(why))?;
        match all.get(&self.raw.jobs[i].times.id) {
            Some(record) => record.as_ref().map_err(|why| self.safe(why)),
            // says-none: this program asked for the records of the jobs that it knew then
            None => Err("it was not asked for".into()),
        }
    }

    /// How busy the machines were, what the programs did, and the warnings.
    fn load(&self) -> Load {
        let (keep, _) = self.keep_a_record();
        let jobs = keep.iter().map(|i| JobLoad {
            job: JobAt(*i),
            did: self.record(*i).map(|r| self.did(r)),
        });
        let names: Vec<String> = (0..self.raw.jobs.len()).map(|i| i.to_string()).collect();
        // conformance: dropped-error — "Not measured" counts the logs that could not be read, and each job has the reason
        let logs = (0..names.len()).filter_map(|i| Some((names[i].as_str(), self.of_log(i).ok()??.warned.clone())));
        let (found, places) = warnings::collect(logs, &self.raw.helpers);
        let at = |of: &[String]| of.iter().filter_map(|n| names.iter().position(|m| m == n)).map(JobAt).collect();
        Load {
            machines: self.curves(&keep),
            jobs: jobs.collect(),
            warnings: found
                .iter()
                .map(|w| Warned {
                    text: self.safe(&w.text),
                    times: w.times,
                    differs: w.differs,
                    jobs: at(&w.jobs),
                    helper: w.helper,
                })
                .collect(),
            in_code: places.count,
            in_code_by: at(&places.jobs),
        }
    }

    fn did(&self, record: &JobPrograms) -> Used {
        let of = load::did(record);
        Used {
            own: self.measured(of.own, |own| own),
            busy: self.measured(of.busy, |b| b.map(|b| BusyShare { all: b.all, seen: b.seen })),
            least_free: self.measured(of.least_free, |b| b),
            quiet: self.measured(of.quiet, |q| {
                q.map(|(long, step)| Quiet {
                    long,
                    step: self.safe(&step),
                })
            }),
            programs: self.measured(of.programs, |all| {
                let one = |p: load::Program| Program {
                    name: self.safe(&p.name),
                    count: p.count,
                    took: self.measured(p.took, |t| t),
                };
                all.into_iter().map(one).collect()
            }),
            cache: match record.cache {
                Some(c) => Ok(Some(CacheUse {
                    hits: c.hits,
                    misses: c.misses,
                    refused: c.refused,
                })),
                None if load::used_the_cache(record) => Err("the job kept no numbers of it".into()),
                None => Ok(None),
            },
            killed: record.out_of_memory.as_deref().map(|k| self.safe(k)),
        }
    }

    fn measured<T, U>(&self, value: Measured<T>, then: impl FnOnce(T) -> U) -> Known<U> {
        match value {
            Measured::Value(v) => Ok(then(v)),
            Measured::Not(why) => Err(self.safe(why.as_str())),
        }
    }

    /// The curve of each machine whose jobs have readings, over the time of the run.
    fn curves(&self, keep: &[usize]) -> Known<Vec<Curve>> {
        let from = micros(&self.raw.run.created_at).ok_or_else(|| Shown::from("the server gives no time of the run"))?;
        let open = self.outcomes.contains(&Outcome::Open);
        let last = self.raw.jobs.iter().filter_map(|j| j.times.completed).max();
        let to = if open { Some(self.raw.now) } else { last }.unwrap_or(from).max(from + 1);
        let mut of: Vec<(&str, Vec<&JobPrograms>)> = Vec::new();
        for i in keep {
            // conformance: dropped-error — a job without a machine or a record adds nothing, and its own lines have the reason
            let (Some(machine), Ok(record)) = (&self.raw.jobs[*i].times.runner, self.record(*i)) else {
                continue;
            };
            match of.iter_mut().find(|(m, _)| m == machine) {
                Some((_, all)) => all.push(record),
                None => of.push((machine, vec![record])),
            }
        }
        let curve = |(machine, records): (&str, Vec<&JobPrograms>)| {
            let busy = load::busy(&records, from, to)?;
            Some(Curve {
                machine: self.safe(machine),
                from,
                to,
                every: load::every(to - from),
                busy: busy.values,
                most: busy.most,
                all: busy
                    .cores
                    .map(|n| n.saturating_mul(100))
                    .ok_or_else(|| "its records do not say it".into()),
            })
        };
        Ok(of.into_iter().filter_map(curve).collect())
    }

    /// What the job `i` asks of its machine.
    fn labels(&self, i: usize) -> Vec<Shown> {
        self.raw.jobs[i].timed.labels.iter().map(|l| self.safe(l)).collect()
    }

    /// The question whether this test of the job `i` could look before.
    fn asked_of(&self, i: usize, test: &looks::Blind) -> before::Asked {
        let (job, labels) = (self.safe(&self.raw.jobs[i].times.name), self.labels(i));
        let (mut ended, mut blind, mut unread) = (0, 0, false);
        for k in (0..self.raw.jobs.len()).filter(|k| ran(&self.raw.jobs[*k])) {
            match self.of_log(k) {
                Ok(Some(d)) if before::one_system((&self.safe(&self.raw.jobs[k].times.name), &self.labels(k)), (&job, &labels)) => {
                    ended += d.passed.iter().filter(|t| **t == test.test).count();
                    blind += d.blinds.tests.iter().filter(|b| b.test == test.test).count();
                }
                Ok(_) => {}
                // conformance: dropped-error — "Not measured" counts it, and the job itself has the reason
                Err(_) => unread = true,
            }
        }
        before::Asked {
            test: self.safe(&test.test),
            job,
            labels,
            why: log_text(&self.raw.secrets, &test.why),
            places: Places {
                looked: ended.saturating_sub(blind),
                blind,
            },
            unread,
        }
    }

    fn not_measured(&self) -> NotMeasured {
        let mut out = NotMeasured {
            blind: Vec::new(),
            left_out: Vec::new(),
            gaps: Vec::new(),
            logs: Share { read: 0, of: 0 },
            records: Share { read: 0, of: 0 },
            unrecorded: Vec::new(),
        };
        for i in (0..self.raw.jobs.len()).filter(|i| ran(&self.raw.jobs[*i])) {
            out.logs.of += 1;
            // conformance: dropped-error — it is counted, and the job itself has the reason
            let Ok(Some(d)) = self.of_log(i) else { continue };
            out.logs.read += 1;
            let test = |b: &looks::Blind| {
                let asked = self.asked_of(i, b);
                BlindTest {
                    before: self.known(before::of(&asked, &self.raw.earlier)),
                    what: asked.test,
                    why: asked.why,
                    places: asked.places,
                }
            };
            if d.blinds != Blinds::default() {
                out.blind.push(Blind {
                    job: JobAt(i),
                    tests: d.blinds.tests.iter().map(test).collect(),
                    maybe_more: d.blinds.not_known.iter().map(|w| self.safe(w)).collect(),
                });
            }
            if let Some(tests) = d.tests.filter(|t| t.left_out > 0) {
                out.left_out.push(LeftOut {
                    job: JobAt(i),
                    tests: Ok(tests),
                });
            }
        }
        let (keep, none) = self.keep_a_record();
        out.unrecorded = none.into_iter().map(JobAt).collect();
        out.records.of = keep.len();
        match &self.raw.records {
            Ok(read) => {
                for job in keep.iter().map(|i| &self.raw.jobs[*i].times) {
                    let why = match read.get(&job.id) {
                        Some(Ok(_)) => {
                            out.records.read += 1;
                            continue;
                        }
                        Some(Err(why)) => self.safe(why),
                        // says-none: this program asked for the records of the jobs that it knew then
                        None => "it was not asked for".into(),
                    };
                    out.gaps.push(Gap {
                        what: ["the record of ".into(), self.safe(&job.name)].into(),
                        why,
                    });
                }
            }
            Err(why) => out.gaps.push(Gap {
                what: "the records of the jobs".into(),
                why: self.safe(why),
            }),
        }
        out
    }
}

/// What a time went into, before the texts are made.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Work {
    WaitedForMachine,
    WaitedForJob,
    EarlierTry,
    /// A kind of the settings, or [`worklog::REST`].
    Known(String),
    NotKnown,
}

/// The parts of a time, filled in from its beginning to its end.
struct Parts {
    /// Up to here every moment is in a part.
    at: Micros,
    /// How long each took, and how much of that each step did: a step can compile more than once.
    parts: BTreeMap<Work, (Micros, BySteps)>,
}

/// How long each step did something, by its beginning and name.
type BySteps = BTreeMap<(Micros, String), Micros>;

impl Parts {
    /// The time up to `to` went into `work`. What is before [`Parts::at`] has its part already.
    fn until(&mut self, to: Micros, work: Work, steps: Option<&[(Micros, Micros, &str)]>) {
        let from = self.at;
        if to <= from {
            return;
        }
        self.at = to;
        let (took, by_step) = self.parts.entry(work).or_default();
        *took += to - from;
        for (s, e, name) in steps.unwrap_or_default() {
            let here = (*e).min(to) - (*s).max(from);
            if here > 0 {
                *by_step.entry((*s, (*name).to_string())).or_default() += here;
            }
        }
    }
}

/// A time of the server.
pub(super) fn micros(at: &str) -> Option<Micros> {
    crate::rfc3339::parse_ms(at).map(|ms| (ms * 1000.0).round() as Micros)
}

fn short_key(word: &str) -> &str {
    let key = word.len() == 40 && word.bytes().all(|b| b.is_ascii_hexdigit());
    if key { &word[..10] } else { word }
}

#[cfg(test)]
mod tests {
    use super::{Parts, Work, last_line, stamped};

    /// "Clippy" compiles twice, "Tests" once and longer than either: Clippy took more of it. The whole of the part is longer than any step.
    #[test]
    fn the_longest_step_of_a_part_is_the_one_with_most_of_it_in_all() {
        let mut parts = Parts {
            at: 0,
            parts: Default::default(),
        };
        let steps = [(0, 100, "Clippy"), (100, 200, "Tests")];
        let compiling = || Work::Known("compiling".into());
        for (to, work) in [
            (30, compiling()),
            (50, Work::NotKnown),
            (80, compiling()),
            (100, Work::NotKnown),
            (150, compiling()),
        ] {
            parts.until(to, work, Some(&steps));
        }
        let (took, by_step) = &parts.parts[&compiling()];
        let of: Vec<(&str, i64)> = by_step.iter().map(|((_, name), took)| (name.as_str(), *took)).collect();
        assert_eq!((*took, of), (110, vec![("Clippy", 60), ("Tests", 50)]));
    }

    /// The end of the log of job 94864 (run 13705), whose machine went away, cut at other places too.
    #[test]
    fn a_time_that_was_cut_off_is_not_the_last_line() {
        let log = "2026-12-29T16:40:10.4138233Z \n2026-12-29T16:40:10.4138261Z     running 1 test\n";
        let last = |end: &str| {
            let log = format!("{log}{end}");
            last_line(&log, &stamped(&log)).map(|(_, l)| l.trim().to_string())
        };
        for torn in [
            "",
            "2",
            "202",
            "2026-12-29T16",
            "2026-12-29T16:40:11.1",
            "2026-12-29T16:40:11.1000000Z",
        ] {
            assert_eq!(last(torn).as_deref(), Some("running 1 test"), "{torn:?}");
        }
        for whole in ["2026-12-29T16:40:11.1000000Z 202", "202\n", "20 tests"] {
            assert_ne!(last(whole).as_deref(), Some("running 1 test"), "{whole:?}");
        }
        assert_eq!(last_line("", &[]), None);
        assert_eq!(last_line("2026", &stamped("2026")), None);
    }
}
