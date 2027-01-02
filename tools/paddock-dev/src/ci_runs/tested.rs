//! What a finished scheduled run tested: the one answer every reader of a night or a weekly run asks before it says "green" ([`super::nightly_hold`],
//! [`super::dispatch_guards::newest_night`]). It is decided from what the run was meant to test and never from a list of job names to leave out:
//! each plan job that ran recorded its scope ([`crate::run_scope`]), and the jobs that scope expects either finished or did not. Gates, audits,
//! caller rows and the jobs that run whatever the plan says are in no plan's selection, so they prove nothing here. A record that cannot be
//! read is not measured (ER-33). For `weekly-apps.yml` the apps are the ones the workflow calls ci.yml for at the run's commit.

use super::client::{Client, RunInfo, TimedJob};
use super::nightly_hold::{WEEKLY_APPS, is_a_night};
use crate::job_outcome::JobOutcome;
use crate::plan_since::is_plan_name;
use crate::run_scope::{Declared, RanProblem, check_ran, strip_caller};
use std::collections::BTreeSet;

/// What a finished run tested.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Tested {
    /// No plan job ran, or every plan selected nothing: its gate ended it (a landing in CI, or main unchanged). It says nothing of the tests.
    Nothing,
    /// It tested what it planned; each entry is a part it was meant to test and did not, with why (empty: all of it).
    Read(Vec<String>),
}

fn ran(o: &JobOutcome) -> bool {
    matches!(o, JobOutcome::Passed | JobOutcome::Failed)
}

/// What the finished run `info` tested, by its job list `jobs`. A failed job is evidence whatever else is unknown, so a red run whose record
/// cannot be read names that as a part not tested; without one the unreadable record is an error, never green. A night's cancelled jobs are parts
/// not tested too, and no error: its reader names each of them ([`super::dispatch_guards::failed_jobs`]).
pub(super) fn of_run(client: &mut Client, info: &RunInfo, jobs: &[TimedJob]) -> Result<Tested, String> {
    let plans: Vec<&TimedJob> = jobs.iter().filter(|j| is_plan_name(&j.name) && ran(&j.outcome)).collect();
    if plans.is_empty() {
        return Ok(Tested::Nothing);
    }
    let red = jobs.iter().any(|j| !j.is_caller() && j.outcome == JobOutcome::Failed);
    if red && is_a_night(info.workflow()) {
        return Ok(Tested::Read(Vec::new()));
    }
    let (mut scopes, mut unread) = (Vec::new(), Vec::new());
    for plan in plans.iter().filter(|p| p.outcome == JobOutcome::Passed) {
        match super::verdict::scope_of_plan(client, info.id, plan.id, plans.len() == 1) {
            Ok(d) => scopes.push(d),
            Err(e) => unread.push(format!("the scope a plan job recorded cannot be read ({e})")),
        }
    }
    if unread.is_empty() && !scopes.is_empty() && scopes.iter().all(selects_nothing) {
        return Ok(Tested::Nothing);
    }
    let gaps = if info.workflow() == WEEKLY_APPS {
        let called = called_apps(client, info)?;
        let gaps: Vec<String> = called.iter().filter_map(|app| app_gap(app, &scopes, jobs)).collect();
        if gaps.len() == called.len() && !red {
            return Err([gaps, unread].concat().join("; "));
        }
        [gaps, unread].concat()
    } else {
        let gaps = |jobs: &[(String, JobOutcome)]| [scopes.iter().filter_map(|d| gap(d, jobs)).collect(), unread.clone()].concat();
        let mut jobs: Vec<(String, JobOutcome)> = jobs
            .iter()
            .map(|j| (strip_caller(&j.name).to_string(), j.outcome.clone()))
            .collect();
        let all = gaps(&jobs);
        if is_a_night(info.workflow()) {
            for (_, outcome) in jobs.iter_mut().filter(|(_, o)| *o == JobOutcome::Cancelled) {
                *outcome = JobOutcome::Failed;
            }
        }
        let unnamed = gaps(&jobs);
        if !unnamed.is_empty() && !red && all == unnamed {
            return Err(unnamed.join("; "));
        }
        all
    };
    Ok(Tested::Read(gaps))
}

/// Whether the finished run `info` tested all that it planned.
pub fn everything(client: &mut Client, info: &RunInfo) -> Result<bool, String> {
    let jobs = client.all_jobs(info.id)?.ok_or("the server has no jobs of it")?;
    Ok(matches!(of_run(client, info, &jobs)?, Tested::Read(gaps) if gaps.is_empty()))
}

/// Whether the plan switched no project and no app on.
fn selects_nothing(d: &Declared) -> bool {
    d.ran.jobs.is_empty() && d.ran.apps.is_empty()
}

/// Why the jobs a plan expects did not all finish, `None` when they did. An app's own workflow declares names its plan may leave out
/// ([`check_ran`] maps ci.yml's only), so there one finished job beside the plan is asked for.
fn gap(d: &Declared, jobs: &[(String, JobOutcome)]) -> Option<String> {
    if selects_nothing(d) {
        return None;
    }
    match check_ran(d, jobs) {
        Err(RanProblem::NotRun(why) | RanProblem::Missing(why)) => return Some(why),
        Ok(()) => {}
    }
    let finished = |name: &String| !is_plan_name(name) && jobs.iter().any(|(n, o)| n == name && ran(o));
    (!d.expected.keys().any(finished)).then(|| "no job its plan selected finished".to_string())
}

/// Why `app` was not tested: no plan of the run selected a leg of it, or a leg one selected did not finish.
fn app_gap(app: &str, scopes: &[Declared], jobs: &[TimedJob]) -> Option<String> {
    let own = format!("{app}@");
    let legs: BTreeSet<&str> = scopes
        .iter()
        .filter(|d| d.ran.apps.iter().any(|leg| leg.starts_with(&own)))
        .flat_map(|d| &d.expected)
        .filter(|(_, e)| e.leg.get("app").is_some_and(|a| a == app))
        .map(|(name, _)| name.as_str())
        .collect();
    if legs.is_empty() {
        return Some(format!("{app}: no plan of the run selected a leg of it"));
    }
    let open: Vec<&str> = legs
        .into_iter()
        .filter(|leg| !jobs.iter().any(|j| strip_caller(&j.name) == *leg && ran(&j.outcome)))
        .collect();
    (!open.is_empty()).then(|| format!("{app}: did not finish: {}", open.join(", ")))
}

/// The apps the run's workflow calls ci.yml for (`with: app:`), read at the run's commit. None at all is an error: the run would prove nothing.
fn called_apps(client: &mut Client, info: &RunInfo) -> Result<BTreeSet<String>, String> {
    let path = format!(".gitea/workflows/{}", info.workflow());
    let text = client
        .file_at(&info.head_sha, &path)?
        .ok_or_else(|| format!("{path} does not exist at {}", info.head_sha))?;
    let doc = paddock_ci_config::yaml::parse(&text).map_err(|e| format!("{path} is not YAML: {e}"))?;
    let apps: BTreeSet<String> = doc
        .get("jobs")
        .map(|j| j.entries())
        .unwrap_or_default()
        .iter()
        .filter_map(|(_, job)| job.get("with")?.get_text("app").map(str::to_string))
        .collect();
    if apps.is_empty() {
        return Err(format!("{path} calls ci.yml for no app"));
    }
    Ok(apps)
}
