// ci-runs-reader: it looks for an earlier run to compare times with; it gives no pass/fail verdict on a commit
//! A run beside the newest earlier green one of the same workflow, so that a slow run is told from one that always takes that long.
//!
//! Two runs can be compared as a whole only when the same jobs ran in them. When none of the runs that are looked at fits, the longest job is
//! compared alone. The names are as the server has them: neither masked nor cut.

use super::facts::{micros, ran};
use super::model::Micros;
use crate::ci_runs::client::{Client, RunInfo, WholeJob};
use crate::ci_runs::run_test;
use crate::job_outcome::JobOutcome;

/// How many earlier green runs are looked at.
pub const BACK: usize = 5;

/// What there is to compare a run with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Compared {
    /// A person chose what it ran, so another run of the workflow says nothing about it.
    ByHand,
    /// None of so many earlier green runs has the same jobs, or its longest one.
    NoneFits(usize),
    /// This one.
    With(Comparison),
}

/// A run beside an earlier one. Of two numbers the first is always this run's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparison {
    /// The earlier run's id on the server.
    pub run: u64,
    /// When that was made; `None` when the server's time cannot be read.
    pub made: Option<Micros>,
    /// What of the two can be compared.
    pub same: Same,
    /// The jobs that passed in both, the largest difference first.
    pub jobs: Vec<Pair>,
    /// The jobs that both ran, and that have no two times to compare: one failed here, or the server gives no time of it.
    pub without: Vec<String>,
}

/// What of two runs can be compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Same {
    /// The same jobs ran. Each run's time from the moment it was made to the end of its last job; `None` when a time is missing, or the run was
    /// started again: then the time between its tries counts too.
    Run(Option<Micros>, Option<Micros>),
    /// Only the longest job of this run.
    LongestJob,
}

/// A job in both runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pair {
    /// Its name.
    pub job: String,
    /// How long it ran, without its wait for a machine.
    pub took: (Micros, Micros),
}

impl Pair {
    /// How much longer it took here; less than nothing when it was faster.
    pub fn longer(&self) -> Micros {
        self.took.0 - self.took.1
    }
}

/// What the run `own` with these jobs can be compared with.
pub fn earlier(c: &mut Client<'_>, own: &RunInfo, jobs: &[WholeJob]) -> Result<Compared, String> {
    if own.workflow().rsplit('/').next() == Some(run_test::WORKFLOW) {
        return Ok(Compared::ByHand);
    }
    let mut seen = Vec::new();
    // per-item: at most [`BACK`] runs, and most often the first one fits; the server has no request for the jobs of several runs
    for run in c.green_before(own.workflow(), own.id, BACK)? {
        let theirs = c.run_jobs(run.id)?;
        let theirs = theirs.ok_or_else(|| format!("the server has no list of the jobs of run {}", run.id))?;
        seen.push((run, theirs));
        if let Some((run, theirs)) = seen.last()
            && names(jobs) == names(theirs)
        {
            return Ok(Compared::With(whole((own, jobs), (run, theirs))));
        }
    }
    let alone = longest(jobs).and_then(|job| seen.iter().find_map(|(run, theirs)| one_job(job, run, theirs)));
    Ok(alone.map_or(Compared::NoneFits(seen.len()), Compared::With))
}

/// The names of the jobs that a machine worked on, in one order. A name that two jobs have stands there twice.
fn names(jobs: &[WholeJob]) -> Vec<&str> {
    let mut names: Vec<&str> = jobs.iter().filter(|j| ran(j)).map(|j| j.times.name.as_str()).collect();
    names.sort_unstable();
    names
}

fn took(j: &WholeJob) -> Option<Micros> {
    let passed = j.timed.outcome == JobOutcome::Passed;
    j.times
        .started
        .zip(j.times.completed)
        .filter(|_| passed)
        .map(|(from, to)| to - from)
}

fn longest(jobs: &[WholeJob]) -> Option<&WholeJob> {
    let done = jobs.iter().filter(|j| ran(j));
    done.filter_map(|j| Some((took(j)?, j))).max_by_key(|(t, _)| *t).map(|(_, j)| j)
}

fn length(run: &RunInfo, jobs: &[WholeJob]) -> Option<Micros> {
    let done: Option<Vec<Micros>> = jobs.iter().filter(|j| ran(j)).map(|j| j.times.completed).collect();
    let last = done?.into_iter().max()?;
    micros(&run.created_at).filter(|_| run.run_attempt <= 1).map(|made| last - made)
}

/// Both runs, of which the same jobs ran.
fn whole((own, jobs): (&RunInfo, &[WholeJob]), (run, theirs): (&RunInfo, &[WholeJob])) -> Comparison {
    // Jobs of one name stand in the order in which they began.
    let in_order = |jobs: &'_ [WholeJob]| -> Vec<(String, Option<Micros>)> {
        let mut all: Vec<&WholeJob> = jobs.iter().filter(|j| ran(j)).collect();
        all.sort_by(|a, b| (&a.times.name, a.times.started, a.times.id).cmp(&(&b.times.name, b.times.started, b.times.id)));
        all.into_iter().map(|j| (j.times.name.clone(), took(j))).collect()
    };
    let (mut pairs, mut without) = (Vec::new(), Vec::new());
    for ((job, here), (_, there)) in in_order(jobs).into_iter().zip(in_order(theirs)) {
        match here.zip(there) {
            Some(took) => pairs.push(Pair { job, took }),
            None => without.push(job),
        }
    }
    pairs.sort_by(|a, b| (b.longer().abs(), &a.job).cmp(&(a.longer().abs(), &b.job)));
    Comparison {
        run: run.id,
        made: micros(&run.created_at),
        same: Same::Run(length(own, jobs), length(run, theirs)),
        jobs: pairs,
        without,
    }
}

/// `job` beside the same one of an earlier run, when that has exactly one of the name and it passed.
fn one_job(job: &WholeJob, run: &RunInfo, theirs: &[WholeJob]) -> Option<Comparison> {
    let mut same = theirs.iter().filter(|j| ran(j) && j.times.name == job.times.name);
    let (Some(other), None) = (same.next(), same.next()) else {
        return None;
    };
    Some(Comparison {
        run: run.id,
        made: micros(&run.created_at),
        same: Same::LongestJob,
        jobs: vec![Pair {
            job: job.times.name.clone(),
            took: took(job).zip(took(other))?,
        }],
        without: Vec::new(),
    })
}
