// ci-runs-reader: the latest scheduled nightly on main and its red jobs, for the landing hold (user decision 359)
//! A red nightly holds trains (user decision 359, its second half). The newest finished scheduled `nightly.yml` run on main that measured
//! something ([`latest`]) is read with its red jobs, each with its first error (the failing step's own line, [`super::rule54::read_run`],
//! the reader rule 54 prints with). `./dev ci landing-held` holds a train's landing while that nightly is red and a red job has no fix
//! branch recorded for it (`./dev ci nightly-ack <job> --fix-branch <b>`, or `--commit <sha>` for a fix that landed and whose branch was deleted, [`record_ack`]), until a later nightly is green ([`judge`]). The fix's commit is what is recorded; a job whose commit is on main is counted fixed, any other shows "fix pending: <branch>".
//! `./dev ci fix-items --nightly` files one fix item per red job in the lessons file ([`add_to_lessons`]), and `--weekly` does so for the
//! newest weekly runs of the inactive apps ([`latest_weekly`]), which hold nothing.
//!
//! The acknowledgements live in the repository's state folder, like the rule 54 records: `<state>/nightly-ack/<run>.json`, one file per
//! nightly run, `{"run": <id>, "jobs": {"<job>": {"branch": ..., "commit": ...}}}`. A nightly that cannot be read is not held (ER-33), never a pass; so is
//! a nightly that tested a commit without this rule ([`RULE_FILE`]: no nightly has run since the rule landed). The hold is report-only
//! until its first green use is recorded in `docs/ci-dispatch-guards.toml` (guard `red-nightly`, ER-41).

use super::client::{Client, RunInfo};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The workflow file of the nightly.
pub const NIGHTLY: &str = "nightly.yml";

/// The weekly run of the inactive apps (decision 892 of 2026-12-22): its own workflow, so no reader of a night sees it.
pub const WEEKLY_APPS: &str = "weekly-apps.yml";

/// Whether a run of `workflow` is a night: the one question every reader of "the newest nightly" asks (the red-nightly hold, the green-main
/// guard, `ci fix-items --nightly`, `nightly-ack`). The weekly run of the inactive apps is not one, red or green, so it never holds a
/// landing and never makes a night green.
pub fn is_a_night(workflow: &str) -> bool {
    workflow == NIGHTLY
}

/// The workflows whose scheduled runs on main are the weekly runs of the inactive apps: Debrief is no leg of ci.yml, so its weekly run is its
/// own workflow's.
pub const WEEKLIES: [&str; 2] = [WEEKLY_APPS, "debrief.yml"];

/// The oldest the newest weekly run may be and still speak for this week: seven days, and six hours for a schedule that starts late.
pub const WEEKLY_MAX_AGE_MS: f64 = (7.0 * 24.0 + 6.0) * 3600.0 * 1000.0;

/// Whether the red jobs of `run` can be filed as fix items by its id (`ci fix-items --nightly --run <id>`): a night, weekly-apps.yml, and a
/// scheduled run of debrief.yml (its other runs are a push's, a tag's or a person's, which have their own readers).
pub fn files_fix_items(run: &RunInfo) -> bool {
    is_a_night(run.workflow()) || run.workflow() == WEEKLY_APPS || (WEEKLIES.contains(&run.workflow()) && run.event == "schedule")
}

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

/// A finished scheduled run that measured something: a nightly on main, or a weekly run of the inactive apps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nightly {
    /// Its workflow file: [`NIGHTLY`], or one of [`WEEKLIES`].
    pub workflow: String,
    /// The run.
    pub run: u64,
    /// The commit it tested.
    pub sha: String,
    /// Its red jobs; empty when it is green.
    pub red: Vec<RedJob>,
}

impl Nightly {
    /// What the run is called in a line: `nightly run 11599`, `weekly run 11700`.
    pub fn name(&self) -> String {
        format!("{} run {}", if is_a_night(&self.workflow) { "nightly" } else { "weekly" }, self.run)
    }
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

/// What is recorded for one red job (`./dev ci nightly-ack`): the fix's commit, and the branch it was on when that is known. A fix
/// that already landed has no branch any more, so the commit is what the hold checks against main (user decision 359, amended).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ack {
    /// The branch the fix was recorded from; `None` when only a commit was given.
    pub branch: Option<String>,
    /// The fix's commit; `None` only in a record made before commits were kept (the branch is then all there is).
    pub commit: Option<String>,
}

impl Ack {
    /// A record of a branch alone.
    pub fn branch(b: &str) -> Ack {
        Ack {
            branch: Some(b.to_string()),
            commit: None,
        }
    }

    /// What the fix is called in a line: its branch, else its commit.
    fn label(&self) -> String {
        self.branch
            .clone()
            .or_else(|| self.commit.as_deref().map(|c| short(c).to_string()))
            .unwrap_or_default()
    }
}

/// The hold of `latest` (the newest finished scheduled nightly, or why it cannot be read). `has_rule(sha)` says whether the nightly's
/// commit carries this rule ([`RULE_FILE`]); `acks` are the fixes recorded for the nightly's run, by job, and `landed(commit)` says whether
/// a fix's commit is on main.
pub fn judge(
    latest: Result<Option<Nightly>, String>,
    has_rule: &mut dyn FnMut(&str) -> Result<bool, String>,
    acks: &mut dyn FnMut(u64) -> Result<BTreeMap<String, Ack>, String>,
    landed: &mut dyn FnMut(&str) -> Result<bool, String>,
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
        // A fix whose commit is on main is fixed; any other is pending, named by its branch (else its commit). A checkout that cannot
        // say is pending with the reason, never fixed (ER-33). Pending lifts the hold, as a recorded fix branch always did.
        let named: Vec<String> = n
            .red
            .iter()
            .map(|j| {
                let a = &acked[&j.job];
                let state = match a.commit.as_deref().map(|c| (c, landed(c))) {
                    Some((c, Ok(true))) => format!("fixed ({} is on main)", short(c)),
                    Some((_, Err(why))) => format!("fix pending: {} (whether it is on main cannot be read: {why})", a.label()),
                    _ => format!("fix pending: {}", a.label()),
                };
                format!("{} -> {state}", j.job)
            })
            .collect();
        return Hold::Clear(format!(
            "nightly run {} ({}) is red, and every red job has a fix: {}",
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
                "the newest scheduled nightly, run {run} ({}), is red and {} red job(s) have no fix recorded: {}. Next: file them (`./dev ci fix-items --nightly`), then for each its fix: `./dev ci nightly-ack \"<job>\" --fix-branch <branch>` (a pushed branch), or `--commit <sha>` for a fix that already landed and whose branch is gone, or wait for a green nightly",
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
                || !is_a_night(r.workflow())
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
            return Ok(Some(of_run(client, &r, &failed_jobs(&jobs))?));
        }
        if n < 50 {
            break;
        }
    }
    Ok(None)
}

/// The finished run `info` with its failed jobs (`failed`, as [`super::dispatch_guards::failed_jobs`] names them) and their first
/// errors. A green run reads no log; a red one reads at most [`super::rule54::MAX_LOGS`] logs, and a job past them says so.
fn of_run(client: &mut Client, info: &RunInfo, failed: &[String]) -> Result<Nightly, String> {
    let of = |red| Nightly {
        workflow: info.workflow().to_string(),
        run: info.id,
        sha: info.head_sha.clone(),
        red,
    };
    if failed.is_empty() {
        return Ok(of(Vec::new()));
    }
    let read = super::rule54::read_run(client, info.id)?;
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
    Ok(of(red))
}

/// The nightly or weekly run `run` as [`latest`] reads it, for `./dev ci fix-items --nightly --run <id>` and `nightly-ack --run <id>`.
pub fn read(client: &mut Client, run: u64) -> Result<Nightly, String> {
    let info = client.run(run)?.ok_or_else(|| format!("the server has no run {run}"))?;
    if !files_fix_items(&info) {
        return Err(format!(
            "run {run} is a {} run of {}, not of {NIGHTLY} or {WEEKLY_APPS}, nor a scheduled one of debrief.yml",
            info.event,
            info.workflow()
        ));
    }
    read_measured(client, &info)
}

/// The run `info` with its red jobs. One that has not finished, or that measured nothing (its gate gave way to a landing), is an error: it
/// says nothing about the tests, so it is never green (ER-33).
fn read_measured(client: &mut Client, info: &RunInfo) -> Result<Nightly, String> {
    use super::dispatch_guards::{failed_jobs, measured};
    let run = info.id;
    if !info.finished() {
        return Err(format!("run {run} has not finished"));
    }
    let jobs = client.timed_jobs(run)?.ok_or_else(|| format!("run {run} has no job list"))?;
    if !measured(&jobs) {
        return Err(format!(
            "run {run} of {} ran no test job (its gate gave way to a landing, or it was cancelled), so nothing was tested",
            info.workflow()
        ));
    }
    of_run(client, info, &failed_jobs(&jobs))
}

/// This week's run of each of [`WEEKLIES`], for `./dev ci fix-items --weekly`: the newest scheduled run of the workflow on main at `now_ms`,
/// or why it says nothing (none, older than [`WEEKLY_MAX_AGE_MS`], or [`read_measured`]'s reasons). An older run never stands in for a week
/// in which nothing ran.
pub fn latest_weekly(client: &mut Client, now_ms: f64) -> Vec<(&'static str, Result<Nightly, String>)> {
    use super::dispatch_guards::{PAGES, on_branch};
    let mut newest: BTreeMap<&str, RunInfo> = BTreeMap::new();
    let mut unread = None;
    for page in 1..=PAGES {
        let p = match client.runs_page_where(page, "event=schedule&branch=main") {
            Ok(p) => p,
            Err(e) => {
                unread = Some(format!("the scheduled runs on main cannot be read: {e}"));
                break;
            }
        };
        let n = p.runs.len();
        for r in p.runs.into_iter().filter(|r| r.event == "schedule" && on_branch(r, "main")) {
            if let Some(w) = WEEKLIES.iter().find(|w| **w == r.workflow()) {
                newest.entry(w).or_insert(r);
            }
        }
        if n < 50 || newest.len() == WEEKLIES.len() {
            break;
        }
    }
    WEEKLIES
        .iter()
        .map(|w| {
            let Some(r) = newest.get(w) else {
                let none = || format!("no scheduled run of {w} on main among the newest runs");
                return (*w, Err(unread.clone().unwrap_or_else(none)));
            };
            let age = super::time::ts(&r.created_at).map(|c| now_ms - c);
            if age.is_none_or(|a| a > WEEKLY_MAX_AGE_MS) {
                return (
                    *w,
                    Err(format!(
                        "the newest scheduled run of {w} on main, run {} of {}, is not this week's: the schedule did not start",
                        r.id, r.created_at
                    )),
                );
            }
            (*w, read_measured(client, r))
        })
        .collect()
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

/// The fixes recorded for nightly `run`, by job. No file: none. A job's entry is `{"branch": ..., "commit": ...}` (either may be missing,
/// not both); a bare string is a record from before commits were kept: a branch alone.
pub fn read_acks(state: &Path, run: u64) -> Result<BTreeMap<String, Ack>, String> {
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
    let name = |x: &Value| x.as_str().map(str::trim).filter(|x| !x.is_empty()).map(str::to_string);
    jobs.iter()
        .map(|(job, e)| {
            let ack = match e {
                Value::String(_) => Ack {
                    branch: name(e),
                    commit: None,
                },
                _ => Ack {
                    branch: name(&e["branch"]),
                    commit: name(&e["commit"]),
                },
            };
            if ack.branch.is_none() && ack.commit.is_none() {
                return Err(format!("{}: the fix of {job:?} names neither a branch nor a commit", p.display()));
            }
            Ok((job.clone(), ack))
        })
        .collect()
}

/// What `./dev ci nightly-ack` records from its arguments, read in the checkout at `root`: the fix's commit and branch. A branch alone is
/// resolved to the commit its pushed copy (`refs/remotes/origin/<branch>`) names now; a commit (`--commit`) is checked to exist, so a fix
/// that landed and whose branch was deleted can still be recorded. Neither, a branch with no pushed copy and an unknown commit are errors
/// that say what to do.
pub fn resolve_ack(root: &Path, branch: Option<&str>, commit: Option<&str>) -> Result<Ack, String> {
    let git = crate::git::Git::new(root);
    let rev = |what: &str| {
        git.text(&["rev-parse", "--verify", "--quiet", what])
            .map(|t| t.trim().to_string())
            .ok()
            .filter(|t| !t.is_empty())
    };
    let branch = branch.map(str::trim).filter(|b| !b.is_empty());
    let commit = commit.map(str::trim).filter(|c| !c.is_empty());
    let resolved = match (commit, branch) {
        (Some(c), _) => rev(&format!("{c}^{{commit}}")).ok_or_else(|| {
            format!("the commit {c} is not in this checkout: run `git fetch origin`, or give the full commit id of the fix")
        })?,
        (None, Some(b)) => rev(&format!("refs/remotes/origin/{b}^{{commit}}")).ok_or_else(|| {
            format!(
                "the fix branch {b} has no pushed copy (refs/remotes/origin/{b} is missing): push it and run `git fetch origin`, or, when the fix has landed and its branch is gone, give its commit with --commit <sha>"
            )
        })?,
        (None, None) => return Err("name the fix: --fix-branch <branch> (pushed) or --commit <sha> (a fix that landed)".to_string()),
    };
    Ok(Ack {
        branch: branch.map(str::to_string),
        commit: Some(resolved),
    })
}

/// Whether the fix commit `commit` is on main (`origin/main`) in the checkout at `root`: a fix that landed. An error when the checkout
/// cannot say (a commit it does not have, no `origin/main`).
pub fn landed_on_main(root: &Path, commit: &str) -> Result<bool, String> {
    crate::git::Git::new(root).is_ancestor(commit, "origin/main")
}

/// Records `ack` as the fix of red job `job` of nightly `nightly` (merged with what is recorded; a job's later record replaces its
/// earlier one). Refuses a job that is not red in that run.
pub fn record_ack(state: &Path, nightly: &Nightly, job: &str, ack: &Ack) -> Result<(), String> {
    if !nightly.red.iter().any(|j| j.job == job) {
        let red: Vec<&str> = nightly.red.iter().map(|j| j.job.as_str()).collect();
        return Err(format!(
            "{job:?} is not a red job of nightly run {} (red: {})",
            nightly.run,
            if red.is_empty() { "none".to_string() } else { red.join(", ") }
        ));
    }
    let mut acks = read_acks(state, nightly.run)?;
    acks.insert(job.to_string(), ack.clone());
    let jobs: BTreeMap<&String, Value> = acks
        .iter()
        .map(|(j, a)| (j, json!({"branch": a.branch, "commit": a.commit})))
        .collect();
    let p = ack_path(state, nightly.run);
    let value = json!({ "run": nightly.run, "jobs": jobs });
    paddock_env::write_atomic(&p, value.to_string().as_bytes(), false).map_err(|e| format!("{}: {e}", p.display()))
}

// ---- the fix items ----

/// The lessons bullet for the red jobs of the run `n`: one fix item per job, with its first error.
pub fn lessons_entry(n: &Nightly) -> String {
    let mut out = format!(
        "- **From the scheduled {} ({}), red; {}:**\n",
        n.name(),
        n.sha.get(..9).unwrap_or(&n.sha),
        if is_a_night(&n.workflow) {
            "each job holds the next train's landing until it has a fix branch (`./dev ci nightly-ack`) or a later nightly is green"
        } else {
            "each job is a fix item of its inactive app and holds no landing"
        }
    );
    for j in &n.red {
        out.push_str(&format!("  `{}` ({}): {}.\n", j.job, n.name(), j.error));
    }
    out.push_str("  Next: a failing reproduction for each first.\n");
    out
}

/// The lessons text with the run's fix items added at the end, `None` when it is green or its items are in it already.
pub fn add_to_lessons(text: &str, n: &Nightly) -> Option<String> {
    if n.red.is_empty() || n.red.iter().all(|j| text.contains(&format!("`{}` ({}):", j.job, n.name()))) {
        return None;
    }
    Some(crate::registers::append_entry(text, &lessons_entry(n)))
}

#[cfg(test)]
mod tests;
