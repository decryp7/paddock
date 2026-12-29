//! Jobs on machines with a fixed number of slots: which chain of jobs set the length of a run, and what the run would have taken had
//! some of the work been gone. Pure: times and jobs are passed in, and no project, host or server is named.
//!
//! Two ways to ask "what if", because neither alone is right:
//! - [`Waits::AsSeen`]: every job waits for a slot as long as it really did. Too careful: the work that goes frees a slot.
//! - [`Waits::Replayed`]: the slots are given out again, first the jobs that really started first. A replay is a model, so its result is
//!   compared with a replay of what really happened, never with the clock; [`Outcome::run_end`] of the unchanged replay beside the real
//!   end says how good the model is.

use super::model::Micros;
use std::collections::{BTreeMap, BTreeSet};

/// A job that starts this soon after it could have has not waited for a slot.
const PROMPT: Micros = 20_000_000;
/// A slot that a job leaves is taken this soon by the job that waited for it.
const HANDOVER: Micros = 30_000_000;

/// One job that ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// Its id.
    pub id: u64,
    /// The run it belongs to.
    pub run: u64,
    /// Its name.
    pub name: String,
    /// The machine that ran it: its slots are shared by the jobs of every run.
    pub pool: String,
    /// When it was put into the queue.
    pub created: Micros,
    /// When it started.
    pub start: Micros,
    /// When it ended.
    pub end: Micros,
    /// The jobs it waited for, as places in the list.
    pub needs: Vec<usize>,
    /// Whether it ended red.
    pub red: bool,
    /// Somebody started it again at `created`: it could not start earlier, however long ago the jobs it needs had ended.
    pub again: bool,
    /// It was started again later. It held its slot, and that is all: it is no part of its run's end, chain or colour.
    pub past: bool,
}

impl Job {
    /// How long it ran.
    pub fn duration(&self) -> Micros {
        self.end - self.start
    }
}

/// When job `i` could have started: when the last job it needs had ended.
pub fn ready(jobs: &[Job], i: usize) -> Micros {
    earliest(&jobs[i], jobs[i].needs.iter().map(|n| jobs[*n].end).max())
}

/// The same when the last job it needs ends at `needed`.
fn earliest(job: &Job, needed: Option<Micros>) -> Micros {
    match needed {
        Some(t) if job.again => t.max(job.created),
        Some(t) => t,
        None => job.created,
    }
}

/// The jobs of `run` that count for it.
pub fn of_run(jobs: &[Job], run: u64) -> impl Iterator<Item = usize> + '_ {
    (0..jobs.len()).filter(move |i| jobs[*i].run == run && !jobs[*i].past)
}

/// The most jobs seen at once on each machine. The number of slots is not known; this is what was in use.
pub fn seen_at_once(jobs: &[Job]) -> BTreeMap<String, usize> {
    let mut edges: Vec<(&str, Micros, i32)> = jobs
        .iter()
        .filter(|j| j.end > j.start)
        .flat_map(|j| [(j.pool.as_str(), j.start, 1), (j.pool.as_str(), j.end, -1)])
        .collect();
    // At the same moment the end comes first: a handed-over slot is one slot.
    edges.sort();
    let mut out: BTreeMap<String, usize> = BTreeMap::new();
    let (mut pool, mut now) = ("", 0i32);
    for (p, _, step) in edges {
        if p != pool {
            (pool, now) = (p, 0);
        }
        now += step;
        let most = out.entry(p.to_string()).or_default();
        *most = (*most).max(usize::try_from(now).unwrap_or(0));
    }
    out
}

/// Why a job of the chain did not start earlier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cause {
    /// It was the first: nothing came before it.
    First,
    /// It started when this job, which it needs, had ended.
    Needed(usize),
    /// It waited this long for a slot, and got the one this job left.
    Slot(usize, Micros),
    /// It waited this long, and no job of any run that was read left a slot then.
    Unknown(Micros),
}

/// One job of the chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// The job, as a place in the list.
    pub job: usize,
    /// Why it did not start earlier.
    pub cause: Cause,
}

/// The chain of jobs that set the end of `run`, first job first. It goes back from the job that ended last: to the job that left it its
/// slot, or to the needed job that ended last. A slot that a job of another run left is named as the cause, and the chain goes on with
/// the needed job, so it stays inside the run.
pub fn chain(jobs: &[Job], run: u64) -> Vec<Link> {
    let last = of_run(jobs, run).max_by_key(|i| jobs[*i].end);
    last.map(|last| chain_to(jobs, last)).unwrap_or_default()
}

/// The same back from the job `last`, whichever of its run it is.
pub fn chain_to(jobs: &[Job], last: usize) -> Vec<Link> {
    let run = jobs[last].run;
    let mut out = Vec::new();
    let mut next = Some(last);
    let mut seen = BTreeSet::new();
    while let Some(i) = next.filter(|i| seen.insert(*i)) {
        let waited = jobs[i].start - ready(jobs, i);
        let needed = jobs[i].needs.iter().copied().max_by_key(|n| jobs[*n].end);
        let left_by = || {
            (0..jobs.len())
                .filter(|k| *k != i && jobs[*k].pool == jobs[i].pool)
                .filter(|k| (0..=HANDOVER).contains(&(jobs[i].start - jobs[*k].end)))
                // The slot of a job of the same run explains more; among equals the one that ended last.
                .max_by_key(|k| (jobs[*k].end, jobs[*k].run == run))
        };
        let (cause, back) = match (waited > PROMPT, needed) {
            (true, _) => match left_by() {
                Some(k) if jobs[k].run == run => (Cause::Slot(k, waited), Some(k)),
                Some(k) => (Cause::Slot(k, waited), needed),
                None => (Cause::Unknown(waited), needed),
            },
            (false, Some(n)) => (Cause::Needed(n), Some(n)),
            (false, None) => (Cause::First, None),
        };
        out.push(Link { job: i, cause });
        next = back;
    }
    out.reverse();
    out
}

/// How much earlier `run` would have ended had its last job not waited for a slot: the other jobs, or that job itself, end next.
pub fn gain_without_last_wait(jobs: &[Job], run: u64) -> Micros {
    let of_run = || of_run(jobs, run);
    let Some(last) = of_run().max_by_key(|i| jobs[*i].end) else {
        return 0;
    };
    let others = of_run().filter(|i| *i != last).map(|i| jobs[i].end).max().unwrap_or(0);
    jobs[last].end - others.max(ready(jobs, last) + jobs[last].duration())
}

/// How waits for a slot are taken in a "what if".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waits {
    /// Every job waits as long as it did.
    AsSeen,
    /// The slots are given out again.
    Replayed,
}

/// What is different in a "what if". Empty: nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Change {
    /// Jobs that are not there at all.
    pub gone: BTreeSet<usize>,
    /// Jobs that take this much less time (never less than nothing).
    pub shorter: BTreeMap<usize, Micros>,
    /// Runs that end with their first red job.
    pub stop_at_red: BTreeSet<u64>,
}

/// What the jobs did after a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// Each job's new times: `None` for one that is gone or never started.
    at: Vec<Option<(Micros, Micros)>>,
    /// The jobs a stop at a red one ended or kept from starting, in the order they had really started.
    pub cut: Vec<usize>,
}

impl Outcome {
    /// When the last job of `run` ends; `None` when none ran.
    pub fn run_end(&self, jobs: &[Job], run: u64) -> Option<Micros> {
        let ends = self.at.iter().zip(jobs).filter(|(_, j)| j.run == run && !j.past);
        ends.filter_map(|(t, _)| t.map(|(_, e)| e)).max()
    }
}

/// Plays the jobs with `change` on machines with `slots` slots each ([`seen_at_once`] over as long a time as was read).
pub fn what_if(jobs: &[Job], slots: &BTreeMap<String, usize>, change: &Change, waits: Waits) -> Outcome {
    let length = |i: usize| (jobs[i].duration() - change.shorter.get(&i).copied().unwrap_or(0)).max(0);
    let mut at: Vec<Option<(Micros, Micros)>> = vec![None; jobs.len()];
    let mut cut: Vec<usize> = Vec::new();
    let mut stopped: BTreeSet<u64> = BTreeSet::new();
    let mut waiting: Vec<usize> = (0..jobs.len()).filter(|i| !change.gone.contains(i)).collect();
    waiting.sort_by_key(|i| (jobs[*i].start, jobs[*i].id));
    let mut running: Vec<usize> = Vec::new();
    let mut now = Micros::MIN;
    // Each round starts what can start now, then goes to the next moment at which something ends or becomes ready.
    loop {
        running.sort_by_key(|i| at[*i].map(|(_, e)| e));
        while let Some(i) = running.first().copied().filter(|i| at[*i].is_some_and(|(_, e)| e <= now)) {
            running.remove(0);
            if jobs[i].red && change.stop_at_red.contains(&jobs[i].run) && stopped.insert(jobs[i].run) {
                let end = at[i].map_or(now, |(_, e)| e);
                cut.extend(
                    waiting
                        .iter()
                        .chain(&running)
                        .copied()
                        .filter(|k| jobs[*k].run == jobs[i].run && !jobs[*k].past),
                );
                waiting.retain(|w| jobs[*w].run != jobs[i].run);
                for (t, j) in at.iter_mut().zip(jobs) {
                    if j.run == jobs[i].run
                        && let Some((_, e)) = t
                    {
                        *e = (*e).min(end);
                    }
                }
            }
        }
        // When a waiting job could start; `None` while a job it needs has not ended.
        let could = |i: usize, at: &[Option<(Micros, Micros)>]| -> Option<Micros> {
            let needs: Vec<usize> = jobs[i].needs.iter().copied().filter(|n| !change.gone.contains(n)).collect();
            let from = needs.iter().map(|n| at[*n].map(|(_, e)| e)).collect::<Option<Vec<_>>>()?;
            let from = earliest(&jobs[i], from.into_iter().max());
            Some(match waits {
                Waits::AsSeen => from + (jobs[i].start - ready(jobs, i)).max(0),
                Waits::Replayed => from,
            })
        };
        let mut left = Vec::new();
        let mut next: Option<Micros> = None;
        for i in std::mem::take(&mut waiting) {
            let from = could(i, &at);
            let used = running.iter().filter(|r| jobs[**r].pool == jobs[i].pool).count();
            let free = waits == Waits::AsSeen || used < slots.get(&jobs[i].pool).copied().unwrap_or(1);
            match from {
                Some(t) if t <= now && free => {
                    let start = if waits == Waits::AsSeen { t } else { now };
                    at[i] = Some((start, start + length(i)));
                    running.push(i);
                }
                Some(t) if t > now => {
                    next = Some(next.map_or(t, |n: Micros| n.min(t)));
                    left.push(i);
                }
                _ => left.push(i),
            }
        }
        waiting = left;
        let ends = running.iter().filter_map(|i| at[*i].map(|(_, e)| e)).min();
        match [next, ends].into_iter().flatten().min() {
            Some(t) => now = now.max(t),
            None => break,
        }
    }
    cut.sort_unstable_by_key(|i| (jobs[*i].start, jobs[*i].id));
    Outcome { at, cut }
}

/// The schedule `to` after its run `next` also has to do the `jobs` of an earlier run, whose schedule is `from`, and what they need. A job
/// that `next` does anyway is not added. An added one runs its whole time; how long it waited for a slot in the earlier run says nothing about
/// this one, so it stands where it is ready: give the slots out again ([`Waits::Replayed`]) to see when it starts. With an empty `to` this
/// builds a round of nothing but these jobs.
pub fn carried(from: &[Job], jobs: &[usize], to: &[Job], next: u64) -> Vec<Job> {
    let mut all: BTreeSet<usize> = BTreeSet::new();
    let mut open = jobs.to_vec();
    while let Some(i) = open.pop() {
        if all.insert(i) {
            open.extend(&from[i].needs);
        }
    }
    // A job stands after the ones it needs.
    let mut all: Vec<usize> = all.into_iter().collect();
    all.sort_by_key(|i| (from[*i].start, from[*i].id));
    let mut out = to.to_vec();
    let mut place: BTreeMap<&str, usize> = of_run(to, next).map(|i| (to[i].name.as_str(), i)).collect();
    let created = of_run(to, next).map(|i| to[i].created).min().unwrap_or(0);
    for i in all {
        let job = &from[i];
        if place.contains_key(job.name.as_str()) {
            continue;
        }
        let needs = job
            .needs
            .iter()
            .filter_map(|n| place.get(from[*n].name.as_str()))
            .copied()
            .collect();
        let added = Job {
            run: next,
            created,
            needs,
            red: false,
            again: false,
            past: false,
            ..job.clone()
        };
        out.push(added);
        let last = out.len() - 1;
        let start = ready(&out, last);
        (out[last].start, out[last].end) = (start, start + job.duration());
        place.insert(&job.name, last);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Micros = 1_000_000;

    fn job(run: u64, name: &str, pool: &str, start: i64, end: i64, needs: &[usize]) -> Job {
        Job {
            id: 0,
            run,
            name: name.into(),
            pool: pool.into(),
            created: 0,
            start: start * S,
            end: end * S,
            needs: needs.to_vec(),
            red: false,
            again: false,
            past: false,
        }
    }

    /// One plan job, then three jobs of 300, 400 and 200 s on a machine with two slots: the last one waits for the first.
    fn run() -> Vec<Job> {
        vec![
            job(1, "plan", "small", 0, 50, &[]),
            job(1, "a", "big", 50, 350, &[0]),
            job(1, "b", "big", 52, 452, &[0]),
            job(1, "c", "big", 351, 551, &[0]),
        ]
    }

    fn ends(jobs: &[Job], change: &Change) -> (i64, i64) {
        let end = |w| what_if(jobs, &seen_at_once(jobs), change, w).run_end(jobs, 1).unwrap() / S;
        (end(Waits::AsSeen), end(Waits::Replayed))
    }

    #[test]
    fn the_chain_goes_back_through_the_slot_and_the_needed_job() {
        let jobs = run();
        assert_eq!(
            chain(&jobs, 1),
            vec![
                Link {
                    job: 0,
                    cause: Cause::First
                },
                Link {
                    job: 1,
                    cause: Cause::Needed(0)
                },
                Link {
                    job: 3,
                    cause: Cause::Slot(1, 301 * S)
                },
            ]
        );
        assert_eq!(seen_at_once(&jobs), BTreeMap::from([("small".into(), 1), ("big".into(), 2)]));
    }

    #[test]
    fn the_gain_without_the_last_wait_is_bounded_by_the_other_jobs() {
        // c would run from 50 to 250, so b, the next to end, at 452 sets the end.
        assert_eq!(gain_without_last_wait(&run(), 1), 99 * S);
        let alone = [job(1, "plan", "small", 5, 50, &[])];
        assert_eq!(gain_without_last_wait(&alone, 1), 5 * S);
    }

    #[test]
    fn a_slot_held_by_another_run_is_named_and_without_that_run_the_wait_is_unknown() {
        let mut jobs = run();
        jobs[1].run = 2;
        let c = chain(&jobs, 1);
        assert_eq!(c.last().unwrap().cause, Cause::Slot(1, 301 * S));
        let jobs_of: Vec<usize> = c.iter().map(|l| l.job).collect();
        assert_eq!(jobs_of, [0, 3], "the chain stays inside the run");
        jobs.remove(1);
        assert_eq!(chain(&jobs, 1).last().unwrap().cause, Cause::Unknown(301 * S));
    }

    #[test]
    fn nothing_changed_gives_the_real_end_and_a_replay_close_to_it() {
        let (seen, replayed) = ends(&run(), &Change::default());
        assert_eq!((seen, replayed), (551, 550));
    }

    #[test]
    fn less_work_ends_earlier_only_when_the_slot_it_frees_counts() {
        let change = Change {
            shorter: BTreeMap::from([(1, 200 * S)]),
            ..Change::default()
        };
        // As seen: c still waits 301 s. Replayed: c starts at 150 and ends at 350, so b is the last at 450.
        assert_eq!(ends(&run(), &change), (551, 450));
        let gone = Change {
            gone: BTreeSet::from([3]),
            ..Change::default()
        };
        assert_eq!(ends(&run(), &gone), (452, 450));
    }

    #[test]
    fn a_run_that_stops_at_its_first_red_job_ends_there_and_frees_its_slots() {
        let mut jobs = run();
        jobs[1].red = true;
        jobs.push(job(2, "other", "big", 551, 601, &[]));
        jobs[4].created = 60 * S;
        let change = Change {
            stop_at_red: BTreeSet::from([1]),
            ..Change::default()
        };
        assert_eq!(ends(&jobs, &change), (350, 350));
        let end = |w| what_if(&jobs, &seen_at_once(&jobs), &change, w).run_end(&jobs, 2).unwrap() / S;
        assert_eq!((end(Waits::AsSeen), end(Waits::Replayed)), (601, 400));
        // The same run without a red job is not stopped.
        jobs[1].red = false;
        assert_eq!(ends(&jobs, &change).0, 551);
    }

    #[test]
    fn the_jobs_a_stop_cuts_run_in_the_next_round_unless_it_does_them_anyway() {
        let mut jobs = run();
        jobs[1].red = true;
        let change = Change {
            stop_at_red: BTreeSet::from([1]),
            ..Change::default()
        };
        let stopped = what_if(&jobs, &seen_at_once(&jobs), &change, Waits::AsSeen);
        assert_eq!(stopped.cut, [2, 3], "b was running and c was waiting when a went red at 350");
        // The next round did only the plan and the failed a. b and c start when the plan is done: that c waited 301 s for a slot before says nothing.
        let next = [job(2, "plan", "small", 1000, 1050, &[]), job(2, "a", "big", 1050, 1350, &[0])];
        let all = carried(&jobs, &stopped.cut, &next, 2);
        assert_eq!(all[..2], next);
        let added: Vec<(&str, i64, i64, &[usize])> = all[2..]
            .iter()
            .map(|j| (j.name.as_str(), j.start / S, j.end / S, j.needs.as_slice()))
            .collect();
        assert_eq!(added, [("b", 1050, 1450, &[0][..]), ("c", 1050, 1250, &[0][..])]);
        // The slots given out again: c takes the one that a leaves.
        let end = |jobs: &[Job]| what_if(jobs, &seen_at_once(&run()), &Change::default(), Waits::Replayed).run_end(jobs, 2);
        assert_eq!((end(&next), end(&all)), (Some(350 * S), Some(550 * S)));
        // A round of nothing but the red job, with the plan it needs.
        let round: Vec<String> = carried(&jobs, &[1], &[], 2).into_iter().map(|j| j.name).collect();
        assert_eq!(round, ["plan", "a"]);
        // A full next round has them already.
        let full: Vec<Job> = run().into_iter().map(|j| Job { run: 2, ..j }).collect();
        assert_eq!(carried(&jobs, &stopped.cut, &full, 2), full);
    }

    #[test]
    fn an_earlier_attempt_holds_its_slot_and_counts_for_nothing_else() {
        // c failed at 551; somebody started it again at 2000, long after its plan had ended.
        let mut jobs = run();
        jobs[3].past = true;
        jobs.push(job(1, "c", "big", 2010, 2110, &[0]));
        (jobs[4].again, jobs[4].created) = (true, 2000 * S);
        assert_eq!(ready(&jobs, 4), 2000 * S);
        assert_eq!(chain(&jobs, 1).iter().map(|l| l.job).collect::<Vec<_>>(), [0, 4]);
        assert_eq!(ends(&jobs, &Change::default()), (2110, 2100), "never before it was asked for");
        assert_eq!(seen_at_once(&jobs)["big"], 2);
        jobs.truncate(4);
        assert_eq!(ends(&jobs, &Change::default()).0, 452, "the earlier attempt is not its run's end");
    }

    #[test]
    fn a_job_that_waits_for_a_job_that_is_gone_starts_when_it_was_queued() {
        let change = Change {
            gone: BTreeSet::from([0]),
            ..Change::default()
        };
        let o = what_if(&run(), &seen_at_once(&run()), &change, Waits::Replayed);
        assert_eq!(o.run_end(&run(), 1), Some(500 * S));
    }
}
