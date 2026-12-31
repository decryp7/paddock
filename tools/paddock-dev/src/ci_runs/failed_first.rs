// ci-runs-reader: the newest runs of a branch, for the tests that failed there last and run first in the next run; no pass/fail on a commit
//! Which run of a branch failed last ([`last_red`]). A new run of the branch gets its number in the input [`INPUT`], and the plan job then
//! gives each leg its tests that failed there ([`crate::plan_first`]): they run before everything else of the leg, and the leg runs whole
//! after them (roadmap 1994; it builds decision 757 and replaces the separate round of 759).
//!
//! It only saves time. So what can't be read is said, and the run goes out without it.

use super::client::{Client, RunInfo, encode_path};
use super::dispatch::{ReadWorkflow, RunKind, takes_input};
use super::dispatch_guards::on_branch;
use super::first_red;

/// The input of a workflow that takes the number of the run whose failed tests go first.
pub const INPUT: &str = "failed_first";

/// How many runs of the branch are looked at. Runs that say nothing (cancelled before a job failed) are few in a row.
const LOOKS: usize = 10;

/// What a run says about the tests that failed last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Says {
    /// A job of it failed.
    Red,
    /// It passed, and with it all that had failed before.
    Green,
    /// Nothing failed in it as far as it came: the run before it speaks.
    Nothing,
}

/// What a run says by the way it ended. One that a newer run cancelled, or is about to, says red when a job of it had failed: the repaired
/// trial is sent while the red one still goes, and a landing stops its run. `failed` is asked only then: a job that failed because the run was
/// stopped is no failed test.
fn says(finished: bool, conclusion: &str, failed: impl FnOnce() -> Result<bool, String>) -> Result<Says, String> {
    Ok(match (finished, conclusion) {
        (true, "success") => Says::Green,
        (true, "failure") => Says::Red,
        (true, "skipped") => Says::Nothing,
        _ if failed()? => Says::Red,
        _ => Says::Nothing,
    })
}

/// The run of `workflow` on `branch` that failed last, `None` when a newer one passed or none failed.
pub fn last_red(client: &mut Client, workflow: &str, branch: &str) -> Result<Option<u64>, String> {
    let page = client.runs_page_where(1, &format!("event=workflow_dispatch&branch={}", encode_path(branch)))?;
    let of_branch = |r: &&RunInfo| r.workflow() == workflow && on_branch(r, branch);
    for run in page.runs.iter().filter(of_branch).take(LOOKS) {
        match says(run.finished(), &run.conclusion, || first_red::tests_failed(client, run))? {
            Says::Red => return Ok(Some(run.id)),
            Says::Green => return Ok(None),
            Says::Nothing => {}
        }
    }
    Ok(None)
}

/// The value of [`INPUT`] for a new run with `inputs`, or `None`: the workflow takes none, the caller gave one, the run does only a part, or
/// nothing failed. `log` gets what a person should know.
pub fn of(
    client: &mut Client,
    workflow: &str,
    read: ReadWorkflow<'_>,
    git_ref: &str,
    inputs: &[(String, String)],
    log: &mut dyn FnMut(&str),
) -> Option<u64> {
    let whole = matches!(RunKind::of(inputs), RunKind::Full | RunKind::Member);
    if !whole || inputs.iter().any(|(k, _)| k == INPUT) || !takes_input(workflow, read, INPUT) {
        return None;
    }
    let branch = git_ref.strip_prefix("refs/heads/").unwrap_or(git_ref);
    match last_red(client, workflow, branch) {
        Ok(Some(run)) => {
            log(&format!(
                "::notice::dispatch: run {run} of {branch} failed last: its failed tests run first in each job, and then everything"
            ));
            Some(run)
        }
        Ok(None) => None,
        Err(why) => {
            log(&format!(
                "::warning::dispatch: which run of {branch} failed last is not known ({why}): this run does everything in its usual order"
            ));
            None
        }
    }
}

#[cfg(test)]
mod tests;
