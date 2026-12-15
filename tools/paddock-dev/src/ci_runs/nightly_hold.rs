// ci-runs-reader: the latest scheduled nightly on main and its red jobs, for the landing hold (user decision 359)
//! A red nightly holds trains (user decision 359, its second half). The newest finished scheduled `nightly.yml` run on main that measured
//! something ([`latest`]) is read with its red jobs, each with its first error (the failing step's own line, [`super::rule54::read_run`],
//! the reader rule 54 prints with). `./dev ci landing-held` holds a train's landing while that nightly is red and a red job has no fix
//! branch recorded for it (`./dev ci nightly-ack <job> --fix-branch <b>`, [`record_ack`]), until a later nightly is green ([`judge`]).
//! `./dev ci fix-items --nightly` files one fix item per red job in the lessons file ([`add_to_lessons`]).
//!
//! The acknowledgements live in the repository's state folder, like the rule 54 records: `<state>/nightly-ack/<run>.json`, one file per
//! nightly run, `{"run": <id>, "jobs": {"<job>": "<fix branch>"}}`. A nightly that cannot be read is not held (ER-33), never a pass; so is
//! a nightly that tested a commit without this rule ([`RULE_FILE`]: no nightly has run since the rule landed). The hold is report-only
//! until its first green use is recorded in `docs/ci-dispatch-guards.toml` (guard `red-nightly`, ER-41).

use super::client::Client;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The workflow file of the nightly.
pub const NIGHTLY: &str = "nightly.yml";

/// The workflow file of the escape monitor (user decision 427): its own scheduled workflow, after the night's end. Its red job is read as
/// one more red job of the nightly it follows, so the hold, the acknowledgements and the fix items need no second reader.
pub const MONITOR: &str = "escape-monitor.yml";

/// The file whose presence in a nightly's commit says the nightly ran with this rule in the tree.
pub const RULE_FILE: &str = "tools/paddock-dev/src/ci_runs/nightly_hold.rs";

/// One red job of a nightly: its name and its first error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedJob {
    /// The job's name as the run lists it.
    pub job: String,
    /// The first error of its failing step, on one line.
    pub error: String,
}

/// The newest finished scheduled nightly on main that measured something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nightly {
    /// The run.
    pub run: u64,
    /// The commit it tested.
    pub sha: String,
    /// Its red jobs; empty when it is green.
    pub red: Vec<RedJob>,
}

/// What the latest nightly says about a landing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hold {
    /// Nothing holds the landing; the text says what was seen.
    Clear(String),
    /// The nightly is red and these jobs have no fix branch recorded.
    Held {
        /// The nightly run.
        run: u64,
        /// The commit it tested.
        sha: String,
        /// The red jobs with no fix branch, each with its first error.
        jobs: Vec<RedJob>,
    },
    /// The nightly could not be read, or none has run with the rule (why): never a pass (ER-33).
    NotMeasured(String),
}

fn short(sha: &str) -> &str {
    sha.get(..10).unwrap_or(sha)
}

/// The hold of `latest` (the newest finished scheduled nightly, or why it cannot be read). `has_rule(sha)` says whether the nightly's
/// commit carries this rule ([`RULE_FILE`]); `acks` are the fix branches recorded for the nightly's run, by job.
pub fn judge(
    latest: Result<Option<Nightly>, String>,
    has_rule: &mut dyn FnMut(&str) -> Result<bool, String>,
    acks: &mut dyn FnMut(u64) -> Result<BTreeMap<String, String>, String>,
) -> Hold {
    let n = match latest {
        Err(why) => return Hold::NotMeasured(format!("the nightly runs on main cannot be read ({why})")),
        Ok(None) => {
            return Hold::NotMeasured(format!(
                "no finished scheduled {NIGHTLY} run on main that measured something among the newest runs"
            ));
        }
        Ok(Some(n)) => n,
    };
    match has_rule(&n.sha) {
        Err(why) => {
            return Hold::NotMeasured(format!(
                "whether nightly run {} ({}) ran with this rule cannot be read ({why})",
                n.run,
                short(&n.sha)
            ));
        }
        Ok(false) => {
            return Hold::NotMeasured(format!(
                "no nightly has run since the rule landed: the newest, run {} ({}), tested a commit without {RULE_FILE}",
                n.run,
                short(&n.sha)
            ));
        }
        Ok(true) => {}
    }
    if n.red.is_empty() {
        return Hold::Clear(format!("the newest scheduled nightly, run {} ({}), is green", n.run, short(&n.sha)));
    }
    let acked = match acks(n.run) {
        Ok(a) => a,
        Err(why) => {
            return Hold::NotMeasured(format!(
                "the fix branches recorded for nightly run {} cannot be read ({why})",
                n.run
            ));
        }
    };
    let open: Vec<RedJob> = n.red.iter().filter(|j| !acked.contains_key(&j.job)).cloned().collect();
    if open.is_empty() {
        let named: Vec<String> = n.red.iter().map(|j| format!("{} -> {}", j.job, acked[&j.job])).collect();
        return Hold::Clear(format!(
            "nightly run {} ({}) is red, and every red job has a fix branch: {}",
            n.run,
            short(&n.sha),
            named.join("; ")
        ));
    }
    Hold::Held {
        run: n.run,
        sha: n.sha,
        jobs: open,
    }
}

impl Hold {
    /// The one line a landing prints for a hold that is not clear: why, and the next step with its commands.
    pub fn line(&self) -> String {
        match self {
            Hold::Clear(seen) => seen.clone(),
            Hold::Held { run, sha, jobs } => format!(
                "the newest scheduled nightly, run {run} ({}), is red and {} red job(s) have no fix branch: {}. Next: file them (`./dev ci fix-items --nightly`), then for each a fix branch: `./dev ci nightly-ack \"<job>\" --fix-branch <branch>`, or wait for a green nightly",
                short(sha),
                jobs.len(),
                jobs.iter()
                    .map(|j| format!("{} ({})", j.job, j.error))
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
            Hold::NotMeasured(why) => format!("the nightly hold is not measured, never a pass (ER-33): {why}"),
        }
    }
}

/// The newest finished scheduled nightly on main that measured something (a night its gate skipped measured nothing and is passed over,
/// as the green-main guard does), with each red job's first error. `Ok(None)`: none among the newest runs.
pub fn latest(client: &mut Client) -> Result<Option<Nightly>, String> {
    use super::dispatch_guards::{PAGES, SKIPPED_NIGHTS, failed_jobs, measured, on_branch};
    let mut skipped = 0;
    for page in 1..=PAGES {
        let p = client.runs_page_where(page, "branch=main")?;
        let n = p.runs.len();
        for r in p.runs {
            if !on_branch(&r, "main")
                || r.workflow() != NIGHTLY
                || r.event != "schedule"
                || !r.finished()
                || matches!(r.conclusion.as_str(), "cancelled" | "skipped")
            {
                continue;
            }
            let jobs = client.timed_jobs(r.id)?.ok_or_else(|| format!("run {} has no job list", r.id))?;
            if !measured(&jobs) {
                skipped += 1;
                if skipped >= SKIPPED_NIGHTS {
                    return Ok(None);
                }
                continue;
            }
            let mut nightly = of_run(client, r.id, &r.head_sha, &failed_jobs(&jobs))?;
            add_monitor(client, &mut nightly)?;
            return Ok(Some(nightly));
        }
        if n < 50 {
            break;
        }
    }
    Ok(None)
}

/// The run of the escape monitor that judged the nightly `nightly` (user decision 427): the newest finished run of [`MONITOR`] on main
/// with a verdict whose id is above the nightly's (it starts after the night, and runs ids only grow), from `runs`, newest first. A
/// cancelled or skipped monitor run measured nothing and is passed over.
pub fn monitor_run_after(runs: &[super::client::RunInfo], nightly: u64) -> Option<&super::client::RunInfo> {
    runs.iter()
        .find(|r| r.workflow() == MONITOR && r.id > nightly && r.finished() && !matches!(r.conclusion.as_str(), "cancelled" | "skipped"))
}

/// Adds the red job of the monitor run that follows `nightly` (none when the monitor has not run since, or it is green): the hold
/// treats it like any other red job of the night.
fn add_monitor(client: &mut Client, nightly: &mut Nightly) -> Result<(), String> {
    use super::dispatch_guards::{PAGES, failed_jobs, on_branch};
    for page in 1..=PAGES {
        let p = client.runs_page_where(page, "branch=main")?;
        let n = p.runs.len();
        let main: Vec<_> = p.runs.into_iter().filter(|r| on_branch(r, "main")).collect();
        if let Some(m) = monitor_run_after(&main, nightly.run) {
            let jobs = client.timed_jobs(m.id)?.ok_or_else(|| format!("run {} has no job list", m.id))?;
            let failed = failed_jobs(&jobs);
            if !failed.is_empty() {
                nightly.red.extend(of_run(client, m.id, &m.head_sha, &failed)?.red);
            }
            return Ok(());
        }
        if n < 50 || main.last().is_some_and(|r| r.id <= nightly.run) {
            break;
        }
    }
    Ok(())
}

/// The nightly `run` on `sha` with its failed jobs (`failed`, as [`super::dispatch_guards::failed_jobs`] names them) and their first
/// errors. A green run reads no log; a red one reads at most [`super::rule54::MAX_LOGS`] logs, and a job past them says so.
fn of_run(client: &mut Client, run: u64, sha: &str, failed: &[String]) -> Result<Nightly, String> {
    if failed.is_empty() {
        return Ok(Nightly {
            run,
            sha: sha.to_string(),
            red: Vec::new(),
        });
    }
    let read = super::rule54::read_run(client, run)?;
    let red = failed
        .iter()
        .map(|name| RedJob {
            job: name.clone(),
            error: read.failed.iter().find(|j| &j.name == name).map_or_else(
                || {
                    if name.ends_with("(cancelled: not measured)") {
                        "cancelled: not measured".to_string()
                    } else {
                        format!("its log was not read (only the first {} failed jobs are)", super::rule54::MAX_LOGS)
                    }
                },
                |j| j.error.clone(),
            ),
        })
        .collect();
    Ok(Nightly {
        run,
        sha: sha.to_string(),
        red,
    })
}

/// The nightly `run` as [`latest`] reads it, for `./dev ci fix-items --nightly --run <id>` and `nightly-ack --run <id>`.
pub fn read(client: &mut Client, run: u64) -> Result<Nightly, String> {
    use super::dispatch_guards::failed_jobs;
    let info = client.run(run)?.ok_or_else(|| format!("the server has no run {run}"))?;
    if info.workflow() != NIGHTLY {
        return Err(format!("run {run} is a run of {}, not of {NIGHTLY}", info.workflow()));
    }
    if !info.finished() {
        return Err(format!("run {run} has not finished"));
    }
    let jobs = client.timed_jobs(run)?.ok_or_else(|| format!("run {run} has no job list"))?;
    of_run(client, run, &info.head_sha, &failed_jobs(&jobs))
}

/// Whether the commit `sha` of the checkout at `root` carries [`RULE_FILE`]. A commit the checkout does not have is an error (fetch).
pub fn has_rule(root: &Path, sha: &str) -> Result<bool, String> {
    let git = crate::git::Git::new(root);
    git.text(&["cat-file", "-e", &format!("{sha}^{{commit}}")])
        .map_err(|e| format!("the checkout has no commit {} ({e}); run `git fetch origin`", short(sha)))?;
    Ok(git.text(&["cat-file", "-e", &format!("{sha}:{RULE_FILE}")]).is_ok())
}

// ---- the recorded fix branches ----

/// `<state>/nightly-ack/<run>.json`.
pub fn ack_path(state: &Path, run: u64) -> PathBuf {
    state.join("nightly-ack").join(format!("{run}.json"))
}

/// The fix branches recorded for nightly `run`, by job. No file: none.
pub fn read_acks(state: &Path, run: u64) -> Result<BTreeMap<String, String>, String> {
    let p = ack_path(state, run);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(format!("{}: {e}", p.display())),
    };
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("{} is not JSON ({e})", p.display()))?;
    if v["run"].as_u64() != Some(run) {
        return Err(format!("{} is for another run than {run}", p.display()));
    }
    let jobs = v["jobs"].as_object().ok_or_else(|| format!("{} has no jobs", p.display()))?;
    jobs.iter()
        .map(|(job, b)| {
            b.as_str()
                .filter(|b| !b.trim().is_empty())
                .map(|b| (job.clone(), b.to_string()))
                .ok_or_else(|| format!("{}: the fix branch of {job:?} is not a name", p.display()))
        })
        .collect()
}

/// Records `branch` as the fix branch of red job `job` of nightly `nightly` (merged with what is recorded; a job's later record replaces
/// its earlier one). Refuses a job that is not red in that run.
pub fn record_ack(state: &Path, nightly: &Nightly, job: &str, branch: &str) -> Result<(), String> {
    if !nightly.red.iter().any(|j| j.job == job) {
        let red: Vec<&str> = nightly.red.iter().map(|j| j.job.as_str()).collect();
        return Err(format!(
            "{job:?} is not a red job of nightly run {} (red: {})",
            nightly.run,
            if red.is_empty() { "none".to_string() } else { red.join(", ") }
        ));
    }
    let mut acks = read_acks(state, nightly.run)?;
    acks.insert(job.to_string(), branch.to_string());
    let p = ack_path(state, nightly.run);
    let value = json!({ "run": nightly.run, "jobs": acks });
    paddock_env::write_atomic(&p, value.to_string().as_bytes(), false).map_err(|e| format!("{}: {e}", p.display()))
}

// ---- the fix items ----

/// The lessons bullet for the red jobs of nightly `n`: one fix item per job, with its first error.
pub fn lessons_entry(n: &Nightly) -> String {
    let mut out = format!(
        "- **From the scheduled nightly run {} ({}), red; each job holds the next train's landing until it has a fix branch (`./dev ci nightly-ack`) or a later nightly is green:**\n",
        n.run,
        n.sha.get(..9).unwrap_or(&n.sha)
    );
    for j in &n.red {
        out.push_str(&format!("  `{}` (nightly run {}): {}.\n", j.job, n.run, j.error));
    }
    out.push_str("  Next: a failing reproduction for each first.\n");
    out
}

/// The lessons text with the nightly's fix items added at the end, `None` when it is green or its items are in it already.
pub fn add_to_lessons(text: &str, n: &Nightly) -> Option<String> {
    if n.red.is_empty()
        || n.red
            .iter()
            .all(|j| text.contains(&format!("`{}` (nightly run {}):", j.job, n.run)))
    {
        return None;
    }
    Some(super::fix_items::append_entry(text, &lessons_entry(n)))
}

#[cfg(test)]
mod tests;
