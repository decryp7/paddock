// ci-runs-reader: the latest scheduled nightly on main and its red jobs, for the landing hold (user decision 359)
//! A red nightly holds landings (user decision 359, its second half). The newest finished scheduled `nightly.yml` run on main that measured
//! something ([`latest`]) is read with its red jobs, each with its first error (the failing step's own line, [`super::rule54::read_run`],
//! the reader rule 54 prints with). `./dev ci landing-held` holds a landing while that nightly is red and a red job has no fix
//! fix recorded for it (`./dev ci nightly-ack <job> --fix-branch <b>`, or `--commit <sha>` for a fix that landed and whose branch was deleted, [`record_ack`]), until a later nightly is green ([`judge`]). A fix is recorded by JOB, not by run (decision 932 of 2026-12-23: a new red run has a new id, and a record by run id held up the very fix it was made for): it covers the job in every later red run until its commit is in the tree the red run tested, which means the fix was tried and the job is still red ([`judge_red`]). The judge and the records are generic over a source name (`nightly`, `installers`): a hold has a name, a red run and a fix. The fix's commit is what is recorded; a job whose commit is on main is counted fixed, any other shows "fix pending: <branch>".
//! `./dev ci fix-items --nightly` files one fix item per red job in the lessons file ([`add_to_lessons`]), and `--weekly` does so for the
//! newest weekly runs of the inactive apps ([`latest_weekly`]), which hold nothing.
//!
//! The acknowledgements live in the repository's state folder, like the rule 54 records: `<state>/<source>-fix/by-job.json`,
//! `{"jobs": {"<job>": {"branch": ..., "commit": ..., "run": <the red run it was recorded against>}}}`. A nightly that cannot be read is not held (ER-33), never a pass; so is
//! a nightly that tested a commit without this rule ([`RULE_FILE`]: no nightly has run since the rule landed). The hold blocks
//! (decision 932 of 2026-12-23): `./dev land` reads it before it dispatches CI, and `landing-held` reads it again.

use super::client::{Client, RunInfo};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The workflow file of the nightly.
pub const NIGHTLY: &str = "nightly.yml";

/// The weekly run of the inactive apps (decision 892 of 2026-12-22): its own workflow, so no reader of a night sees it.
pub const WEEKLY_APPS: &str = "weekly-apps.yml";

/// Whether a run of `workflow` is a night: the one question every reader of "the newest nightly" asks (the red-nightly hold, `ci fix-items --nightly`, `nightly-ack`). The weekly run of the inactive apps is not one, red or green, so it never holds a
/// landing and never makes a night green.
pub fn is_a_night(workflow: &str) -> bool {
    workflow == NIGHTLY
}

/// Debrief's daily run of what no landing tests (roadmap 2043). While the app waits it does its work on Sundays only and ends at once on the
/// other days, so its newest run alone says nothing of the week ([`latest_weekly`]).
pub const DEBRIEF_DAILY: &str = "debrief.yml";

/// The workflows whose scheduled runs on main tell what this week found beside the nights: the weekly run of the inactive apps, and
/// [`DEBRIEF_DAILY`].
pub const WEEKLIES: [&str; 2] = [WEEKLY_APPS, DEBRIEF_DAILY];

/// The oldest the newest weekly run may be and still speak for this week: seven days, and six hours for a schedule that starts late.
pub const WEEKLY_MAX_AGE_MS: f64 = (7.0 * 24.0 + 6.0) * 3600.0 * 1000.0;

/// Whether the red jobs of `run` can be filed as fix items by its id (`ci fix-items --nightly --run <id>`): a night, weekly-apps.yml, the run on
/// real Windows after a landing, and a scheduled run of debrief.yml (its other runs are a push's, a tag's or a person's, which have their own readers).
pub fn files_fix_items(run: &RunInfo) -> bool {
    is_a_night(run.workflow())
        || [WEEKLY_APPS, super::after_landing::WORKFLOW].contains(&run.workflow())
        || (WEEKLIES.contains(&run.workflow()) && run.event == "schedule")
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

impl RedJob {
    /// The job's name as the run knows it, without the words behind one that was cancelled ([`super::dispatch_guards::failed_jobs`]) or never ran.
    pub(super) fn name(&self) -> &str {
        let without = |words| self.job.strip_suffix(words);
        without(super::dispatch_guards::CANCELLED)
            .or_else(|| without(NEVER_RAN))
            .unwrap_or(&self.job)
    }

    /// Whether the job was cancelled or never ran. Nothing failed in it, so there is nothing to repair.
    pub(super) fn did_not_fail(&self) -> bool {
        self.name() != self.job
    }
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
    /// Its red jobs.
    pub red: Vec<RedJob>,
    /// What it was meant to test and did not, each with why (`dyno: ...`): not measured, so the run is not green even with no red job (ER-33).
    pub not_tested: Vec<String>,
    /// When the run was created, milliseconds since the epoch (`None`: not given).
    pub created_ms: Option<u64>,
    /// The red jobs of each app, sorted out for the landing hold only ([`latest_for_hold`]): they hold the branches that change that app
    /// (decision 2159 of 2027-01-02), and nobody else.
    pub app_red: BTreeMap<String, Vec<RedJob>>,
}

/// Why the newest night could not be read, and which run it was when that is known: a record made with `nightly-ack --unmeasured` for
/// exactly that run lets the landing go (decision 932 of 2026-12-23: an unreadable night must never stop every landing with no way out).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    /// The run that could not be judged; `None` when not even the list of runs could be read.
    pub run: Option<u64>,
    /// Why.
    pub why: String,
}

impl Unread {
    /// A failure with no run to name (the server, the token, the list).
    pub fn of(why: impl Into<String>) -> Unread {
        Unread {
            run: None,
            why: why.into(),
        }
    }
}

/// How long a recorded fix covers a red job: the red run it was recorded against and the next night (a night is 24 hours apart, 36 leaves
/// a late one room). After that the job holds again until it is recorded again (decision 932 of 2026-12-23: a record never hides a red job
/// for good).
pub const COVER_MS: u64 = 36 * 3600 * 1000;

impl Nightly {
    /// What the run is called in a line: `nightly run 11599`, `weekly run 11700`.
    pub fn name(&self) -> String {
        let kind = match self.workflow.as_str() {
            w if is_a_night(w) => "nightly",
            super::after_landing::WORKFLOW => "Windows",
            _ => "weekly",
        };
        format!("{kind} run {}", self.run)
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
    /// The red run the record was made against; `None` in a record that names none (it covers nothing: it must be recorded again).
    pub run: Option<u64>,
    /// When that run was created, milliseconds since the epoch.
    pub run_ms: Option<u64>,
}

impl Ack {
    /// A record of a branch alone.
    pub fn branch(b: &str) -> Ack {
        Ack {
            branch: Some(b.to_string()),
            ..Ack::default()
        }
    }

    /// Whether the record still covers the red run `run`, created at `ran_ms`: the run it was made against, or one created within
    /// [`COVER_MS`] after it.
    fn covers(&self, run: u64, ran_ms: Option<u64>) -> bool {
        self.run == Some(run) || matches!((self.run_ms, ran_ms), (Some(a), Some(r)) if r >= a && r - a <= COVER_MS)
    }

    /// What the fix is called in a line: its branch, else its commit.
    fn label(&self) -> String {
        self.branch
            .clone()
            .or_else(|| self.commit.as_deref().map(|c| short(c).to_string()))
            .unwrap_or_default()
    }
}

/// The hold of the red jobs `red` of the finished run `run` of a source (its name is only for words), which tested the commit `sha`. A red
/// job is covered while a fix is recorded for it (`acks`, by job) and its commit is not yet in the tree the run tested (`in_tree(commit,
/// sha)`): the fix is on its way. When the fix is in that tree and the job is still red, the record is spent and the job is open again, so
/// a fix that did not work holds the landing, and a new red run needs no new record to let its own fix land. Never a pass when `in_tree`
/// cannot say (ER-33). The one judge of every source; [`judge`] is the nightly's.
pub fn judge_red(
    source: &str,
    run: u64,
    sha: &str,
    ran_ms: Option<u64>,
    red: &[RedJob],
    acks: &BTreeMap<String, Ack>,
    in_tree: &mut dyn FnMut(&str, &str) -> Result<bool, String>,
) -> Hold {
    let mut open: Vec<RedJob> = Vec::new();
    let mut named: Vec<String> = Vec::new();
    for j in red {
        let Some(a) = acks.get(&j.job) else {
            open.push(j.clone());
            continue;
        };
        if !a.covers(run, ran_ms) {
            open.push(RedJob {
                job: j.job.clone(),
                error: format!(
                    "{}; the fix {} was recorded for run {} and covers that run and the next night only: record it again if it is still on its way",
                    j.error,
                    a.label(),
                    a.run.map_or("none".to_string(), |r| r.to_string())
                ),
            });
            continue;
        }
        match a.commit.as_deref().map(|c| (c, in_tree(c, sha))) {
            Some((_, Ok(true))) => open.push(RedJob {
                job: j.job.clone(),
                error: format!(
                    "{}; the recorded fix {} is in the tree this run tested and the job is still red",
                    j.error,
                    a.label()
                ),
            }),
            Some((c, Err(why))) => {
                return Hold::NotMeasured(format!(
                    "whether the fix {} of {:?} is in the tree of {source} run {run} cannot be read ({why})",
                    short(c),
                    j.job
                ));
            }
            _ => named.push(format!("{} -> fix pending: {}", j.job, a.label())),
        }
    }
    if open.is_empty() {
        return Hold::Clear(format!(
            "{source} run {run} ({}) is red, and every red job has a fix on its way: {}",
            short(sha),
            named.join("; ")
        ));
    }
    Hold::Held {
        run,
        sha: sha.to_string(),
        jobs: open,
    }
}

/// The nightly's hold: `latest` is the newest finished scheduled nightly (or why it cannot be read). `has_rule(sha)` says whether the
/// nightly's commit carries this rule ([`RULE_FILE`]); `acks` are the fixes recorded for `nightly`, by job ([`read_acks`]); `accepted` is
/// the one run recorded with `nightly-ack --unmeasured` ([`read_unmeasured`]): a night that cannot be judged does not hold the landing
/// when that run is the one, for that run only.
///
/// A red job of the foundation holds every landing. One of an app holds only a branch that changes that app (decision 2159 of 2027-01-02):
/// `changed` says which apps it changes ([`apps_changed`]), and is asked only when an app is red. A failed job asks for its
/// fix. In one that was cancelled or never ran there is nothing to repair: once every failed job has its fix, the night doesn't know, and the way out is that of a night
/// that can't be judged.
pub fn judge(
    latest: Result<Option<Nightly>, Unread>,
    changed: &mut dyn FnMut() -> Result<BTreeSet<String>, String>,
    has_rule: &mut dyn FnMut(&str) -> Result<bool, String>,
    acks: &mut dyn FnMut() -> Result<BTreeMap<String, Ack>, String>,
    in_tree: &mut dyn FnMut(&str, &str) -> Result<bool, String>,
    accepted: &mut dyn FnMut() -> Result<Option<(u64, String)>, String>,
) -> Hold {
    let mut nm = |run: Option<u64>, why: String| -> Hold {
        match (run, accepted()) {
            (Some(id), Ok(Some((a, reason)))) if a == id => Hold::Clear(format!(
                "nightly run {id} cannot be judged ({why}); the landing goes on a recorded reason for that run only: {reason}"
            )),
            (Some(id), recorded) => Hold::NotMeasured(format!(
                "{why}{}. Next: fix what stops it, or record a reason for this run only and the landing goes: `./dev ci nightly-ack --unmeasured \"<why it cannot be judged>\" --run {id}`",
                recorded.err().map_or_else(String::new, |e| format!(
                    " (and whether a reason is recorded for it is not known: {e})"
                ))
            )),
            (None, _) => Hold::NotMeasured(format!(
                "{why}. Next: the runs of the server must be readable (GITEA_TOKEN, the network); no run is known to record a reason for"
            )),
        }
    };
    let n = match latest {
        Err(u) => return nm(u.run, format!("the nightly runs on main cannot be read ({})", u.why)),
        Ok(None) => {
            return nm(
                None,
                format!("no finished scheduled {NIGHTLY} run on main that measured something among the newest runs"),
            );
        }
        Ok(Some(n)) => n,
    };
    match has_rule(&n.sha) {
        Err(why) => {
            return nm(
                Some(n.run),
                format!(
                    "whether nightly run {} ({}) ran with this rule cannot be read ({why})",
                    n.run,
                    short(&n.sha)
                ),
            );
        }
        Ok(false) => {
            return nm(
                Some(n.run),
                format!(
                    "no nightly has run since the rule landed: the newest, run {} ({}), tested a commit without {RULE_FILE}",
                    n.run,
                    short(&n.sha)
                ),
            );
        }
        Ok(true) => {}
    }
    if n.red.is_empty() && n.app_red.is_empty() {
        return Hold::Clear(format!("the newest scheduled nightly, run {} ({}), is green", n.run, short(&n.sha)));
    }
    let changed = if n.app_red.is_empty() { Ok(BTreeSet::new()) } else { changed() };
    // Where the changed apps can't be read, the foundation's jobs are still judged: they hold whatever the branch changes.
    let (mine, others): (Vec<_>, Vec<_>) = n
        .app_red
        .iter()
        .partition(|(app, _)| changed.as_ref().is_ok_and(|changed| changed.contains(*app)));
    let red: Vec<RedJob> = n.red.iter().chain(mine.into_iter().flat_map(|(_, jobs)| jobs)).cloned().collect();
    let of_apps = others
        .iter()
        .map(|(app, jobs)| {
            let jobs: Vec<&str> = jobs.iter().map(|j| j.job.as_str()).collect();
            format!("{app} ({})", jobs.join("; "))
        })
        .collect::<Vec<_>>()
        .join(", ");
    let hold = if red.is_empty() {
        Hold::Clear(format!(
            "the newest scheduled nightly, run {} ({}), is red only in app jobs",
            n.run,
            short(&n.sha)
        ))
    } else {
        let (unended, failed): (Vec<RedJob>, Vec<RedJob>) = red.into_iter().partition(RedJob::did_not_fail);
        let of_failed = (!failed.is_empty()).then(|| match acks() {
            Ok(acks) => judge_red("nightly", n.run, &n.sha, n.created_ms, &failed, &acks, in_tree),
            Err(why) => Hold::NotMeasured(format!("the fixes recorded for red nightly jobs cannot be read ({why})")),
        });
        match of_failed {
            Some(hold) if unended.is_empty() || !matches!(hold, Hold::Clear(_)) => hold,
            _ => {
                let jobs: Vec<&str> = unended.iter().map(|j| j.job.as_str()).collect();
                Hold::NotMeasured(format!("nightly run {} did not finish: {}", n.run, jobs.join("; ")))
            }
        }
    };
    match (hold, changed) {
        (hold @ Hold::Held { .. }, _) => hold,
        // What is missing here is not in the night, so a reason recorded for the night says nothing about it.
        (_, Err(why)) => Hold::NotMeasured(format!(
            "nightly run {} is red in {of_apps}, and whether this branch changes that is not known ({why})",
            n.run
        )),
        (Hold::NotMeasured(why), Ok(_)) => nm(Some(n.run), why),
        (Hold::Clear(seen), Ok(_)) if !of_apps.is_empty() => Hold::Clear(format!(
            "{seen}; red in {of_apps}, which holds only a branch that changes files of it, and this one changes none"
        )),
        (hold, Ok(_)) => hold,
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

/// The scheduled nightly that speaks for main ([`super::dispatch_guards::newest_night`], the one search the hold uses), with
/// each red job's first error. `Ok(None)`: none among the newest runs.
pub fn latest(client: &mut Client) -> Result<Option<Nightly>, String> {
    match super::dispatch_guards::newest_night(client, true).map_err(|u| u.why)? {
        Some((r, jobs)) => {
            let failed = super::dispatch_guards::failed_jobs(&jobs);
            let expected = if failed.is_empty() {
                Default::default() // all that it planned ran, else it is not read
            } else {
                super::verdict::run_expected(client, &jobs)
            };
            let never = never_ran(&expected, &jobs).into_iter().take(0).map(|j| j.job).collect();
            Ok(Some(of_run(client, &r, &failed, never)?))
        }
        None => Ok(None),
    }
}

/// How old the newest night may be before it says nothing about main: two nights (48 h) and four hours of slack. The nightly is created at
/// 05:30 local but a run starts up to 82 minutes late and once started 156 minutes late (measured from the runs of November and December),
/// so 48 h would call a night that is merely late stale. Older, the nightly has stopped running or its runs are not found, and a hold that
/// reads it would judge a stale picture (ER-33).
pub const MAX_AGE_MS: u64 = 52 * 3600 * 1000;

/// The two ends of a branch: main, and the commit that is to land.
#[derive(Debug, Clone, Copy)]
pub struct Change<'a> {
    /// Main, as a commit or a ref.
    pub main: &'a str,
    /// The commit that is to land.
    pub head: &'a str,
}

/// The apps of which `change` changes a file since it left main, texts aside, read in the checkout at `root`. What main changed since then is not
/// its change.
pub fn apps_changed(root: &Path, change: &Change<'_>) -> Result<BTreeSet<String>, String> {
    let git = crate::git::Git::new(root);
    let Change { main, head } = change;
    let base = git
        .merge_base(main, head)?
        .ok_or_else(|| format!("{} has no commit in common with {main}", short(head)))?;
    Ok(crate::active_apps::apps_of(&git.changed_paths(&base, head)?))
}

/// [`latest`] for the landing hold, with an app's red jobs apart from the foundation's in [`Nightly::app_red`] ([`judge`]): `apps` is every app, and
/// [`crate::active_apps::app_of_job`] says whose a job is. No list of active apps is read: the night tests only those. The newest night
/// older than [`MAX_AGE_MS`] against `now_ms` is unread. Any failure carries the run it was reading.
pub fn latest_for_hold(client: &mut Client, apps: &BTreeSet<String>, now_ms: u64) -> Result<Option<Nightly>, Unread> {
    let Some((r, jobs)) = super::dispatch_guards::newest_night(client, true)? else {
        return Ok(None);
    };
    let at = |why: String| Unread { run: Some(r.id), why };
    let mut n = of_run(client, &r, &super::dispatch_guards::failed_jobs(&jobs), Vec::new()).map_err(at)?;
    // The age is judged AFTER the red list: an old night still names its open red jobs, and `--unmeasured` can never wave those through.
    let too_old = match n.created_ms {
        None => Some(format!("run {} has no creation time, so its age cannot be judged", r.id)),
        Some(ms) if now_ms.saturating_sub(ms) > MAX_AGE_MS => Some(format!(
            "the newest scheduled nightly, run {}, is {} hours old (more than {} h): it says nothing about main now",
            r.id,
            now_ms.saturating_sub(ms) / 3_600_000,
            MAX_AGE_MS / 3_600_000
        )),
        Some(_) => None,
    };
    if n.red.is_empty() {
        return too_old.map_or(Ok(Some(n)), |why| Err(at(why)));
    }
    let expected = super::verdict::run_expected(client, &jobs);
    let never = never_ran(&expected, &jobs);
    for job in std::mem::take(&mut n.red).into_iter().chain(never.into_iter().take(0)) {
        match crate::active_apps::app_of_job(r.workflow(), job.name(), apps, &expected) {
            Some(app) => n.app_red.entry(app).or_default().push(job),
            None => n.red.push(job),
        }
    }
    match too_old {
        Some(why) if n.red.is_empty() => Err(at(why)),
        _ => Ok(Some(n)),
    }
}

/// Behind the name of a job that the night planned and that never ran.
const NEVER_RAN: &str = " (never ran: not measured)";

/// The jobs that the plan expected (`expected`) and that neither ended nor were cancelled, or that the run doesn't list at all. A failed job
/// beside them must not hide them: nobody else says that nothing was tested there.
fn never_ran(expected: &crate::run_scope::ExpectedMap, jobs: &[super::client::TimedJob]) -> Vec<RedJob> {
    use crate::job_outcome::JobOutcome::{Cancelled, Failed, Passed};
    let told = |name: &str| {
        jobs.iter()
            .any(|j| crate::run_scope::strip_caller(&j.name) == name && matches!(j.outcome, Passed | Failed | Cancelled))
    };
    expected
        .keys()
        .filter(|name| !told(name))
        .map(|name| RedJob {
            job: format!("{name}{NEVER_RAN}"),
            error: "never ran: not measured".into(),
        })
        .collect()
}

/// The finished run `info` with its failed jobs (`failed`, as [`super::dispatch_guards::failed_jobs`] names them) and their first
/// errors, and what it did not test. A run with none reads no log; a red one reads at most [`super::rule54::MAX_LOGS`] logs, and a job past them says so.
fn of_run(client: &mut Client, info: &RunInfo, failed: &[String], not_tested: Vec<String>) -> Result<Nightly, String> {
    let of = |red| Nightly {
        workflow: info.workflow().to_string(),
        run: info.id,
        sha: info.head_sha.clone(),
        red,
        not_tested,
        created_ms: super::time::ts(&info.created_at).map(|m| m as u64),
        app_red: BTreeMap::new(),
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
                    if name.ends_with(super::dispatch_guards::CANCELLED) {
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
            "run {run} is a {} run of {}, not of {NIGHTLY}, {WEEKLY_APPS} or {}, nor a scheduled one of debrief.yml",
            info.event,
            info.workflow(),
            super::after_landing::WORKFLOW
        ));
    }
    read_measured(client, &info).map_err(NotRead::text)
}

/// The finished run `info`, or `None` when it is known to have tested nothing. What can't be read is an error.
pub(super) fn read_unless_nothing(client: &mut Client, info: &RunInfo) -> Result<Option<Nightly>, String> {
    match read_measured(client, info) {
        Ok(read) => Ok(Some(read)),
        Err(NotRead::TestedNothing(_)) => Ok(None),
        Err(NotRead::Unknown(why)) => Err(why),
    }
}

/// Why a run says nothing about the tests. The two are kept apart by kind: a reader may go back over a run that tested nothing, never over one
/// of which nobody knows what it found.
#[derive(Debug)]
enum NotRead {
    /// The run is known to have tested nothing.
    TestedNothing(String),
    /// It has not finished, or what it tested cannot be read.
    Unknown(String),
}

impl NotRead {
    fn text(self) -> String {
        match self {
            NotRead::TestedNothing(why) | NotRead::Unknown(why) => why,
        }
    }
}

impl From<String> for NotRead {
    fn from(why: String) -> NotRead {
        NotRead::Unknown(why)
    }
}

/// The run `info` with its red jobs and what it did not test ([`super::tested`]). One that has not finished, that tested nothing, or whose
/// record cannot be read is an error: it says nothing about the tests, so it is never green (ER-33).
fn read_measured(client: &mut Client, info: &RunInfo) -> Result<Nightly, NotRead> {
    use super::tested::{Tested, of_run as tested};
    let run = info.id;
    if !info.finished() {
        return Err(format!("run {run} has not finished").into());
    }
    let jobs = client.all_jobs(run)?.ok_or_else(|| format!("run {run} has no job list"))?;
    let not_tested = match tested(client, info, &jobs)
        .map_err(|e| format!("what run {run} of {} tested is not measured: {e}", info.workflow()))?
    {
        Tested::Read(gaps) => gaps,
        Tested::Nothing => {
            return Err(NotRead::TestedNothing(format!(
                "run {run} of {} ran no test job (a landing was in CI, main had not changed since the last green run, its app waits and it was not Sunday, or it was cancelled), so nothing was tested",
                info.workflow()
            )));
        }
    };
    Ok(of_run(client, info, &super::dispatch_guards::failed_jobs(&jobs), not_tested)?)
}

/// This week's run of each of [`WEEKLIES`], for `./dev ci fix-items --weekly`: the scheduled run of the workflow on main that speaks for the week
/// at `now_ms`, or why none does. For `weekly-apps.yml` that is its newest run and no other. For [`DEBRIEF_DAILY`] the reader goes back over runs
/// that are known to have tested nothing, at most to the newest Sunday's run, and stops there whatever that one says. A run that cannot be read,
/// and one older than [`WEEKLY_MAX_AGE_MS`], end the search: an older week never stands in for this one.
pub fn latest_weekly(client: &mut Client, now_ms: f64) -> Vec<(&'static str, Result<Nightly, String>)> {
    use super::dispatch_guards::{PAGES, on_branch};
    // The runs to ask, newest first, up to the last one that may speak for this week.
    let mut asked: BTreeMap<&str, Vec<RunInfo>> = BTreeMap::new();
    let all_found = |asked: &BTreeMap<&str, Vec<RunInfo>>| {
        WEEKLIES.iter().all(|w| {
            asked
                .get(w)
                .and_then(|runs| runs.last())
                .is_some_and(|r| ends_the_search(r, now_ms))
        })
    };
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
                let runs = asked.entry(w).or_default();
                if !runs.last().is_some_and(|last| ends_the_search(last, now_ms)) {
                    runs.push(r);
                }
            }
        }
        if n < 50 || all_found(&asked) {
            break;
        }
    }
    WEEKLIES
        .iter()
        .map(|w| {
            let runs = asked.get(w).map(Vec::as_slice).unwrap_or_default();
            (*w, this_week(client, w, runs, unread.as_deref(), now_ms))
        })
        .collect()
}

/// Whether the reader of the week looks at no run before `r`: always for `weekly-apps.yml`; for [`DEBRIEF_DAILY`] at a Sunday's run, and at one that is
/// too old or whose time cannot be read.
fn ends_the_search(r: &RunInfo, now_ms: f64) -> bool {
    r.workflow() != DEBRIEF_DAILY || !is_this_week(r, now_ms) || was_sunday(r)
}

/// Whether `r` was created at most [`WEEKLY_MAX_AGE_MS`] before `now_ms`. A time that cannot be read is not this week's.
fn is_this_week(r: &RunInfo, now_ms: f64) -> bool {
    super::time::ts(&r.created_at).is_some_and(|created| now_ms - created <= WEEKLY_MAX_AGE_MS)
}

/// Whether `r` was created on a Sunday in UTC, the day `debrief.yml` itself asks for.
fn was_sunday(r: &RunInfo) -> bool {
    super::time::ts(&r.created_at)
        // conformance: dropped-error — the only error is a year no calendar here has, and that is no day of this week
        .and_then(|ms| jiff::Timestamp::from_millisecond(ms as i64).ok())
        .is_some_and(|t| t.to_zoned(jiff::tz::TimeZone::UTC).weekday() == jiff::civil::Weekday::Sunday)
}

/// What the runs of `workflow` in `runs` (newest first, [`latest_weekly`]) say of this week; `unread` is why the list of runs was cut short.
fn this_week(client: &mut Client, workflow: &str, runs: &[RunInfo], unread: Option<&str>, now_ms: f64) -> Result<Nightly, String> {
    let mut empty: Vec<String> = Vec::new();
    let passed_over = |empty: &[String]| match empty {
        [] => String::new(),
        ids => format!(" (newer runs of it that tested nothing: {})", ids.join(", ")),
    };
    for r in runs {
        if !is_this_week(r, now_ms) {
            return Err(format!(
                "the newest scheduled run of {workflow} on main that could tell, run {} of {}, is not this week's: the schedule did not start{}",
                r.id,
                r.created_at,
                passed_over(&empty)
            ));
        }
        match read_measured(client, r) {
            Err(NotRead::TestedNothing(_)) if !ends_the_search(r, now_ms) => empty.push(r.id.to_string()),
            other => return other.map_err(NotRead::text),
        }
    }
    Err(unread.map_or_else(
        || {
            let what = if empty.is_empty() { "scheduled run" } else { "Sunday's run" };
            format!("no {what} of {workflow} on main among the newest runs{}", passed_over(&empty))
        },
        str::to_string,
    ))
}

/// Whether the commit `sha` of the checkout at `root` carries [`RULE_FILE`]. A commit the checkout does not have is an error (fetch).
pub fn has_rule(root: &Path, sha: &str) -> Result<bool, String> {
    let git = crate::git::Git::new(root);
    git.known_commit(sha)?;
    Ok(git.object_id(&format!("{sha}:{RULE_FILE}"))?.is_some())
}

// ---- the recorded fixes ----

/// `<state>/<source>-fix/by-job.json`: one record per source for the whole repository, keyed by job name.
pub fn ack_path(state: &Path, source: &str) -> PathBuf {
    state.join(format!("{source}-fix")).join("by-job.json")
}

/// The fixes recorded for `source`, by job. No file: none. A job's entry is `{"branch": ..., "commit": ..., "run": ...}` (branch and run may
/// be missing, the commit may not: a fix without one cannot be told from a fix that was tried).
pub fn read_acks(state: &Path, source: &str) -> Result<BTreeMap<String, Ack>, String> {
    let p = ack_path(state, source);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(format!("{}: {e}", p.display())),
    };
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("{} is not JSON ({e})", p.display()))?;
    let jobs = v["jobs"].as_object().ok_or_else(|| format!("{} has no jobs", p.display()))?;
    let name = |x: &Value| x.as_str().map(str::trim).filter(|x| !x.is_empty()).map(str::to_string);
    jobs.iter()
        .map(|(job, e)| {
            let ack = Ack {
                branch: name(&e["branch"]),
                commit: name(&e["commit"]),
                run: e["run"].as_u64(),
                run_ms: e["run_ms"].as_u64(),
            };
            if ack.commit.is_none() {
                return Err(format!("{}: the fix of {job:?} names no commit", p.display()));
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
    let branch = branch.map(str::trim).filter(|b| !b.is_empty());
    let commit = commit.map(str::trim).filter(|c| !c.is_empty());
    let resolved = match (commit, branch) {
        (Some(c), _) => git.commit_id(c)?.ok_or_else(|| {
            format!("the commit {c} is not in this checkout: run `git fetch origin`, or give the full commit id of the fix")
        })?,
        (None, Some(b)) => git.commit_id(&format!("refs/remotes/origin/{b}"))?.ok_or_else(|| {
            format!(
                "the fix branch {b} has no pushed copy (refs/remotes/origin/{b} is missing): push it and run `git fetch origin`, or, when the fix has landed and its branch is gone, give its commit with --commit <sha>"
            )
        })?,
        (None, None) => return Err("name the fix: --fix-branch <branch> (pushed) or --commit <sha> (a fix that landed)".to_string()),
    };
    Ok(Ack {
        branch: branch.map(str::to_string),
        commit: Some(resolved),
        ..Ack::default()
    })
}

/// Whether the fix commit `commit` is in the tree of `sha` (an ancestor of it) in the checkout at `root`. An error when the checkout cannot
/// say (a commit it does not have).
pub fn in_tree(root: &Path, commit: &str, sha: &str) -> Result<bool, String> {
    crate::git::Git::new(root).is_ancestor(commit, sha)?.known()
}

/// Records `ack` as the fix of red job `job` of the red run `nightly` of `source` (merged with what is recorded, whatever run it was made
/// against; a job's later record replaces its earlier one). Refuses a job that is not red in that run, and a cancelled one: [`judge`] asks for
/// no fix of it.
pub fn record_ack(state: &Path, source: &str, nightly: &Nightly, job: &str, ack: &Ack) -> Result<(), String> {
    if !nightly.red.iter().any(|j| j.job == job) {
        let red: Vec<&str> = nightly.red.iter().map(|j| j.job.as_str()).collect();
        return Err(format!(
            "{job:?} is not a red job of {source} run {} (red: {})",
            nightly.run,
            if red.is_empty() { "none".to_string() } else { red.join(", ") }
        ));
    }
    if nightly.red.iter().any(|j| j.job == job && j.did_not_fail()) {
        return Err(format!(
            "{job:?} did not fail, so there is no fix to record. Next: when nothing else holds the landing, record why this night may go without it: `./dev ci nightly-ack --unmeasured \"<why>\" --run {}`",
            nightly.run
        ));
    }
    let mut acks = read_acks(state, source)?;
    acks.insert(
        job.to_string(),
        Ack {
            run: Some(nightly.run),
            run_ms: nightly.created_ms,
            ..ack.clone()
        },
    );
    // Every record keeps its own run: rewriting the file never changes another job's.
    let jobs: BTreeMap<&String, Value> = acks
        .iter()
        .map(|(j, a)| (j, json!({"branch": a.branch, "commit": a.commit, "run": a.run, "run_ms": a.run_ms})))
        .collect();
    let p = ack_path(state, source);
    let value = json!({ "jobs": jobs });
    paddock_env::write_atomic(&p, value.to_string().as_bytes(), false).map_err(|e| format!("{}: {e}", p.display()))
}

/// `<state>/nightly-fix/unmeasured.json`: the one night a person said may go though it could not be judged.
pub fn unmeasured_path(state: &Path) -> PathBuf {
    state.join("nightly-fix").join("unmeasured.json")
}

/// The run recorded with `nightly-ack --unmeasured`, with its reason; `None` when none is recorded.
pub fn read_unmeasured(state: &Path) -> Result<Option<(u64, String)>, String> {
    let p = unmeasured_path(state);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", p.display())),
    };
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("{} is not JSON ({e})", p.display()))?;
    match (v["run"].as_u64(), v["reason"].as_str().map(str::trim).filter(|r| !r.is_empty())) {
        (Some(run), Some(reason)) => Ok(Some((run, reason.to_string()))),
        _ => Err(format!("{} names no run and reason", p.display())),
    }
}

/// Records that run `run` may not hold a landing though it cannot be judged, for `reason`: that run only (a later run is judged again).
/// A reason is required; the previous record, if any, is replaced.
pub fn record_unmeasured(state: &Path, run: u64, reason: &str) -> Result<(), String> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err("a reason is required: why can the run not be judged, and why may the landing go".to_string());
    }
    let p = unmeasured_path(state);
    paddock_env::write_atomic(&p, json!({"run": run, "reason": reason}).to_string().as_bytes(), false)
        .map_err(|e| format!("{}: {e}", p.display()))
}

// ---- the fix items ----

/// The lessons bullet for the red jobs of the run `n`: one fix item per job, with its first error.
pub fn lessons_entry(n: &Nightly) -> String {
    let mut out = format!(
        "- **From the scheduled {} ({}), red; {}:**\n",
        n.name(),
        n.sha.get(..9).unwrap_or(&n.sha),
        if is_a_night(&n.workflow) {
            "each job holds the next landing, an app's job only that app's, until it has a fix branch (`./dev ci nightly-ack`) or a later nightly is green"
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
pub(crate) mod tests;
