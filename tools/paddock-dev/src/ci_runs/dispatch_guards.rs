// ci-runs-reader: the failed jobs of a run, the runs of a branch, and main's newest nightly
//! Questions about the runs on the server that several readers ask alike: whether a run says anything about its commit, which jobs of it
//! failed, whether it is one of a branch, and which nightly speaks for main ([`newest_night`]).

use super::client::{Client, RunInfo, TimedJob};
use crate::job_outcome::JobOutcome;
use std::collections::BTreeSet;

/// Whether a run that ended so says nothing about its commit, so that the one before it still counts.
pub fn passed_over(conclusion: &str) -> bool {
    matches!(conclusion, "cancelled" | "skipped")
}

/// Jobs whose failure only restates other jobs' (the nightly's installers verdict): left out when another job failed too.
const AGGREGATES: &[&str] = &["installers verdict"];

/// What stands behind the name of a cancelled job in [`failed_jobs`].
pub const CANCELLED: &str = " (cancelled: not measured)";

/// The failed jobs of a finished run's job list: failures, and cancelled jobs marked as not measured; a reusable workflow's caller
/// (it spans its children, which are listed) and an aggregate whose inputs also failed are left out.
pub fn failed_jobs(jobs: &[TimedJob]) -> Vec<String> {
    let mut out: Vec<(bool, String)> = jobs
        .iter()
        .filter(|j| !j.is_caller())
        .filter_map(|j| match j.outcome {
            JobOutcome::Failed => Some((AGGREGATES.iter().any(|a| j.name.starts_with(a)), j.name.clone())),
            JobOutcome::Cancelled => Some((false, format!("{}{CANCELLED}", j.name))),
            // A finished run's job: a pass, a skip (the gate or a failed need left it out), or a word the reader does not know.
            JobOutcome::Passed | JobOutcome::Skipped | JobOutcome::Unfinished | JobOutcome::Unknown(_) => None,
        })
        .collect();
    if out.iter().any(|(agg, _)| !agg) {
        out.retain(|(agg, _)| !agg);
    }
    out.into_iter().map(|(_, n)| n).collect()
}

/// How many pages of 50 runs the readers look through at most.
pub(super) const PAGES: u32 = 4;
/// How many finished nightlies that measured nothing are passed over at most.
pub(super) const SKIPPED_NIGHTS: usize = 10;

pub(super) fn on_branch(r: &RunInfo, branch: &str) -> bool {
    r.git_ref().strip_prefix("refs/heads/").unwrap_or(r.git_ref()) == branch
}

/// What the night reader does with a nightly run by how the server says it ended: every state the server knows has an arm, and a state it
/// does not know is unread, never passed over (decision 932 of 2026-12-23, review of 3e13991343: a cancelled night with three red jobs, run 8331,
/// was dropped before the reader saw it and the green night behind it, 8284, cleared the landing).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fate {
    /// Read its jobs: red ones hold, a green one is the answer. `success`, `failure` and `cancelled` (a cancelled night's jobs are named
    /// "not measured", so it is red, and a cancelled night that left no red job tested nothing and is unread).
    Judge,
    /// Not finished: red so far when a job has failed (it holds now); nothing red yet says nothing, and the night before speaks.
    Running,
    /// By design it did nothing: its own gate ended it (`skipped`). It never clears the night before it.
    PassedOver,
    /// A state this code does not know: unread, with its run.
    Unknown,
}

/// Every conclusion the server is known to give a finished run, for the test that walks through them all.
#[cfg(test)]
pub(super) const KNOWN_CONCLUSIONS: [&str; 4] = ["success", "failure", "cancelled", "skipped"];

/// The fate of a run on main by its status and conclusion; the one place that names them.
pub(super) fn fate(r: &RunInfo) -> Fate {
    if !r.finished() {
        return Fate::Running;
    }
    match r.conclusion.as_str() {
        "success" | "failure" | "cancelled" => Fate::Judge,
        "skipped" => Fate::PassedOver,
        _ => Fate::Unknown,
    }
}

/// The night that speaks for main, with its jobs: the NEWEST nightly run on main (a scheduled one when `scheduled`), and every night is
/// answered ([`Fate`]): judged, red so far, or unread with its run. A night that tested nothing because its own gate ended it is passed over
/// by name, so it never clears the red night before it; when it has a red job all the same (the audit does not wait for the gate) and the
/// night behind it is green, it is the one that speaks. `Ok(None)`: none among the newest runs. A night whose record cannot be read is an
/// error with its run, never green and never passed over (ER-33).
pub(super) fn newest_night(client: &mut Client, scheduled: bool) -> Result<Option<(RunInfo, Vec<TimedJob>)>, super::nightly_hold::Unread> {
    use super::nightly_hold::Unread;
    use super::tested::{Tested, of_run};
    let mut ended_red = None;
    let mut skipped = 0;
    for page in 1..=PAGES {
        let p = client.runs_page_where(page, "branch=main").map_err(Unread::of)?;
        let n = p.runs.len();
        for r in p.runs {
            if !on_branch(&r, "main") || !super::nightly_hold::is_a_night(r.workflow()) || (scheduled && r.event != "schedule") {
                continue;
            }
            // Every failure below names the run it was reading: `nightly-ack --unmeasured --run <id>` is the way out of a night that cannot be judged.
            let at = |why: String| Unread { run: Some(r.id), why };
            let fate = fate(&r);
            match fate {
                Fate::PassedOver => {
                    skipped += 1;
                    if skipped >= SKIPPED_NIGHTS {
                        return Ok(ended_red);
                    }
                    continue;
                }
                Fate::Unknown => {
                    return Err(at(format!(
                        "run {} ended in a state this reader does not know (status {:?}, conclusion {:?})",
                        r.id, r.status, r.conclusion
                    )));
                }
                Fate::Running | Fate::Judge => {}
            }
            let jobs = client
                .all_jobs(r.id)
                .map_err(&at)?
                .ok_or_else(|| at(format!("run {} has no job list", r.id)))?;
            let red = !failed_jobs(&jobs).is_empty();
            if fate == Fate::Running {
                if red {
                    return Ok(Some((r, jobs)));
                }
                continue; // still running with nothing red yet: the night before speaks
            }
            // A cancelled night with no failed or cancelled job in its list (jobs that never started may not be listed at all) is no green
            // night: it is unread with its run, whatever else was tested.
            if r.conclusion == "cancelled" && !red {
                return Err(at(format!(
                    "run {} was cancelled and no job of it is red or cancelled in its list",
                    r.id
                )));
            }
            let tested = of_run(client, &r, &jobs).map_err(|e| at(format!("what run {} tested is not measured: {e}", r.id)))?;
            if tested != Tested::Nothing {
                return Ok(if red { Some((r, jobs)) } else { ended_red.or(Some((r, jobs))) });
            }
            if red && ended_red.is_none() {
                ended_red = Some((r, jobs));
            }
            skipped += 1;
            if skipped >= SKIPPED_NIGHTS {
                return Ok(ended_red);
            }
        }
        if n < 50 {
            break;
        }
    }
    Ok(ended_red)
}

/// The apps of main (`apps/<app>/paddock.ci.json` at `origin/main`): a nightly ran on main, so the hold reads main's apps, whatever
/// checkout asks. A commit that cannot be read is an error, never "no apps".
pub fn apps_on_main(root: &std::path::Path) -> Result<BTreeSet<String>, String> {
    crate::git::Git::new(root)
        .paths(&["ls-tree", "-r", "-z", "--name-only", "origin/main", "--", "apps"])
        .map(|files| crate::plan::apps_of(&files))
        .map_err(|e| format!("the apps of origin/main cannot be read: {e}"))
}

#[cfg(test)]
mod tests;
