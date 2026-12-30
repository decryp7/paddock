// ci-runs-reader: reads the pages of earlier green runs; it gives no pass/fail verdict on a commit
//! A run beside the earlier green ones that did the same work, so that a slow run is told from one that always takes that long.
//!
//! Two times are compared only where the work was the same: the same job with about as many tests, in runs that were started for the whole
//! work. The time of one job differs a lot from day to day on the same machine, so one earlier run tells nothing: it stands beside at least
//! [`LEAST`] of them, and it is faster or slower only when it lies clearly outside of all. Everything else is "no fair comparison", with the
//! reason. A job whose log has no number of tests may have done something else each time, so it is never called faster or slower. The numbers here were chosen on 85 whole runs of ci.yml (13750 and the ones before it, 30 December 2026).
//! What a job's time does not say: whether other jobs kept its machine busy, and how much it had to compile.

use super::earlier_pages::EarlierPages;
use super::model::Micros;
use super::repeat;
use super::report::{Asked, Counted, Job, Kind, Outcome, Report, Run};
use super::report_file;
use crate::ci_runs::client::{Client, RunInfo};
use crate::ci_runs::run_test;
use crate::shown::{Known, Shown, count, safe};
use paddock_run::mask::Secrets;

/// At most so many earlier runs stand beside a run.
pub const BACK: usize = 5;
/// So many of the same work are needed to know what is usual.
pub const LEAST: usize = 3;
/// They are looked for among so many whole green runs of the workflow, for ones of other work stand between them: 715 of 795 jobs found enough. Among 20
/// runs it were 723.
const AMONG: usize = 10;
/// Of two numbers of tests the smaller is at least so many hundredths of the larger one, or the work was not the same. In one run and the next
/// it were 95 or more in 109 of 113 jobs, 90 and 85 once each, and 55, 35 and 0 where the plan had chosen other tests.
const ABOUT: u64 = 90;
/// A time that lies outside of all earlier ones is faster or slower only when it is also so many hundredths and so long away from the middle
/// one. Where nothing changed, one time in three lies outside of five others: it were 285 of the 715 jobs, and 125 with this.
const CLEARLY: (Micros, Micros) = (25, 30_000_000);

/// A run beside earlier ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparison {
    /// The earlier runs that it stands beside, the newest first; at most [`BACK`] of them count for each time.
    pub runs: Vec<u64>,
    /// The whole run, from the moment it was made to the end of its last job, and how much of that it waited for a machine.
    pub run: Known<Held>,
    /// Its jobs that passed, the largest difference from the usual time first.
    pub jobs: Vec<Pair>,
    /// The jobs that are compared with nothing, and why.
    pub not: Vec<(Shown, Shown)>,
}

/// A job beside the same one of earlier runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pair {
    /// Its name.
    pub job: Shown,
    /// How many tests it ran; the earlier ones ran about as many.
    pub tests: Option<u64>,
    /// Its times.
    pub held: Held,
}

/// How long something took and waited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    /// How long it took. For a job from its beginning on a machine, for a run with everything.
    pub took: Against,
    /// Why that says nothing of faster or slower: nobody knows whether the work was the same. `None` when it was.
    pub unsure: Option<Shown>,
    /// How long it waited for a machine: a job from the moment when one could have taken it, a run on the way to its end.
    pub waited: Known<Against>,
}

impl Held {
    /// What its length says; `None` when nobody can say it.
    pub fn said(&self) -> Option<Said> {
        self.unsure.is_none().then(|| self.took.said())
    }

    /// Whether it took clearly longer or shorter than usual, or waited clearly longer. A shorter wait is no news: a second is one beside nine
    /// minutes.
    pub fn is_odd(&self) -> bool {
        // A wait that is not known is told where it stands.
        let waited = self.waited.as_ref().is_ok_and(|w| w.said() == Said::Slower);
        waited || self.said().is_some_and(|said| said != Said::AsUsual)
    }
}

/// A time beside those of earlier runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Against {
    /// In this run.
    pub here: Micros,
    /// The shortest of the earlier ones.
    pub least: Micros,
    /// The middle one of them.
    pub middle: Micros,
    /// The longest.
    pub most: Micros,
    /// How many they are.
    pub of: usize,
}

/// What a time is beside earlier ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    /// It was clearly shorter than in every one of the earlier runs.
    Faster,
    /// It lies between them, or not far away.
    AsUsual,
    /// It was clearly longer than in every one.
    Slower,
}

impl Against {
    fn of(here: Micros, mut earlier: Vec<Micros>) -> Result<Against, Shown> {
        earlier.sort_unstable();
        if earlier.len() < LEAST {
            return Err(too_few(earlier.len(), "did the same work"));
        }
        let (n, half) = (earlier.len(), earlier.len() / 2);
        let middle = if n % 2 == 1 {
            earlier[half]
        } else {
            (earlier[half - 1] + earlier[half]) / 2
        };
        Ok(Against {
            here,
            least: earlier[0],
            middle,
            most: earlier[n - 1],
            of: n,
        })
    }

    /// What the difference says.
    pub fn said(&self) -> Said {
        let (hundredths, away) = CLEARLY;
        let clear = self.longer().abs() >= away.max(self.middle * hundredths / 100);
        match self.here {
            here if clear && here < self.least => Said::Faster,
            here if clear && here > self.most => Said::Slower,
            _ => Said::AsUsual,
        }
    }

    /// How much longer it was than usual; less than nothing when it was shorter.
    pub fn longer(&self) -> Micros {
        self.here - self.middle
    }
}

/// The pages of the newest earlier runs that a run can stand beside, the newest first; an error is the reason why nobody can say what is usual.
pub fn read(c: &mut Client<'_>, own: &RunInfo, pages: &mut EarlierPages<'_>) -> Result<Vec<Report>, String> {
    // Nobody looks for the others, so nobody can say that there are none.
    if own.workflow() == run_test::WORKFLOW || !repeat::ran_whole(own) {
        return Err("it was a trial or a part of the work, and only whole runs are compared".into());
    }
    let green = pages.green(c).map_err(|why| format!("the earlier runs can't be read: {why}"))?;
    let (mut all, mut unread) = (Vec::new(), None);
    // per-item: a run's page is a file of that run, and the server has no request for those of several
    for run in green.iter().filter(|r| repeat::ran_whole(r)).take(AMONG) {
        match pages.text(c, run.id).and_then(|text| text.map(report_file::read).transpose()) {
            Ok(page) => all.extend(page),
            Err(why) => unread = Some(format!("the page of run {} can't be read: {why}", run.id)),
        }
    }
    // Only when the others are not enough it matters that one could not be read.
    match unread {
        Some(why) if all.len() < LEAST => Err(why),
        _ => Ok(all),
    }
}

/// Whether the time of this run says something about another one of its workflow.
fn fit(report: &Report) -> Result<(), Shown> {
    let Run { workflow, asked, .. } = &report.run;
    if workflow.as_str() == run_test::WORKFLOW {
        return Err("a person chose which tests it ran".into());
    }
    if *asked != Asked::Whole {
        return Err("it was started for a part of the work".into());
    }
    let stopped = |j: &&Job| matches!(j.outcome, Outcome::Cancelled | Outcome::Open);
    match report.jobs.iter().find(stopped) {
        Some(_) => Err("it was stopped, or it is not over".into()),
        None => Ok(()),
    }
}

/// `own` beside what [`read`] found. An error is the reason why there is no fair comparison.
pub fn of(own: &Report, usual: &Result<Vec<Report>, String>, secrets: &Secrets) -> Known<Comparison> {
    fit(own)?;
    let all = usual.as_ref().map_err(|why| safe(secrets, why))?;
    beside(own, all)
}

/// `own`, which fits, beside `all`, the newest first.
fn beside(own: &Report, all: &[Report]) -> Known<Comparison> {
    let all: Vec<&Report> = all.iter().filter(|r| fit(r).is_ok()).collect();
    if all.len() < LEAST {
        return Err(too_few(all.len(), "of the whole work kept a page"));
    }
    let (mut jobs, mut not) = (Vec::new(), Vec::new());
    for job in own.jobs.iter().filter(|j| worked(j)) {
        match one_job(own, job, &all) {
            Ok(pair) => jobs.push(pair),
            Err(why) => not.push((job.name.clone(), why)),
        }
    }
    jobs.sort_by(|a: &Pair, b| (b.held.took.longer().abs(), &a.job).cmp(&(a.held.took.longer().abs(), &b.job)));
    Ok(Comparison {
        runs: all.iter().map(|r| r.run.id).collect(),
        run: whole(own, &all, &jobs),
        jobs,
        not,
    })
}

fn too_few(n: usize, did: &str) -> Shown {
    // says-none: the earlier green runs were read
    let same = match n {
        0 => "no earlier run".into(),
        n => format!("only {}", count(n, "earlier run", "earlier runs")),
    };
    ours(&format!("{same} {did}, and {LEAST} are needed to say what is usual"))
}

/// Words of ours with numbers in them.
fn ours(words: &str) -> Shown {
    safe(&Secrets::default(), words)
}

/// Whether a machine worked on it.
fn worked(j: &Job) -> bool {
    !j.calls && !matches!(j.outcome, Outcome::DidNotRun(_))
}

/// The names of the jobs that a machine worked on, in one order. A name that two jobs have stands there twice.
fn names(r: &Report) -> Vec<&Shown> {
    let mut names: Vec<&Shown> = r.jobs.iter().filter(|j| worked(j)).map(|j| &j.name).collect();
    names.sort_unstable();
    names
}

fn same_jobs(a: &Report, b: &Report) -> bool {
    names(a) == names(b)
}

/// How long the job `j` of `r` took and waited; an error when it did not pass or a time is missing.
fn times(r: &Report, j: &Job) -> Result<(Micros, Known<Micros>), Shown> {
    if j.outcome != Outcome::Passed {
        return Err("it did not pass".into());
    }
    let (began, ended) = (j.started.clone()?, j.ended.clone()?);
    let (began, ended) = began.zip(ended).ok_or("it has no times")?;
    Ok((ended - began, r.ready(j).map(|ready| (began - ready).max(0))))
}

fn ran(j: &Job) -> Known<Option<u64>> {
    j.tests.clone().map(|t| t.map(|Counted { ran, .. }| ran))
}

/// Whether two jobs of one name ran about as many tests, or both of them none that anybody counted.
fn about(a: &Job, b: &Job) -> Known<bool> {
    let theirs = ran(b).map_err(|why| Shown::from(["how many tests an earlier run ran is not known: ".into(), why]))?;
    Ok(match (ran(a)?, theirs) {
        (None, None) => true,
        (Some(a), Some(b)) => a.min(b) * 100 >= a.max(b) * ABOUT,
        _ => false,
    })
}

/// Why one of the earlier runs can't be used, when with those there would be enough.
fn enough(same: usize, not: &[Shown]) -> Result<(), Shown> {
    match not.first() {
        Some(why) if same < LEAST && same + not.len() >= LEAST => Err(["not enough earlier runs can be used: ".into(), why.clone()].into()),
        _ => Ok(()),
    }
}

/// The one job of this name that a machine worked on.
fn only<'a>(r: &'a Report, name: &Shown) -> Option<&'a Job> {
    let mut all = r.jobs.iter().filter(|j| worked(j) && j.name == *name);
    all.next().filter(|_| all.next().is_none())
}

fn held(own: (Micros, Known<Micros>), unsure: Option<Shown>, earlier: Vec<(Micros, Known<Micros>)>) -> Known<Held> {
    let (took, waited): (Vec<_>, Vec<_>) = earlier.into_iter().unzip();
    Ok(Held {
        took: Against::of(own.0, took)?,
        unsure,
        waited: own.1.and_then(|here| Against::of(here, waited.into_iter().flatten().collect())),
    })
}

fn one_job(own: &Report, job: &Job, all: &[&Report]) -> Known<Pair> {
    let here = times(own, job)?;
    let tests = ran(job)?;
    if only(own, &job.name).is_none() {
        return Err("two jobs of the run have this name".into());
    }
    let there: Vec<(&Report, &Job)> = all.iter().filter_map(|r| Some((*r, only(r, &job.name)?))).collect();
    let (mut same, mut unusable) = (Vec::new(), Vec::new());
    for (r, j) in &there {
        match about(job, j).and_then(|alike| if alike { times(r, j).map(Some) } else { Ok(None) }) {
            Ok(found) => same.extend(found),
            Err(why) => unusable.push(why),
        }
    }
    same.truncate(BACK);
    enough(same.len(), &unusable)?;
    if let Some(tests) = tests.filter(|_| same.len() < LEAST && there.len() >= LEAST) {
        // conformance: dropped-error — the range is told of the runs that have a number
        let theirs = there.iter().filter_map(|(_, j)| ran(j).ok().flatten());
        let (least, most) = theirs.fold((u64::MAX, 0), |(l, m), n| (l.min(n), m.max(n)));
        if most > 0 {
            return Err(ours(&format!("it ran {tests} tests here, and {least} to {most} before")));
        }
    }
    // says-none: its log was read to the end and has no sum of a test run
    let unsure = tests.is_none().then(|| "nothing counts its work".into());
    Ok(Pair {
        job: job.name.clone(),
        tests,
        held: held(here, unsure, same)?,
    })
}

/// The whole run, beside those of the same jobs with about as many tests. A run counts only when each of its jobs passed: another one ended
/// early, or somebody started it again. `jobs` are its jobs beside earlier ones: one that took another time, and nobody knows for what, leaves open
/// what made the run longer or shorter.
fn whole(own: &Report, all: &[&Report], jobs: &[Pair]) -> Known<Held> {
    let here = length(own)?;
    let (mut same, mut unusable) = (Vec::new(), Vec::new());
    for r in all.iter().filter(|r| same_jobs(own, r)) {
        let pairs = own.jobs.iter().filter(|j| worked(j));
        let alike: Vec<_> = pairs.map(|j| only(r, &j.name).map_or(Ok(false), |o| about(j, o))).collect();
        if alike.contains(&Ok(false)) {
            continue;
        }
        match alike.into_iter().collect::<Known<Vec<bool>>>().and_then(|_| length(r)) {
            Ok(found) => same.push(found),
            Err(why) => unusable.push(why),
        }
    }
    same.truncate(BACK);
    enough(same.len(), &unusable)?;
    let odd = |p: &&Pair| p.held.unsure.is_some() && p.held.took.said() != Said::AsUsual;
    let unsure = jobs.iter().find(odd).map(|p| {
        // says-none: as with the job itself
        let says = " took another time than usual, and nothing counts its work";
        [p.job.clone(), says.into()].into()
    });
    held(here, unsure, same)
}

fn length(r: &Report) -> Result<(Micros, Known<Micros>), Shown> {
    if r.run.attempt > 1 {
        return Err("it was started again, and the time between its tries counts too".into());
    }
    let mut last = 0;
    for j in r.jobs.iter().filter(|j| worked(j)) {
        if j.outcome != Outcome::Passed {
            return Err("not every job passed".into());
        }
        last = last.max(j.ended.clone()?.ok_or("a job has no end")?);
    }
    let made = r.run.created.clone()?;
    let waited = r.time.clone().map(|t| {
        let waits = t.parts.iter().filter(|p| p.kind == Kind::WaitedForMachine);
        waits.map(|p| p.took).sum()
    });
    Ok((last - made, waited))
}
