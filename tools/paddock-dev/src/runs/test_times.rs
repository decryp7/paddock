//! What the logs of a run say about the time of its tests: the slowest, the ones that failed or were tried again, what ran beside a failure, and
//! the same tests in two jobs. Pure.
//!
//! A log has the end of a try and the seconds it took, so its beginning is worked out. The names are as the log has them: neither masked nor cut.

use super::model::Micros;
use super::report::JobAt;
use crate::nextest_log::{Bound, TestId, begins_with, bound, finished_try};
use std::collections::{BTreeMap, HashMap, HashSet};

/// How many of the slowest tests are kept, and how many of the ones that failed.
pub const MOST: usize = 200;
/// How many pairs of jobs are compared, and how many tests of a pair are named.
const PAIRS: usize = 12;
const APART: usize = 5;
/// How many of the tests beside a failure are named.
const BESIDE: usize = 3;

/// One try of a test, with its place in the time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tried {
    /// The program of the test, and its name.
    pub test: TestId,
    /// The test run of the job, counted from 0.
    pub run: usize,
    /// The round of a repeated test run; 0 when it ran once.
    pub round: u32,
    /// Which try of that round, from 1.
    pub nth: u32,
    /// When it began and ended.
    pub ran: (Micros, Micros),
    /// It passed.
    pub passed: bool,
}

impl Tried {
    /// How long it took.
    pub fn took(&self) -> Micros {
        self.ran.1 - self.ran.0
    }
}

/// The tries of one job.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tries {
    /// In the order in which they ended.
    pub all: Vec<Tried>,
    /// When each of its test runs began and ended.
    pub runs: Vec<(Micros, Micros)>,
    /// How many of its test runs have no end in the log.
    pub cut: usize,
    /// How many tests its test runs began with that have no end in the log: they did not run, or the log doesn't say how they ended.
    pub missing: usize,
}

/// The tries in the lines of a job's log.
pub fn tries(lines: &[(Micros, String)]) -> Tries {
    let mut out = Tries::default();
    // The beginning of the run that goes, and how many tests it says it has.
    let mut open: Option<(Micros, usize)> = None;
    let mut last = 0;
    let over = |out: &mut Tries, (from, tests): (Micros, usize), to| {
        let run = out.runs.len();
        let seen: HashSet<&TestId> = out.all.iter().rev().take_while(|t| t.run == run).map(|t| &t.test).collect();
        out.missing += tests.saturating_sub(seen.len());
        out.runs.push((from, to));
    };
    for (at, line) in lines {
        match bound(line) {
            Some(Bound::Begins) => {
                if let Some(begun) = open.replace((*at, begins_with(line).unwrap_or(usize::MAX))) {
                    over(&mut out, begun, last);
                    out.cut += 1;
                }
            }
            Some(Bound::Ends) => {
                if let Some(begun) = open.take() {
                    over(&mut out, begun, *at);
                }
            }
            None if open.is_some() => {
                if let Some(t) = finished_try(line) {
                    out.all.push(Tried {
                        test: t.test,
                        run: out.runs.len(),
                        round: t.round,
                        nth: t.nth,
                        ran: (at - (t.secs * 1e6).round() as Micros, *at),
                        passed: t.passed,
                    });
                }
            }
            None => {}
        }
        last = *at;
    }
    if let Some(begun) = open {
        over(&mut out, begun, last);
        out.cut += 1;
    }
    out
}

/// What the tests of a run say about its time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TestTimes {
    /// The sums of each job that ran tests, and of each test program in it: the longest first.
    pub sums: Vec<Sum>,
    /// The tests with the longest try, at most [`MOST`], and how many more there are.
    pub slowest: (Vec<Slow>, usize),
    /// The tests with a try that failed, at most [`MOST`], and how many more there are.
    pub failed: (Vec<Red>, usize),
    /// Two jobs that ran the same tests: the most tests first, at most [`PAIRS`], and how many more there are.
    pub twice: (Vec<Twice>, usize),
}

/// The tests of a job, or of one program in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sum {
    /// The job.
    pub job: JobAt,
    /// The test program; `None` for the whole job.
    pub program: Option<String>,
    /// How many tests.
    pub tests: usize,
    /// How many tries: more than tests when some ran again.
    pub tries: usize,
    /// The time of all tries, one behind the other.
    pub together: Micros,
    /// For a job: how long its test runs took. With `together` it says how many tests ran at once.
    pub length: Option<Micros>,
    /// For a job: how many of its test runs, and how many of their tests, have no end in the log. The numbers above are without them.
    pub unknown: (usize, usize),
}

/// A slow test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slow {
    /// Its job.
    pub job: JobAt,
    /// Its longest try.
    pub longest: Tried,
    /// How often it ran in that job.
    pub tries: usize,
}

/// A test with a try that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Red {
    /// Its job.
    pub job: JobAt,
    /// The first try that failed.
    pub first: Tried,
    /// How many of its tries failed, and how many there were.
    pub failed: (usize, usize),
    /// A later try of the same round passed.
    pub passed_later: bool,
    /// The shortest and the longest of its tries that passed.
    pub passes_took: Option<(Micros, Micros)>,
    /// How many tests of its job ran at some time during that first try, and the longest of them.
    pub beside: (usize, Vec<(TestId, Micros)>),
}

/// The tests that two jobs both ran.
#[derive(Debug, Clone, PartialEq)]
pub struct Twice {
    /// The jobs; the one that needed less time for these tests is the first.
    pub jobs: (JobAt, JobAt),
    /// How many tests passed in both.
    pub tests: usize,
    /// How many more both ran that never passed in one of them. They are not compared: a try that failed broke off early, or hung.
    pub never_passed: usize,
    /// How long each job needed for those that passed, one behind the other. A test that ran again counts with its longest try that passed.
    pub together: (Micros, Micros),
    /// The tests with the largest difference in the direction of the whole, with both times.
    pub apart: Vec<(TestId, Micros, Micros)>,
}

/// The tests of one job, each with its tries.
type OfJob<'a> = HashMap<&'a TestId, Vec<&'a Tried>>;

fn longest<'a>(tries: &[&'a Tried]) -> Option<&'a Tried> {
    // Of two that took the same time the earlier one, so that the same log gives the same answer.
    tries.iter().copied().max_by_key(|t| (t.took(), std::cmp::Reverse(t.ran)))
}

/// The first [`MOST`] or fewer, and how many were left out.
fn first<T>(mut all: Vec<T>, most: usize) -> (Vec<T>, usize) {
    let more = all.len().saturating_sub(most);
    all.truncate(most);
    (all, more)
}

/// What the tries of a run's jobs say.
pub fn times(jobs: &[(JobAt, Tries)]) -> TestTimes {
    let by_test: Vec<(JobAt, &Tries, OfJob<'_>)> = jobs
        .iter()
        .filter(|(_, t)| !t.runs.is_empty())
        .map(|(job, tries)| {
            let mut of: OfJob<'_> = HashMap::new();
            for t in &tries.all {
                of.entry(&t.test).or_default().push(t);
            }
            (*job, tries, of)
        })
        .collect();
    let mut slowest: Vec<(JobAt, &Tried, usize)> = Vec::new();
    let mut failed: Vec<(JobAt, &Tries, &Vec<&Tried>, &Tried)> = Vec::new();
    for (job, all, of) in &by_test {
        for tries in of.values() {
            slowest.extend(longest(tries).map(|t| (*job, t, tries.len())));
            failed.extend(tries.iter().find(|t| !t.passed).map(|first| (*job, *all, tries, *first)));
        }
    }
    slowest.sort_by(|(a_job, a, _), (b_job, b, _)| (b.took(), a_job, &a.test).cmp(&(a.took(), b_job, &b.test)));
    failed.sort_by_key(|(job, _, _, t)| (t.ran.1, *job, &t.test));
    let (slowest, more_slow) = first(slowest, MOST);
    let (failed, more_failed) = first(failed, MOST);
    TestTimes {
        sums: by_test.iter().flat_map(|(job, all, of)| sums(*job, all, of)).collect(),
        slowest: (
            slowest
                .into_iter()
                .map(|(job, t, tries)| Slow {
                    job,
                    longest: t.clone(),
                    tries,
                })
                .collect(),
            more_slow,
        ),
        failed: (
            failed.into_iter().map(|(job, all, tries, t)| red(job, all, tries, t)).collect(),
            more_failed,
        ),
        twice: twice(&by_test),
    }
}

fn sums(job: JobAt, all: &Tries, of: &OfJob<'_>) -> Vec<Sum> {
    let mut programs: BTreeMap<&str, (usize, usize, Micros)> = BTreeMap::new();
    for (test, tries) in of {
        let p = programs.entry(&test.0).or_default();
        *p = (p.0 + 1, p.1 + tries.len(), p.2 + tries.iter().map(|t| t.took()).sum::<Micros>());
    }
    let mut out: Vec<Sum> = programs
        .into_iter()
        .map(|(program, (tests, tries, together))| Sum {
            job,
            program: Some(program.into()),
            tests,
            tries,
            together,
            length: None,
            unknown: (0, 0),
        })
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.together));
    let whole = Sum {
        job,
        program: None,
        tests: of.len(),
        tries: all.all.len(),
        together: out.iter().map(|s| s.together).sum(),
        length: Some(all.runs.iter().map(|(from, to)| to - from).sum()),
        unknown: (all.cut, all.missing),
    };
    out.insert(0, whole);
    out
}

fn red(job: JobAt, all: &Tries, tries: &[&Tried], failed: &Tried) -> Red {
    let passes = || tries.iter().filter(|t| t.passed).map(|t| t.took());
    let (from, to) = failed.ran;
    let at_once = |t: &&Tried| t.test != failed.test && t.ran.0 < to && t.ran.1 > from;
    let mut beside: OfJob<'_> = HashMap::new();
    for t in all.all.iter().filter(at_once) {
        beside.entry(&t.test).or_default().push(t);
    }
    let mut named: Vec<(TestId, Micros)> = beside
        .iter()
        .filter_map(|(test, t)| Some(((*test).clone(), longest(t)?.took())))
        .collect();
    named.sort_by(|a, b| (b.1, &a.0).cmp(&(a.1, &b.0)));
    let count = named.len();
    named.truncate(BESIDE);
    Red {
        job,
        first: failed.clone(),
        failed: (tries.iter().filter(|t| !t.passed).count(), tries.len()),
        passed_later: tries
            .iter()
            .any(|t| t.passed && (t.run, t.round) == (failed.run, failed.round) && t.nth > failed.nth),
        passes_took: passes().min().zip(passes().max()),
        beside: (count, named),
    }
}

/// The longest of these tries that passed.
fn passed_in(tries: &[&Tried]) -> Option<Micros> {
    tries.iter().filter(|t| t.passed).map(|t| t.took()).max()
}

fn twice(jobs: &[(JobAt, &Tries, OfJob<'_>)]) -> (Vec<Twice>, usize) {
    let mut out = Vec::new();
    for (i, (a_job, _, a)) in jobs.iter().enumerate() {
        for (b_job, _, b) in &jobs[i + 1..] {
            let of_both = || a.iter().filter_map(|(test, t)| Some((*test, t, b.get(test)?)));
            let mut both: Vec<(&TestId, Micros, Micros)> = of_both()
                .filter_map(|(test, x, y)| Some((test, passed_in(x)?, passed_in(y)?)))
                .collect();
            let never_passed = of_both().count() - both.len();
            if both.is_empty() && never_passed == 0 {
                continue;
            }
            let sum = both.iter().fold((0, 0), |s, (_, x, y)| (s.0 + x, s.1 + y));
            let (jobs, together) = if sum.0 <= sum.1 {
                ((*a_job, *b_job), sum)
            } else {
                both.iter_mut().for_each(|(_, x, y)| std::mem::swap(x, y));
                ((*b_job, *a_job), (sum.1, sum.0))
            };
            both.sort_by(|p, q| (q.2 - q.1, p.0).cmp(&(p.2 - p.1, q.0)));
            let tests = both.len();
            let slower = both.into_iter().take(APART).filter(|(_, x, y)| y > x);
            out.push(Twice {
                jobs,
                tests,
                never_passed,
                together,
                apart: slower.map(|(test, x, y)| (test.clone(), x, y)).collect(),
            });
        }
    }
    out.sort_by_key(|t| (std::cmp::Reverse(t.tests), t.jobs));
    first(out, PAIRS)
}
