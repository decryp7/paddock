// ci-runs-reader: says whether the server still releases the waiting jobs of an unfinished run; it gives no pass/fail verdict
//! A run that stands still because the server released none of its waiting jobs (roadmap 2039).
//!
//! On 1 January 2027 the program that holds Gitea's queues refused every write. From then on no job started that waited for another one, on the
//! whole server, and nothing said so: runs 15278 to 15282 stood still beside free runners. Gitea has no repair of its own yet (their change 41092
//! looks every five minutes). [`forgotten`] decides whether one run stands still, [`server_state`] what that means for the server, and both get
//! everything as arguments.
//!
//! Not seen: a job that waited for a place in a concurrency group (`pending`) when the queues stopped. Nobody can tell it from one that waits
//! there rightly, so such a run counts as one that goes on.

use super::client::{Client, JobTimes, RunInfo};
use super::time::ts;
use crate::health::Healthz;
use devkit_next::CiServer;
use serde_json::Value;

/// How long after its last job a run may have no other one. Of 333 runs the slowest took 30 s.
const RELEASED_WITHIN: i64 = 5 * 60 * 1_000_000;

/// Whether the server forgot a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// It goes on, or it has nothing left to start.
    No,
    /// It stands still.
    Still {
        /// When its last job ended, in microseconds.
        since: i64,
        /// The jobs that the server did not start.
        waits: Vec<String>,
    },
    /// Why that can't be said.
    Unknown(String),
}

/// Whether the run with these jobs, as the server wrote them, stands still at `now` (microseconds). They have to be all of its jobs, the one
/// that makes the page too ([`Client::raw_jobs`]): that is the one that was forgotten.
pub fn forgotten(jobs: &[Value], now: i64) -> Standing {
    let jobs: Vec<JobTimes> = jobs.iter().map(JobTimes::from_json).collect();
    let waits: Vec<String> = jobs.iter().filter(|j| j.status == "requested").map(|j| j.name.clone()).collect();
    // `requested` waits for another job. Every other word, also one we don't know, is a job that somebody still has in hand.
    if waits.is_empty() || jobs.iter().any(|j| !matches!(j.status.as_str(), "requested" | "completed")) {
        return Standing::No;
    }
    // A skipped job has the year 1970 as its end, and `JobTimes` reads that as none.
    match jobs.iter().filter_map(|j| j.completed).max() {
        None => Standing::Unknown("no job of it has an end time".into()),
        Some(since) if now - since < RELEASED_WITHIN => Standing::No,
        Some(since) => Standing::Still { since, waits },
    }
}

/// [`forgotten`] for run `run`, with one question to the server.
pub fn look(client: &mut Client<'_>, run: u64, now: i64) -> Standing {
    match client.raw_jobs(run, None) {
        Ok(Some(jobs)) => forgotten(&jobs, now),
        Ok(None) => Standing::Unknown("the server doesn't have its jobs any more".into()),
        Err(why) => Standing::Unknown(format!("its jobs could not be read: {why}")),
    }
}

fn made(run: &RunInfo) -> Option<i64> {
    ts(&run.created_at).filter(|ms| *ms > 0.0).map(|ms| (ms * 1000.0).round() as i64)
}

/// Whether `run` is old enough to be asked about: a younger one can't have stood still for five minutes.
pub fn old_enough(run: &RunInfo, now: i64) -> bool {
    made(run).is_none_or(|at| now - at >= RELEASED_WITHIN)
}

/// Whether the server has worked again since `since` (microseconds): a run that was made after it has ended as passed or failed, and so the
/// server released its page job. The health page can say `pass` while old runs still stand, and then a restart would be for nothing.
pub fn works_since(runs: &[RunInfo], since: i64) -> bool {
    let ended = |r: &RunInfo| {
        [&r.conclusion, &r.status]
            .into_iter()
            .any(|w| matches!(w.as_str(), "success" | "failure"))
    };
    runs.iter()
        .any(|r| r.finished() && ended(r) && made(r).is_some_and(|at| at > since))
}

/// What whoever waits for `run` is told of it: [`sentence`] when it stands still, why that isn't known, or nothing. A young run costs no
/// question, another one costs one, and one that stands still a second one for the newest runs.
pub fn told(client: &mut Client<'_>, run: &RunInfo, now: i64) -> Option<String> {
    if run.finished() || !old_enough(run, now) {
        return None;
    }
    match look(client, run.id, now) {
        Standing::No => None,
        Standing::Unknown(why) => Some(format!("Whether run {} stands still is not known: {why}.", run.id)),
        Standing::Still { since, waits } => {
            Some(match client.runs_page(1) {
                Ok(page) => sentence(run.id, since, &waits, works_since(&page.runs, since)),
                // No run that ended is seen, so the sentence says "not known yet"; the reason stands behind it.
                Err(why) => format!(
                    "{} The newest runs could not be read: {why}",
                    sentence(run.id, since, &waits, false)
                ),
            })
        }
    }
}

/// The time now, as this file counts it.
pub fn now() -> i64 {
    super::time::now_secs() * 1_000_000
}

/// How the server is, from the runs that stand still (the newest first), its health page, and whether it works again ([`works_since`], asked for
/// the last of them). `Err`: that isn't known, and why.
pub fn server_state(standing: Vec<u64>, health: &Healthz, works: bool) -> Result<CiServer, String> {
    match health {
        Healthz::Fails(parts) => Ok(CiServer::Ill(parts.clone())),
        Healthz::Unknown(why) => Err(format!("{why}; runs that stand still: {}", standing.len())),
        Healthz::Pass if standing.is_empty() => Ok(CiServer::Well),
        Healthz::Pass => Ok(CiServer::Forgot { runs: standing, works }),
    }
}

/// [`server_state`] with every question to the server. Only a run that is older than five minutes costs one.
pub fn server(client: &mut Client<'_>, health: &Healthz, now: i64) -> Result<CiServer, String> {
    if matches!(health, Healthz::Fails(_)) {
        return server_state(Vec::new(), health, false);
    }
    let (mut standing, mut last) = (Vec::new(), 0);
    let unfinished = super::dispatch::unfinished_runs(client)?;
    // per-item: the server lists jobs by run only, and few unfinished runs are older than five minutes
    for run in unfinished.iter().filter(|r| old_enough(r, now)) {
        match look(client, run.id, now) {
            Standing::No => {}
            Standing::Still { since, .. } => {
                standing.push(run.id);
                last = last.max(since);
            }
            Standing::Unknown(why) => return Err(format!("run {}: {why}", run.id)),
        }
    }
    let works = !standing.is_empty() && works_since(&client.runs_page(1)?.runs, last);
    server_state(standing, health, works)
}

/// What whoever waits for run `run` is told when it stands still and no part of the server is known to fail; `works` as in [`server_state`].
pub fn sentence(run: u64, since: i64, waits: &[String], works: bool) -> String {
    let minutes = since.div_euclid(60_000_000).rem_euclid(24 * 60);
    let names: Vec<String> = waits.iter().map(|w| format!("\"{w}\"")).collect();
    let rest = if works {
        format!("The server works again. End it: `./dev ci cancel {run} --force`. It then counts as cancelled, not as passed.")
    } else {
        format!(
            "Not known yet whether the server starts any waiting job. If a part of it is said to fail, its repair comes first. Then start one small run, `./dev ci run-test` on Linux. If it ends, end this one: `./dev ci cancel {run} --force`. If it stands still too, tell the user: save Gitea's log, then restart Gitea."
        )
    };
    format!(
        "Run {run} stands still since {:02}:{:02} UTC: the server didn't start {}, and no other job is queued or running. {rest}",
        minutes / 60,
        minutes % 60,
        names.join(", ")
    )
}

#[cfg(test)]
#[path = "forgotten/tests.rs"]
mod tests;
