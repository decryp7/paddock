//! How busy the machines of a run were, and what the programs of each job did, from the readings that the launcher wrote into the jobs'
//! records. Pure. It judges nothing: how full a machine was at a red test says [`super::machines`].
//!
//! A reading is about the time since the one before it, and about the whole machine, so the readings of two jobs on one machine say the same.

use super::model::Micros;
use super::programs::{JobPrograms, StepView};
use paddock_cli::outcome::Measured;
use std::collections::BTreeMap;

const SECOND: Micros = 1_000_000;
/// The least time that one value of a curve stands for: the launcher reads every 5 seconds.
const LEAST: Micros = 10 * SECOND;
/// A curve has at most this many values.
const VALUES: i64 = 240;
/// So many of a job's programs are named.
const PROGRAMS: usize = 3;

/// The processors of one machine during a run, in hundredths of one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Busy {
    /// How many were busy in each stretch of the time, on average; `None` where nobody looked.
    pub values: Vec<Option<u64>>,
    /// The most that one reading said.
    pub most: u64,
    /// How many the machine has, when its records say it.
    pub cores: Option<u64>,
}

/// How much time one value of a curve stands for when it shows `long`.
pub fn every(long: Micros) -> Micros {
    let seconds = (long + VALUES * SECOND - 1) / (VALUES * SECOND);
    (seconds * SECOND).max(LEAST)
}

/// How busy a machine was from `from` to `to`, from the records of the jobs on it; `None` when no reading of that time says it.
pub fn busy(jobs: &[&JobPrograms], from: Micros, to: Micros) -> Option<Busy> {
    let every = every(to - from);
    let count = usize::try_from((to - from + every - 1) / every).unwrap_or(0);
    // How much of each stretch the readings are about, and the busy processors over that time.
    let mut sums = vec![(0i128, 0i128); count];
    let (mut most, mut cores) = (None, None);
    for step in jobs.iter().flat_map(|j| &j.steps) {
        cores = cores.or(step.cores);
        for (began, at, sample) in stretches(step) {
            // conformance: dropped-error — a reading that does not say it leaves its time without a value, and the curve has a gap there
            let Some(value) = sample.cores_busy.ok().map(|h| u64::from(h.0)) else {
                continue;
            };
            if at < from || began > to {
                continue;
            }
            most = most.max(Some(value));
            for (n, (time, sum)) in sums.iter_mut().enumerate().skip(slot(began, from, every)) {
                let begins = from + Micros::try_from(n).unwrap_or(Micros::MAX / every) * every;
                if begins >= at {
                    break;
                }
                let part = i128::from(at.min(begins + every) - began.max(begins));
                *time += part;
                *sum += part * i128::from(value);
            }
        }
    }
    let value = |(time, sum): (i128, i128)| (time > 0).then(|| u64::try_from(sum / time).unwrap_or(u64::MAX));
    Some(Busy {
        values: sums.into_iter().map(value).collect(),
        most: most?,
        cores,
    })
}

fn slot(at: Micros, from: Micros, every: Micros) -> usize {
    usize::try_from((at - from).max(0) / every).unwrap_or(usize::MAX)
}

/// The readings of a step with the time that each is about.
fn stretches(step: &StepView) -> impl Iterator<Item = (Micros, Micros, &paddock_run::programs::Sample)> {
    let mut before = step.at;
    step.readings.iter().map(move |(at, sample)| {
        // With lines missing, the one before it may be one of them.
        let began = if step.whole() { before } else { before.max(at - LEAST) };
        before = *at;
        (began.min(*at), *at, sample)
    })
}

/// What the programs of one job did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Did {
    /// The processors that its own steps had busy, in hundredths, on average over their time; `None` when they took none.
    pub own: Measured<Option<u64>>,
    /// The same for everything on the machine, over the time of the readings; `None` when no step took long enough for one.
    pub busy: Measured<Option<Share>>,
    /// The least memory that was free, in bytes; `None` as above.
    pub least_free: Measured<Option<u64>>,
    /// The longest time in which nothing of a step moved, and the step; `None` when it has no step.
    pub quiet: Measured<Option<(Micros, String)>>,
    /// The programs with the most processor time, then those of which it is not known: one of them may have the most.
    pub programs: Measured<Vec<Program>>,
}

/// The programs of one name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// The name.
    pub name: String,
    /// How many ran.
    pub count: u64,
    /// Their processor time, with that of everything they started.
    pub took: Measured<Micros>,
}

/// How many processors of a machine were busy, with whatever ran there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Share {
    /// On average.
    pub all: u64,
    /// How much time the readings are about.
    pub seen: Micros,
}

/// What the programs of `job` did.
pub fn did(job: &JobPrograms) -> Did {
    if let Some(why) = job.gap() {
        let not = || why.clone();
        return Did {
            own: Measured::not(not()),
            busy: Measured::not(not()),
            least_free: Measured::not(not()),
            quiet: Measured::not(not()),
            programs: Measured::not(not()),
        };
    }
    let samples = || job.steps.iter().flat_map(stretches);
    let free: Measured<Vec<u64>> = Measured::all(samples().map(|(_, _, s)| s.free_bytes.map_err(|u| u.word()).into()));
    let quiet = job.steps.iter().map(|s| match &s.end {
        Some(end) => match end.used.longest_quiet_ms {
            Ok(ms) => Measured::Value((micros(ms), s.title.clone())),
            Err(why) => Measured::not(why.word()),
        },
        None => s.took().map(|_| (0, String::new())),
    });
    Did {
        own: own(job),
        busy: match shares(job) {
            None if samples().next().is_some() => Measured::not("no reading says it"),
            share => Measured::Value(share),
        },
        least_free: free.map(|all| all.into_iter().min()),
        quiet: Measured::all(quiet).map(|all| all.into_iter().max_by_key(|(long, _)| *long)),
        programs: programs(job),
    }
}

fn micros(ms: u64) -> Micros {
    Micros::try_from(ms.saturating_mul(1000)).unwrap_or(Micros::MAX)
}

/// The average that its own steps had busy. The system counts a step's processor time to its end; the readings miss what begins and ends between
/// two of them, on Windows more than half.
fn own(job: &JobPrograms) -> Measured<Option<u64>> {
    let steps = || job.steps.iter().filter(|s| !s.inside);
    let used = steps().map(|s| match &s.end {
        Some(end) => end.used.cpu_ms.map_err(|why| why.word()).into(),
        None => s.took(),
    });
    let used: Measured<u64> = used.sum();
    let times: Measured<Vec<(Micros, Micros)>> = Measured::all(steps().map(|s| s.took().map(|ms| (s.at, s.at.saturating_add(micros(ms))))));
    match (used, times) {
        (Measured::Not(why), _) | (_, Measured::Not(why)) => Measured::Not(why),
        (Measured::Value(used), Measured::Value(times)) => {
            // Steps that ran beside each other share their time.
            let (mut long, mut until) = (0, Micros::MIN);
            for (from, to) in times {
                long += (to - from.max(until)).max(0);
                until = until.max(to);
            }
            Measured::Value((long > 0).then(|| {
                let mean = i128::from(used) * 100_000 / i128::from(long);
                u64::try_from(mean).unwrap_or(u64::MAX)
            }))
        }
    }
}

/// The average over the readings that say it.
fn shares(job: &JobPrograms) -> Option<Share> {
    let (mut time, mut all) = (0i128, 0i128);
    for (began, at, s) in job.steps.iter().flat_map(stretches) {
        // conformance: dropped-error — a first reading has nothing to compare with; what is left out here is missing in `seen`, which the page shows
        let Ok(busy) = s.cores_busy else {
            continue;
        };
        let part = i128::from(at - began);
        time += part;
        all += part * i128::from(busy.0);
    }
    let mean = |sum: i128| u64::try_from(sum / time).unwrap_or(u64::MAX);
    (time > 0).then(|| Share {
        all: mean(all),
        seen: Micros::try_from(time).unwrap_or(Micros::MAX),
    })
}

/// Whether a program of the job asked the compile cache.
pub fn used_the_cache(job: &JobPrograms) -> bool {
    job.steps.iter().flat_map(StepView::used).any(|(name, ..)| name == "sccache")
}

fn programs(job: &JobPrograms) -> Measured<Vec<Program>> {
    type Both<'a> = (Vec<&'a Measured<u64>>, Vec<&'a Measured<u64>>);
    let mut of: BTreeMap<&str, Both<'_>> = BTreeMap::new();
    for (name, count, cpu) in job.steps.iter().flat_map(StepView::used) {
        let all = of.entry(name).or_default();
        all.0.push(count);
        all.1.push(cpu);
    }
    let sum = |all: Vec<&Measured<u64>>| all.into_iter().cloned().sum::<Measured<u64>>();
    let all = of.into_iter().map(|(name, (count, cpu))| {
        let took = sum(cpu).map(micros);
        sum(count).map(|count| Program {
            name: name.into(),
            count,
            took,
        })
    });
    Measured::all(all).map(|all| {
        let (mut known, unread): (Vec<Program>, Vec<Program>) = all.into_iter().partition(|p| matches!(p.took, Measured::Value(_)));
        let time = |p: &Program| match p.took {
            Measured::Value(took) => took,
            Measured::Not(_) => 0,
        };
        known.retain(|p| time(p) >= SECOND);
        known.sort_by_key(|p| std::cmp::Reverse(time(p)));
        known.truncate(PROGRAMS);
        known.extend(unread);
        known
    })
}

#[cfg(test)]
#[path = "load_tests.rs"]
mod tests;
