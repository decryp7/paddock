//! The tests that failed last go first: [`add`] gives each leg of ci.yml's plan its failed tests of an earlier run in the field [`FIELD`],
//! beside what the leg does anyway. The leg's step "Failed last time" (`./dev ci failed-first`) runs them before the rest.
//!
//! The field changes nothing else: neither which legs there are nor what they run, so it is no part of the scope that a run declares. It is not
//! the leg's `filter`, which stands for a leg that runs only those tests and leaves its other steps out.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::plan_since::{MAX_FILTER, Rerun, Scope, SincePlan};
use paddock_ci_config::jobs::WORKSPACE_JOBS;
use serde_json::Value;

/// The variable that holds the number of the earlier run (ci.yml's input `failed_first`).
pub const ENV: &str = "PLAN_FAILED_FIRST";

/// The field of a leg: the filterset of its tests that failed last.
pub const FIELD: &str = "first";

/// Whether `leg` is the one that `red` was: the same app and machine, and the same part of a split job.
fn same(leg: &Value, red: &Rerun, part: bool) -> bool {
    let is = |field: &str, was: &Option<String>| leg[field].as_str().unwrap_or("") == was.as_deref().unwrap_or("");
    is("app", &red.leg.app) && is("os", &red.leg.os) && (!part || is("part_label", &red.leg.part_label))
}

/// Writes the failed tests of `red` into the legs of `outputs`; the lines say what each leg got, and what goes first nowhere.
pub fn add(outputs: &mut [(String, String)], red: &SincePlan) -> Vec<String> {
    if let Some(why) = &red.everything {
        return vec![format!(
            "::warning::plan: which tests of run {} go first is not known: {why}. Everything runs in its usual order",
            red.run
        )];
    }
    let mut said = Vec::new();
    for job in &red.reruns {
        let (filter, count) = match &job.scope {
            Scope::Tests { filter, tests } => (filter, tests.len()),
            Scope::Job(why) => {
                said.push(format!("plan: nothing of \"{}\" (run {}) goes first: {why}", job.name, red.run));
                continue;
            }
        };
        let output = match job.key.as_deref() {
            Some("app") => Some("apps"),
            key => WORKSPACE_JOBS.iter().find(|w| Some(w.job) == key).map(|w| w.legs),
        };
        let legs = outputs.iter_mut().find(|(name, _)| Some(name.as_str()) == output);
        match legs.map(|(_, text)| put(text, job, filter)) {
            Some(Ok(0)) | None => said.push(format!("plan: \"{}\" (run {}) is no job of this run", job.name, red.run)),
            Some(Ok(_)) => said.push(format!(
                "::notice::{}: {count} test(s) that failed in run {} go first",
                job.name, red.run
            )),
            Some(Err(why)) => said.push(format!(
                "::warning::plan: nothing of \"{}\" (run {}) goes first: {why}",
                job.name, red.run
            )),
        }
    }
    said
}

/// Puts `filter` into the legs of `text` that `job` was; how many. A job that is split another way now gives it to all its parts on that machine:
/// which part holds a test is known only once it is built, so each of them runs these tests first. A list that no command line takes is refused.
fn put(text: &mut String, job: &Rerun, filter: &str) -> Result<usize, String> {
    let mut legs: Vec<Value> = serde_json::from_str(text).map_err(|e| format!("its legs can't be read: {e}"))?;
    let part = legs.iter().any(|l| same(l, job, true));
    let mut n = 0;
    // A leg with `test_skip` tests nothing in this run.
    for leg in legs
        .iter_mut()
        .filter(|l| same(l, job, part) && l["test_skip"].as_str() != Some("true"))
    {
        let had = leg[FIELD].as_str().filter(|f| !f.is_empty());
        let all = had.map_or_else(|| filter.to_string(), |had| format!("{had} | {filter}"));
        if all.len() > MAX_FILTER {
            return Err(format!("their list has {} characters, and a command takes {MAX_FILTER}", all.len()));
        }
        leg[FIELD] = all.into();
        n += 1;
    }
    *text = serde_json::json!(legs).to_string();
    Ok(n)
}

#[cfg(test)]
mod tests;
