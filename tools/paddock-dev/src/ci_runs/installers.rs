// ci-runs-reader: the runs of installers.yml on main, for the installers' base and the landing hold (decision 930 of 2026-12-23)
//! The demo installers are built on main right after a landing (`.gitea/workflows/installers.yml`, decision 930 of 2026-12-23). This module
//! answers every question about that workflow, once (ER-22), over runs, jobs and ancestry given to it; [`read`] is the thin reader that
//! fetches them. The words:
//!
//! - **Counts:** only a run of [`WORKFLOW`] on `refs/heads/main` ([`counts`]). A run of another branch says nothing about main.
//! - **Settled:** a counting run whose job [`SETTLED`] has the conclusion success ([`Run::settled`]). Skipped, missing, cancelled or failed
//!   is not settled; the colour of the run is never read ("green although nothing ran" is the class this rules out).
//! - **Base:** of the settled commits that are ancestors of the head, the one nearest to it ([`base`]); never "the newest run".
//! - **Red:** a finished counting run in which a job other than [`SETTLED`] failed and the infrastructure classifier does not explain the
//!   failure ([`red`]). It counts only while its commit is not contained in the base; of several the nearest to the head counts.
//! - **Owed:** the head is not settled and nothing red counts.
//!
//! [`hold`] is the one function `./dev land` and `landing-held` both ask: may a landing go on.

use super::client::{Client, RunInfo};
use super::nightly_hold::{Ack, RedJob};
use crate::job_outcome::JobOutcome;
use std::collections::BTreeMap;

/// The workflow file that builds the installers on main.
pub const WORKFLOW: &str = "installers.yml";

/// The last job of the workflow: it succeeds only when every planned installer job passed, or when nothing was due.
pub const SETTLED: &str = "settled";

/// The name the fix records of this hold are kept under (`<state>/installers-fix/`).
pub const SOURCE: &str = "installers";

/// One job of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// Its display name.
    pub name: String,
    /// How it ended.
    pub outcome: JobOutcome,
}

/// A run of [`WORKFLOW`] on main, with its jobs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// The run's id.
    pub id: u64,
    /// The commit it built.
    pub sha: String,
    /// Whether it is over.
    pub finished: bool,
    /// Whether the schedule started it (the daily run never yields).
    pub daily: bool,
    /// Its jobs (empty when the server listed none).
    pub jobs: Vec<Job>,
}

impl Run {
    /// Whether the run proves its commit's installers: it is over and the job [`SETTLED`] passed. Nothing else is read.
    pub fn settled(&self) -> bool {
        self.finished && self.jobs.iter().any(|j| j.name == SETTLED && j.outcome == JobOutcome::Passed)
    }

    /// The failed jobs of a finished run, [`SETTLED`] left out (it only restates the others). A cancelled job is not a failure.
    pub fn failed(&self) -> Vec<&Job> {
        if !self.finished {
            return Vec::new();
        }
        self.jobs
            .iter()
            .filter(|j| j.name != SETTLED && j.outcome == JobOutcome::Failed)
            .collect()
    }
}

/// Whether a run of the server counts at all: a run of [`WORKFLOW`] on `refs/heads/main`.
pub fn counts(r: &RunInfo) -> bool {
    r.workflow() == WORKFLOW && r.git_ref() == "refs/heads/main"
}

/// What the repository answers.
pub trait Repo {
    /// Whether `a` is `b` or reachable from it. An error when the checkout cannot say (a commit it does not have).
    fn contains(&mut self, b: &str, a: &str) -> Result<bool, String>;
    /// How many commits `to` has that `from` does not (`from..to`).
    fn between(&mut self, from: &str, to: &str) -> Result<usize, String>;
}

/// What the server says about one failed job: the infrastructure's fault (it does not make a red), or a real failure with its first error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// Infrastructure (a lost runner, an upload timeout...): the job is owed again, not red.
    Infra,
    /// Anything else, including a failure the classifier does not know: red, with the first error.
    Real(String),
}

/// The settled commit nearest to `head`: the settled run whose commit contains every other settled commit that is an ancestor of `head`;
/// of two runs of one commit the newest. `None`: no settled ancestor, so everything is due. An unreadable ancestry is an error.
pub fn base<'a>(runs: &'a [Run], head: &str, repo: &mut dyn Repo) -> Result<Option<&'a Run>, String> {
    let mut best: Option<&Run> = None;
    // per-item: one ancestry question per settled run, each a single `git merge-base` (a bulk reader would not be simpler)
    for r in runs.iter().filter(|r| r.settled()) {
        if !repo.contains(head, &r.sha)? {
            continue;
        }
        best = match best {
            None => Some(r),
            Some(b) if b.sha == r.sha => Some(if r.id > b.id { r } else { b }),
            Some(b) if repo.contains(&r.sha, &b.sha)? => Some(r),
            Some(b) => Some(b),
        };
    }
    Ok(best)
}

/// The red run that counts: a finished run with a real failure whose commit is reachable from `tip` and not contained in the `base`; of
/// several the nearest to `tip` (the one that contains the others, else the newest). `fault` is asked once per failed job of a candidate.
pub fn red(
    runs: &[Run],
    base: Option<&Run>,
    tip: &str,
    repo: &mut dyn Repo,
    fault: &mut dyn FnMut(&Run, &Job) -> Fault,
) -> Result<Option<(u64, String, Vec<RedJob>)>, String> {
    let mut best: Option<(u64, String, Vec<RedJob>)> = None;
    // per-item: one ancestry question per failed run, each a single `git merge-base`
    for r in runs.iter().filter(|r| !r.failed().is_empty()) {
        if !repo.contains(tip, &r.sha)? {
            continue;
        }
        if let Some(b) = base
            && repo.contains(&b.sha, &r.sha)?
        {
            continue;
        }
        let jobs: Vec<RedJob> = r
            .failed()
            .into_iter()
            .filter_map(|j| match fault(r, j) {
                Fault::Infra => None,
                Fault::Real(error) => Some(RedJob {
                    job: j.name.clone(),
                    error,
                }),
            })
            .collect();
        if jobs.is_empty() {
            continue;
        }
        let nearer = match &best {
            None => true,
            Some((id, sha, _)) if *sha == r.sha => r.id > *id,
            Some((_, sha, _)) => repo.contains(&r.sha, sha)?,
        };
        if nearer {
            best = Some((r.id, r.sha.clone(), jobs));
        }
    }
    Ok(best)
}

/// The answer of [`hold`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hold {
    /// The landing may go on; the text says what was seen.
    Clear(String),
    /// An installer is red and the landing is not the recorded fix: it stops, with the reason and the next step.
    Refused(String),
    /// Not measured, never a pass (ER-33): the runs cannot be read, or the daily run left something owed.
    NotHeld(String),
}

/// What [`hold`] reads.
pub struct Facts<'a> {
    /// Whether `origin/main` has [`WORKFLOW`] at all (the change that adds it lands itself).
    pub workflow_on_main: bool,
    /// The counting runs, newest first, or why they cannot be read.
    pub runs: Result<Vec<Run>, String>,
    /// The tip of `origin/main`: base and red are read for it.
    pub tip: &'a str,
    /// The commit that wants to land.
    pub head: &'a str,
    /// The fixes recorded for the red jobs (`./dev ci nightly-ack --installers`), by job.
    pub acks: Result<BTreeMap<String, Ack>, String>,
    /// The server's address of a run, for the text.
    pub run_url: &'a dyn Fn(u64) -> String,
}

/// The next step a refusal names.
const OPEN_BY_HAND: &str = "./dev ci dispatch installers.yml --ref main";

fn short(sha: &str) -> &str {
    sha.get(..10).unwrap_or(sha)
}

/// May a landing go on, as far as the installers are concerned. The first line that applies answers, the rest are not asked:
///
/// - `origin/main` has no `installers.yml`: clear.
/// - The runs cannot be read: not held, no grace time.
/// - A red counts: clear only when every red job has a fix recorded whose commit is in `head` and not in the red run's tree; else refused.
/// - The newest finished daily run built a commit the base does not contain: not held.
/// - Otherwise clear, with the state.
pub fn hold(f: Facts<'_>, repo: &mut dyn Repo, fault: &mut dyn FnMut(&Run, &Job) -> Fault) -> Hold {
    if !f.workflow_on_main {
        return Hold::Clear(format!("origin/main has no {WORKFLOW} yet: nothing to hold"));
    }
    let runs = match &f.runs {
        Ok(r) => r,
        Err(why) => return Hold::NotHeld(format!("the runs of {WORKFLOW} on main cannot be read ({why})")),
    };
    answer(runs, &f, repo, fault).unwrap_or_else(|why| Hold::NotHeld(format!("the installers' state cannot be read ({why})")))
}

fn answer(runs: &[Run], f: &Facts<'_>, repo: &mut dyn Repo, fault: &mut dyn FnMut(&Run, &Job) -> Fault) -> Result<Hold, String> {
    let base = base(runs, f.tip, repo)?;
    if let Some((id, sha, jobs)) = red(runs, base, f.tip, repo, fault)? {
        let acks = f.acks.clone().map_err(|e| format!("the recorded fixes cannot be read: {e}"))?;
        // The one judge of every source (nightly_hold::judge_red): a fix covers its job while its commit is not yet in the tree the red run
        // tested; one that is there and the job still red is spent.
        let judged = super::nightly_hold::judge_red(SOURCE, id, &sha, &jobs, &acks, &mut |commit, tree| repo.contains(tree, commit));
        let open: Vec<RedJob> = match judged {
            super::nightly_hold::Hold::Held { jobs, .. } => jobs,
            super::nightly_hold::Hold::NotMeasured(why) => return Err(why),
            super::nightly_hold::Hold::Clear(_) => {
                // Rule 63: while the line is red only the recorded fix lands, so the landing must hold the fix commit of every red job.
                let mut missing = Vec::new();
                for j in &jobs {
                    let commit = acks.get(&j.job).and_then(|a| a.commit.as_deref()).unwrap_or_default();
                    if !repo.contains(f.head, commit)? {
                        missing.push(RedJob {
                            job: j.job.clone(),
                            error: format!("{}; this landing does not hold its recorded fix {}", j.error, short(commit)),
                        });
                    }
                }
                if missing.is_empty() {
                    return Ok(Hold::Clear(format!(
                        "an installer job is red in run {id} ({}) and this landing brings its recorded fix",
                        short(&sha)
                    )));
                }
                missing
            }
        };
        let since = base.map_or_else(|| "the start".to_string(), |b| short(&b.sha).to_string());
        let landings = base.map_or(Ok(0), |b| repo.between(&b.sha, &sha))?;
        return Ok(Hold::Refused(format!(
            "the installers are red: run {id} ({}), {}, {}; {landings} landing(s) since the last settled commit ({since}). While the line is red only the fix lands (rule 63). Next: fix it and record it with `./dev ci nightly-ack --installers \"<job>\" --fix-branch <branch>` (or `--commit <sha>` for a landed fix or a revert), or open the line by hand with `{OPEN_BY_HAND}` once it is fixed",
            short(&sha),
            (f.run_url)(id),
            open.iter()
                .map(|j| format!("{} ({})", j.job, j.error))
                .collect::<Vec<_>>()
                .join("; ")
        )));
    }
    // The newest finished daily run on main: still owed after it means something went wrong a day long (the mac runner down, faults every time).
    if let Some(d) = runs.iter().find(|r| r.daily && r.finished) {
        let contained = match base {
            Some(b) => repo.contains(&b.sha, &d.sha)?,
            None => false,
        };
        if !contained && !d.settled() {
            return Ok(Hold::NotHeld(format!(
                "the installers are still owed after the daily run {} ({}): it did not settle. Next: `{OPEN_BY_HAND}`",
                d.id,
                short(&d.sha)
            )));
        }
    }
    Ok(Hold::Clear(match base {
        Some(b) if repo.contains(&b.sha, f.tip)? => format!("the installers are built at {}", short(&b.sha)),
        Some(b) => format!(
            "the installers are owed since {}, {} landing(s)",
            short(&b.sha),
            repo.between(&b.sha, f.tip)?
        ),
        None => "the installers are owed: no commit of main has settled them yet".to_string(),
    }))
}

impl Hold {
    /// The one line a landing prints and records.
    pub fn line(&self) -> &str {
        match self {
            Hold::Clear(t) | Hold::Refused(t) | Hold::NotHeld(t) => t,
        }
    }
}

// ---- the thin reader ----

/// How many pages of 50 runs [`read`] looks through at most.
const PAGES: u32 = 2;

/// The counting runs on main, newest first, each with its jobs; a run that is not over has none read. A job list that cannot be read is an
/// error, never an empty list (ER-33).
pub fn read(client: &mut Client) -> Result<Vec<Run>, String> {
    let mut out = Vec::new();
    for page in 1..=PAGES {
        let p = client.runs_page_where(page, "branch=main")?;
        let n = p.runs.len();
        // per-item: one job list per run of this workflow (at most two pages of runs)
        for r in p.runs.into_iter().filter(counts) {
            let jobs = if r.finished() {
                client
                    .timed_jobs(r.id)?
                    .ok_or_else(|| format!("run {} has no job list", r.id))?
                    .into_iter()
                    .filter(|j| !j.is_caller())
                    .map(|j| Job {
                        name: j.name,
                        outcome: j.outcome,
                    })
                    .collect()
            } else {
                Vec::new()
            };
            out.push(Run {
                id: r.id,
                sha: r.head_sha.clone(),
                finished: r.finished(),
                daily: r.event == "schedule",
                jobs,
            });
        }
        if n < 50 {
            break;
        }
    }
    Ok(out)
}

// ---- the real repository ----

/// The repository at `root`, asked through git.
pub struct GitRepo<'a> {
    /// The checkout.
    pub root: &'a std::path::Path,
}

impl Repo for GitRepo<'_> {
    fn contains(&mut self, b: &str, a: &str) -> Result<bool, String> {
        crate::git::Git::new(self.root).is_ancestor(a, b)
    }

    fn between(&mut self, from: &str, to: &str) -> Result<usize, String> {
        let out = crate::git::Git::new(self.root)
            .text(&["rev-list", "--count", &format!("{from}..{to}")])
            .map_err(|e| format!("git rev-list --count {from}..{to} failed: {e}"))?;
        out.trim()
            .parse()
            .map_err(|_| format!("git rev-list --count printed {out:?}, not a number"))
    }
}

/// Whether `origin/main` of the checkout at `root` has [`WORKFLOW`]. A checkout with no `origin/main` has not: nothing to hold, said by the caller.
pub fn workflow_on_main(root: &std::path::Path) -> bool {
    crate::git::Git::new(root)
        .text(&["cat-file", "-e", &format!("origin/main:.gitea/workflows/{WORKFLOW}")])
        .is_ok()
}

/// The fault of a failed job: the server's classification of its log (`ci_runs::rule54::read_run`, the one reader every red is read by), read
/// once per run. A job the read did not cover (past its log budget) or does not name is a real failure with that said: red, never green.
pub struct Faults<'a, 'c> {
    client: &'a mut Client<'c>,
    read: BTreeMap<u64, Result<super::rule54::RunRead, String>>,
}

impl<'a, 'c> Faults<'a, 'c> {
    /// A reader over `client`.
    pub fn new(client: &'a mut Client<'c>) -> Self {
        Faults {
            client,
            read: BTreeMap::new(),
        }
    }

    /// The fault of `job` of `run`.
    pub fn of(&mut self, run: &Run, job: &Job) -> Fault {
        // per-item: one run read (its failed jobs' logs, at most MAX_LOGS) for each red candidate, memoised by run id
        let client = &mut *self.client;
        let read = self.read.entry(run.id).or_insert_with(|| super::rule54::read_run(client, run.id));
        match read {
            Err(why) => Fault::Real(format!("its log could not be read ({why})")),
            Ok(r) => match r.failed.iter().find(|j| j.name == job.name) {
                Some(j) if j.fault.is_infra() => Fault::Infra,
                Some(j) => Fault::Real(j.error.clone()),
                None => Fault::Real("its log was not read".to_string()),
            },
        }
    }
}

/// The hold of a landing of `head` from `server`'s `repo`, read for `origin/main` of the checkout at `root`: the one answer `./dev land` and
/// `landing-held` both ask ([`hold`]). Without a token the runs cannot be read, so it is not held, never clear (ER-33).
pub fn landing_hold(server: &str, repo: &str, root: &std::path::Path, head: &str) -> Hold {
    let state = crate::git::state_dir(root);
    let acks = fixes(&state);
    let tip = "origin/main";
    let url = |id: u64| format!("{server}/{repo}/actions/runs/{id}");
    let workflow_on_main = workflow_on_main(root);
    let mut git = GitRepo { root };
    let token = std::env::var("GITEA_TOKEN").ok().filter(|t| !t.is_empty());
    let mut http = crate::wait::CurlHttp;
    let Some(token) = token else {
        return hold(
            Facts {
                workflow_on_main,
                runs: Err("GITEA_TOKEN is not set".to_string()),
                tip,
                head,
                acks,
                run_url: &url,
            },
            &mut git,
            &mut |_, _| Fault::Real(String::new()),
        );
    };
    let mut client = Client::new(&mut http, server, repo, &token);
    let runs = if workflow_on_main { read(&mut client) } else { Ok(Vec::new()) };
    let mut faults = Faults::new(&mut client);
    hold(
        Facts {
            workflow_on_main,
            runs,
            tip,
            head,
            acks,
            run_url: &url,
        },
        &mut git,
        &mut |r, j| faults.of(r, j),
    )
}

/// The red run that counts now, for `./dev ci nightly-ack --installers`: read for `origin/main` of the checkout at `root` ([`red`]), as a
/// [`super::nightly_hold::Nightly`] a fix is recorded against. `Ok(None)`: nothing is red, so there is nothing to record a fix for.
pub fn current_red(client: &mut Client, root: &std::path::Path) -> Result<Option<super::nightly_hold::Nightly>, String> {
    let runs = read(client)?;
    let mut repo = GitRepo { root };
    let tip = "origin/main";
    let base = base(&runs, tip, &mut repo)?;
    let mut faults = Faults::new(client);
    Ok(
        red(&runs, base, tip, &mut repo, &mut |r, j| faults.of(r, j))?.map(|(run, sha, red)| super::nightly_hold::Nightly {
            workflow: WORKFLOW.to_string(),
            run,
            sha,
            red,
            not_tested: Vec::new(),
        }),
    )
}

/// The fixes recorded for the red jobs of the installers (`./dev ci nightly-ack --installers`), by job.
fn fixes(state: &std::path::Path) -> Result<BTreeMap<String, Ack>, String> {
    super::nightly_hold::read_acks(state, SOURCE)
}

#[cfg(test)]
mod tests;
