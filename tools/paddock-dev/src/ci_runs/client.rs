// ci-runs-reader: the shared Gitea client that ./dev ci verdict, triage and schedule-skip use
//! The run listing of the flake history and `ci verdict`: Gitea's run list, a run's jobs with their times (every attempt), and job
//! logs (through the planner's [`GiteaRuns`]); the run list is the part `plan_since` does not have.

use super::step_log::StepSpan;
use super::time::ts;
use crate::http::Http;
use crate::job_outcome::JobOutcome;
use crate::plan_since::{GiteaRuns, RunJob};
use crate::wait::truncate;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

/// One run of the list (`GET .../actions/runs`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RunInfo {
    /// The run's id.
    pub id: u64,
    /// The workflow path with its ref (`dyno-release.yml@refs/heads/main`).
    pub path: String,
    /// `push`, `pull_request`, `workflow_dispatch`...
    pub event: String,
    /// `completed`, `in_progress`, `queued`...
    pub status: String,
    /// `success`, `failure`, `cancelled`, `skipped`, or empty while it runs.
    pub conclusion: String,
    /// The commit it tested.
    pub head_sha: String,
    /// The branch the run was made on (`main`); empty when the server did not say (a tag run).
    pub head_branch: String,
    /// When it was created, as the API prints it.
    pub created_at: String,
    /// When it ended, in the same form; before that empty, or a time long ago.
    pub completed_at: String,
    /// Which attempt the run is on: a rerun in Gitea is another attempt of the same run, so the run's `conclusion` is the
    /// last attempt's and earlier attempts are read through [`Client::attempt_jobs`].
    pub run_attempt: u64,
    /// The run's title as the list shows it (`display_title`): the commit subject, or the workflow's `run-name` (a dispatch through
    /// `./dev ci dispatch` names its `dispatch_id` there, [`super::dispatch::DispatchTag`]).
    pub title: String,
}

impl RunInfo {
    /// The workflow file (`dyno-release.yml`).
    pub fn workflow(&self) -> &str {
        self.path.split('@').next().unwrap_or("")
    }

    /// The ref the workflow ran on (`refs/heads/main`), empty when the path has none.
    pub fn git_ref(&self) -> &str {
        self.path.split_once('@').map_or("", |(_, r)| r)
    }

    /// Whether the run is over (the API says `completed`; older servers put the conclusion in `status`).
    pub fn finished(&self) -> bool {
        self.status == "completed" || matches!(self.status.as_str(), "success" | "failure" | "cancelled" | "skipped")
    }

    pub(crate) fn from_json(v: &Value) -> RunInfo {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        RunInfo {
            id: v["id"].as_u64().unwrap_or(0),
            path: s("path"),
            event: s("event"),
            status: s("status"),
            conclusion: s("conclusion"),
            head_sha: s("head_sha"),
            head_branch: s("head_branch"),
            created_at: s("created_at"),
            completed_at: s("completed_at"),
            run_attempt: v["run_attempt"].as_u64().filter(|n| *n >= 1).unwrap_or(1),
            title: s("display_title"),
        }
    }
}

/// A workflow of a repository's main branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workflow {
    /// Its file, without the folder.
    pub file: String,
    /// Whether it runs: somebody can switch it off.
    pub active: bool,
}

/// The most runs on one page of the run list.
pub const RUNS_A_PAGE: usize = 50;

/// One page of the run list, newest first.
pub struct RunsPage {
    /// The runs of the page.
    pub runs: Vec<RunInfo>,
    /// The server's count of all runs (0 when it did not say).
    pub total: u64,
}

impl RunsPage {
    /// The page of a `GET .../runs` answer. An answer without a list is no empty list.
    fn from_json(body: &Value) -> Result<RunsPage, String> {
        let Some(runs) = body["workflow_runs"].as_array() else {
            return Err(format!(
                "the server's answer holds no list of runs: {}",
                truncate(&body.to_string(), 200)
            ));
        };
        Ok(RunsPage {
            runs: runs.iter().map(RunInfo::from_json).collect(),
            total: body["total_count"].as_u64().unwrap_or(0),
        })
    }
}

/// A job of a run with its times (`GET .../runs/<id>/jobs`): what the timings need.
#[derive(Debug, Clone, PartialEq)]
pub struct TimedJob {
    /// The job's id.
    pub id: u64,
    /// Its display name.
    pub name: String,
    /// The runner's id; 0 for a job that was never given a runner (skipped, or cancelled while queued).
    pub runner_id: u64,
    /// The runner's name, when the job ran on one.
    pub runner: Option<String>,
    /// How it ended (its `conclusion`, parsed once).
    pub outcome: JobOutcome,
    /// Start and end, milliseconds since the epoch.
    pub start: Option<f64>,
    /// End, milliseconds since the epoch.
    pub end: Option<f64>,
    /// Its steps: name and duration in seconds.
    pub steps: Vec<(String, Option<f64>)>,
    /// The job's page (`html_url`), where its log reads.
    pub html_url: String,
    /// The names of its steps whose conclusion is `failure` (the jobs API lists each step with `name`, `number` and `conclusion`).
    pub failed_steps: Vec<String>,
    /// The same failed steps with the seconds they started and completed: what their own part of the log is cut by
    /// ([`super::step_log`]).
    pub failed_spans: Vec<StepSpan>,
    /// The names of its steps whose conclusion is anything but `success` (failure, skipped, cancelled, or no conclusion at all).
    pub unpassed_steps: Vec<String>,
    /// The names of its steps whose conclusion is `skipped` (a step whose `if:` did not hold).
    pub skipped_steps: Vec<String>,
    /// `queued`, `waiting`, `in_progress`, `completed`... (empty when the server did not say).
    pub status: String,
    /// The runner labels it runs on (`macos-latest`): its `runs-on`, with a matrix value filled in.
    pub labels: Vec<String>,
}

impl TimedJob {
    /// Whether the job is the caller of a reusable workflow: no runner and no steps of its own, but a real start before its
    /// end (it spans its children, which are listed beside it). It has no log and nothing to measure of its own.
    pub fn is_caller(&self) -> bool {
        self.runner_id == 0 && self.steps.is_empty() && self.start.zip(self.end).is_some_and(|(s, e)| s < e)
    }

    /// Whether the job has no step timings: no runner took it and it is not a caller (no real times, or start equal to end),
    /// or every step started and ended in the same second (or has no time). Such a job has no log and nothing to measure.
    pub fn never_ran(&self) -> bool {
        if self.is_caller() {
            return false;
        }
        self.runner_id == 0 || self.steps.iter().all(|(_, secs)| secs.is_none_or(|s| s <= 0.0))
    }

    pub(super) fn from_json(j: &Value) -> TimedJob {
        let t = |v: &Value, k: &str| ts(v[k].as_str().unwrap_or(""));
        TimedJob {
            id: j["id"].as_u64().unwrap_or(0),
            name: j["name"].as_str().unwrap_or("").to_string(),
            runner_id: j["runner_id"].as_u64().unwrap_or(0),
            runner: j["runner_name"]
                .as_str()
                .filter(|r| !r.is_empty() && *r != "undefined")
                .map(str::to_string),
            outcome: JobOutcome::from_api(j["conclusion"].as_str().unwrap_or("")),
            start: t(j, "started_at"),
            end: t(j, "completed_at"),
            steps: j["steps"]
                .as_array()
                .map(|steps| {
                    steps
                        .iter()
                        .map(|s| {
                            let secs = t(s, "started_at").zip(t(s, "completed_at")).map(|(a, b)| (b - a) / 1000.0);
                            (s["name"].as_str().unwrap_or("").to_string(), secs)
                        })
                        .collect()
                })
                .unwrap_or_default(),
            html_url: j["html_url"].as_str().unwrap_or("").to_string(),
            failed_steps: j["steps"]
                .as_array()
                .map(|steps| {
                    steps
                        .iter()
                        .filter(|s| s["conclusion"] == "failure")
                        .filter_map(|s| s["name"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            failed_spans: j["steps"]
                .as_array()
                .map(|steps| {
                    steps
                        .iter()
                        .filter(|s| s["conclusion"] == "failure")
                        .map(|s| StepSpan {
                            name: s["name"].as_str().unwrap_or("").to_string(),
                            started: s["started_at"].as_str().filter(|t| !t.is_empty()).map(str::to_string),
                            completed: s["completed_at"].as_str().filter(|t| !t.is_empty()).map(str::to_string),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            unpassed_steps: j["steps"]
                .as_array()
                .map(|steps| {
                    steps
                        .iter()
                        .filter(|s| s["conclusion"] != "success")
                        .map(|s| s["name"].as_str().unwrap_or("").to_string())
                        .collect()
                })
                .unwrap_or_default(),
            skipped_steps: j["steps"]
                .as_array()
                .map(|steps| {
                    steps
                        .iter()
                        .filter(|s| s["conclusion"] == "skipped")
                        .map(|s| s["name"].as_str().unwrap_or("").to_string())
                        .collect()
                })
                .unwrap_or_default(),
            status: j["status"].as_str().unwrap_or("").to_string(),
            labels: j["labels"]
                .as_array()
                .map(|a| a.iter().filter_map(|l| l.as_str().map(str::to_string)).collect())
                .unwrap_or_default(),
        }
    }
}

/// The times of one run (`GET .../runs/<id>`), microseconds since the epoch, for the run timeline ([`crate::runs`]): what the server
/// sends and the other readers drop. A time the server did not send is `None`, never a made-up one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RunTimes {
    /// The run's id.
    pub id: u64,
    /// The title the list shows.
    pub title: String,
    /// `push`, `workflow_dispatch`...
    pub event: String,
    /// `completed`, `in_progress`, `queued`...
    pub status: String,
    /// `success`, `failure`, `cancelled`... (empty while it runs).
    pub conclusion: String,
    /// The branch (empty for a tag run).
    pub head_branch: String,
    /// When it was created (the dispatch or the push).
    pub created: Option<i64>,
    /// When it started.
    pub started: Option<i64>,
    /// When it ended.
    pub completed: Option<i64>,
    /// Which attempt the run is on (a rerun is the next attempt of the same run; its `created` is the first attempt's).
    pub run_attempt: u64,
}

impl RunTimes {
    pub(super) fn from_json(v: &Value) -> RunTimes {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        RunTimes {
            id: v["id"].as_u64().unwrap_or(0),
            title: s("display_title"),
            event: s("event"),
            status: s("status"),
            conclusion: s("conclusion"),
            head_branch: s("head_branch"),
            created: micros(v, "created_at"),
            started: micros(v, "started_at"),
            completed: micros(v, "completed_at"),
            run_attempt: v["run_attempt"].as_u64().filter(|n| *n >= 1).unwrap_or(1),
        }
    }
}

/// One step of a job with its times.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepTimes {
    /// The step's name.
    pub name: String,
    /// Its conclusion (empty when it has none).
    pub conclusion: String,
    /// When it started.
    pub started: Option<i64>,
    /// When it ended.
    pub completed: Option<i64>,
}

/// One job with the times the timeline draws: created (it entered the queue), started, ended, and each step's.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JobTimes {
    /// The job's id.
    pub id: u64,
    /// Its name.
    pub name: String,
    /// The runner that ran it, when one did.
    pub runner: Option<String>,
    /// `queued`, `in_progress`, `completed`...
    pub status: String,
    /// Its conclusion (empty while it runs).
    pub conclusion: String,
    /// When it was created.
    pub created: Option<i64>,
    /// When a runner took it.
    pub started: Option<i64>,
    /// When it ended.
    pub completed: Option<i64>,
    /// Its steps, in order.
    pub steps: Vec<StepTimes>,
}

impl JobTimes {
    /// [`TimedJob::is_caller`], from the times.
    pub fn is_caller(&self) -> bool {
        self.runner.is_none() && self.steps.is_empty() && self.started.zip(self.completed).is_some_and(|(s, e)| s < e)
    }

    pub(super) fn from_json(j: &Value) -> JobTimes {
        JobTimes {
            id: j["id"].as_u64().unwrap_or(0),
            name: j["name"].as_str().unwrap_or("").to_string(),
            runner: j["runner_name"]
                .as_str()
                .filter(|r| !r.is_empty() && *r != "undefined")
                .map(str::to_string),
            status: j["status"].as_str().unwrap_or("").to_string(),
            conclusion: j["conclusion"].as_str().unwrap_or("").to_string(),
            created: micros(j, "created_at"),
            started: micros(j, "started_at"),
            completed: micros(j, "completed_at"),
            steps: j["steps"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|s| StepTimes {
                            name: s["name"].as_str().unwrap_or("").to_string(),
                            conclusion: s["conclusion"].as_str().unwrap_or("").to_string(),
                            started: micros(s, "started_at"),
                            completed: micros(s, "completed_at"),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

/// One job of the server's list of all jobs: its times, and the run it belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ListedJob {
    /// The run.
    pub run: u64,
    /// Which attempt of the run listed it. A new attempt lists every job of the run again, under new ids and with a new `created`, also the
    /// ones that did not run again: those keep their old start and end.
    pub attempt: u64,
    /// Its name, runner, times and steps.
    pub times: JobTimes,
}

/// One job of a run with all that is read of it: what the reasons need and what the timeline needs, from one answer of the server.
#[derive(Debug, Clone, PartialEq)]
pub struct WholeJob {
    /// Its outcome, its steps by outcome, its machine.
    pub timed: TimedJob,
    /// When it was made, began and ended, and each step's times.
    pub times: JobTimes,
}

/// The job that makes the page of its own run. It judges nothing of the code, and it still runs while it reads: a run's list of jobs leaves it
/// out, and so do the lists of failed and of green jobs, so that no verdict and no view counts it. Its time is real all the same: the server's end
/// of a run is this job's end, and [`Client::jobs_between`] keeps it, for the slot it held. The recorder keeps what the server wrote
/// ([`Client::raw_jobs`]). A test over the workflows holds the name to that one job, which can't make its run red.
pub const PAGE_JOB: &str = "run page";

/// Whether the job `name` is [`PAGE_JOB`], also one of a called workflow.
pub fn is_page_job(name: &str) -> bool {
    crate::run_scope::strip_caller(name) == PAGE_JOB
}

/// The name of every job that puts something out, with or without a word in brackets after it. A test over the workflows holds them to it.
pub const PUBLISH_JOB: &str = "publish";

/// Whether the job `name` is a [`PUBLISH_JOB`], also one of a called workflow.
pub fn is_publish_job(name: &str) -> bool {
    let name = crate::run_scope::strip_caller(name);
    name.strip_prefix(PUBLISH_JOB)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(" ("))
}

/// The most pages one bulk read asks for together.
const TOGETHER: u64 = 8;
/// How many logs are asked for together, and are in memory at one time.
pub const LOGS_TOGETHER: usize = 8;
/// The most pages a window may have: 10,000 jobs. A longer one is refused, never cut.
const MAX_PAGES: u64 = 200;
/// How many pages of green runs [`Client::green_before`] looks through.
const GREEN_PAGES: u32 = 4;
/// How often a list that changes while it is read is read: a run is made every few minutes, a read takes seconds.
const READS: usize = 3;
/// The most items the server puts on a page.
const PAGE: u64 = 50;

/// A list of the server.
struct List<'l> {
    /// Its address up to its own filters, with the `?` or `&` that the page's number comes after.
    url: String,
    /// The field of the answer that holds the items.
    key: &'l str,
    /// Whether it begins with the newest item. Otherwise it goes by the items' numbers, the oldest first.
    newest_first: bool,
    /// Only the items created between these two times, in microseconds; else all.
    window: Option<(i64, i64)>,
}

impl List<'_> {
    fn page(&self, number: u64) -> String {
        format!("{}limit={PAGE}&page={number}", self.url)
    }

    /// When `item` was created. Only a list with a window has to know it.
    fn created(&self, item: &Value) -> Result<i64, String> {
        match (micros(item, "created_at"), self.window) {
            (Some(at), _) => Ok(at),
            (None, None) => Ok(0),
            (None, Some(_)) => Err(format!(
                "{} in the server's list of {} has no time: whether it belongs here is not known",
                item["id"], self.key
            )),
        }
    }

    /// Why an item can be missing from `pages`, which were asked for when the list had `total` items.
    fn gap(&self, pages: &[Page], total: u64) -> Option<String> {
        pages.iter().find_map(|p| match &p.gap {
            Some(gap) => Some(gap.clone()),
            None if p.total < total => Some("it got shorter".into()),
            None if self.newest_first && p.total > total => Some("it kept growing".into()),
            None => None,
        })
    }
}

/// What one read of a list gave: the items, and why they are not all of it when they are not.
struct Read {
    items: Vec<Value>,
    gap: Option<String>,
}

/// One page of a list, checked against the number of items that the server says the list has.
struct Page {
    items: Vec<Value>,
    total: u64,
    gap: Option<String>,
}

impl Page {
    fn of(list: &List<'_>, number: u64, body: Result<Value, String>) -> Result<Page, String> {
        let gone = |gap| Page {
            items: Vec::new(),
            total: 0,
            gap: Some(gap),
        };
        let mut body = match body {
            Err(e) if is_not_found(&e) => return Ok(gone(format!("page {number} is gone"))),
            body => body?,
        };
        let items = match body.get_mut(list.key).map(Value::take) {
            Some(Value::Array(items)) => Some(items),
            _ => None,
        };
        let gap = match (body["total_count"].as_u64(), &items) {
            (None, _) => Some("it has no `total_count`".to_string()),
            (Some(0), None) => None,
            (Some(_), None) => Some(format!("page {number} holds no list")),
            (Some(total), Some(items)) => {
                let due = total.saturating_sub(PAGE * (number - 1)).min(PAGE);
                (items.len() as u64 != due).then(|| {
                    format!(
                        "page {number} holds {}, and with `total_count` {total} it should hold {due}",
                        items.len()
                    )
                })
            }
        };
        Ok(Page {
            items: items.unwrap_or_default(),
            total: body["total_count"].as_u64().unwrap_or(0),
            gap,
        })
    }
}

/// A time field of `v` in microseconds; `None` when it is missing, empty or not a time (Gitea writes `0001-01-01` for "never").
fn micros(v: &Value, key: &str) -> Option<i64> {
    let ms = ts(v[key].as_str().unwrap_or(""))?;
    // The year 1 of an unset time is no time.
    (ms > 0.0).then(|| (ms * 1000.0).round() as i64)
}

/// How the server says a path is missing (curl's `--fail-with-body` text).
fn is_not_found(e: &str) -> bool {
    e.contains("error: 404") || e.contains("HTTP 404")
}

/// The most pages of reports to one commit: 1,000 reports. A job reports many times while it runs.
const REPORT_PAGES: u64 = 20;

/// The last thing that one job of one run reported to its commit (`GET .../commits/<commit>/statuses`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The job: `<workflow> / <job> (<event>)`.
    pub name: String,
    /// `success`, `skipped`, `pending`, `failure` or another word of the server.
    pub state: String,
    /// The state in the server's words. Only they tell a stopped job from a failed one.
    pub says: String,
    /// Its run.
    pub run: u64,
    /// The number of its job's page.
    pub job: u64,
    /// When.
    pub at: String,
}

/// One report to a commit of the repository `repo` on `server`.
fn report_of(r: &Value, server: &str, repo: &str) -> Result<Report, String> {
    let text = |key: &str| r[key].as_str().ok_or("a report of a check cannot be read");
    let name = text("context")?;
    let page = text("target_url")?;
    let (of, numbers) = page.split_once("/actions/runs/").unwrap_or_default();
    let of = of.strip_prefix(server.trim_end_matches('/')).unwrap_or(of).strip_prefix('/');
    let numbers = numbers
        .split_once("/jobs/")
        .filter(|_| of.is_some_and(|of| of.eq_ignore_ascii_case(repo)));
    let numbers = numbers.and_then(|(run, job)| Some((run.parse().ok()?, job.parse().ok()?)));
    let (run, job) = numbers.ok_or_else(|| format!("the report of {name} names no run of this repository: {}", truncate(page, 200)))?;
    Ok(Report {
        name: name.to_string(),
        state: text("status")?.to_string(),
        says: text("description")?.to_string(),
        run,
        job,
        at: text("updated_at")?.to_string(),
    })
}

/// One artifact of a run (`GET .../runs/<id>/artifacts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactInfo {
    /// The artifact's id (for [`Client::artifact_zip`]).
    pub id: u64,
    /// The name the upload step gave it.
    pub name: String,
    /// Whether the server's retention has removed it.
    pub expired: bool,
}

/// One runner of the server (`GET /api/v1/admin/actions/runners`: the repository's own list is empty on this server, and the answer
/// has no time of its last contact, only the status now).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnerInfo {
    /// The runner's id (a job's `runner_id`).
    pub id: u64,
    /// Its name.
    pub name: String,
    /// `online`, `offline`, `idle`, `active`... as the server says.
    pub status: String,
    /// The labels it serves (`windows-latest`).
    pub labels: Vec<String>,
}

impl RunnerInfo {
    /// Whether the server calls the runner offline now.
    pub fn offline(&self) -> bool {
        self.status.eq_ignore_ascii_case("offline")
    }
}

/// The Gitea Actions API of one repository. The token travels in a header only (the [`Http`] contract).
pub struct Client<'a> {
    http: &'a mut dyn Http,
    server: String,
    repo: String,
    token: String,
    /// The runs that the server has shown. Only this is kept: a run that wasn't there, or couldn't be asked for, is asked again.
    there: HashSet<u64>,
}

impl<'a> Client<'a> {
    /// `server` like `https://dev.decryptology.net`, `repo` like `decryp7/paddock`.
    pub fn new(http: &'a mut dyn Http, server: &str, repo: &str, token: &str) -> Client<'a> {
        Client {
            http,
            server: server.to_string(),
            repo: repo.to_string(),
            token: token.to_string(),
            there: HashSet::new(),
        }
    }

    fn api(&self) -> String {
        format!("{}/api/v1/repos/{}/actions", self.server.trim_end_matches('/'), self.repo)
    }

    /// One read; a 404 is `Ok(None)`. There is no retry here: the shared HTTP layer ([`crate::wait::Retrying`]) is the one place a
    /// refusing server is held and retried (ER-22).
    fn retry<T>(&mut self, mut once: impl FnMut(&mut Client<'a>) -> Result<T, String>) -> Result<Option<T>, String> {
        match once(self) {
            Ok(v) => Ok(Some(v)),
            Err(e) if is_not_found(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// One run by id; `Ok(None)` when the server has no such run (404).
    pub fn run(&mut self, id: u64) -> Result<Option<RunInfo>, String> {
        Ok(self.one_run(id)?.map(|v| RunInfo::from_json(&v)))
    }

    fn one_run(&mut self, id: u64) -> Result<Option<Value>, String> {
        let url = format!("{}/runs/{id}", self.api());
        let run = self.retry(|c| c.http.get_json(&url, &c.token))?;
        if run.is_some() {
            self.there.insert(id);
        }
        Ok(run)
    }

    /// The times of one run, for the timeline; `Ok(None)` when the server has no such run (404).
    pub fn run_times(&mut self, id: u64) -> Result<Option<RunTimes>, String> {
        Ok(self.one_run(id)?.map(|v| RunTimes::from_json(&v)))
    }

    /// The jobs of a run's last attempt with their times, for the timeline: all of them or an error; `Ok(None)` when the server has no
    /// job list (404).
    pub fn job_times(&mut self, run: u64) -> Result<Option<Vec<JobTimes>>, String> {
        self.jobs_as(run, None, JobTimes::from_json)
    }

    /// The jobs of a run's last attempt in both forms, from one list: for whoever needs [`Client::all_jobs`] and [`Client::job_times`] of the
    /// same run. All of them or an error; `Ok(None)` when the server has no job list (404).
    pub fn run_jobs(&mut self, run: u64) -> Result<Option<Vec<WholeJob>>, String> {
        self.jobs_as(run, None, |j| WholeJob {
            timed: TimedJob::from_json(j),
            times: JobTimes::from_json(j),
        })
    }

    fn jobs_as<T>(&mut self, run: u64, attempt: Option<u64>, form: impl Fn(&Value) -> T) -> Result<Option<Vec<T>>, String> {
        let raw = self.raw_jobs(run, attempt)?;
        Ok(raw.map(|jobs| {
            jobs.iter()
                .filter(|j| !is_page_job(j["name"].as_str().unwrap_or("")))
                .map(form)
                .collect()
        }))
    }

    /// The head commit of a branch (`GET .../branches/<branch>`); `Ok(None)` when the branch is gone (404) or names no commit.
    pub fn branch_head(&mut self, branch: &str) -> Result<Option<String>, String> {
        let url = format!(
            "{}/api/v1/repos/{}/branches/{}",
            self.server.trim_end_matches('/'),
            self.repo,
            encode_path(branch)
        );
        let v = self.retry(|c| c.http.get_json(&url, &c.token))?;
        Ok(v.and_then(|v| v["commit"]["id"].as_str().filter(|s| !s.is_empty()).map(str::to_string)))
    }

    /// The files of the workflows that the main branch has now. A list that is missing or not whole is an error: old runs of a workflow that
    /// is gone stay in the list of runs, and only this one tells them apart.
    pub fn workflows(&mut self) -> Result<Vec<Workflow>, String> {
        let url = format!("{}/workflows", self.api());
        let body = self.retry(|c| c.http.get_json(&url, &c.token))?;
        let body = body.ok_or("the server shows no list of workflows here: a wrong repository name, or a token without access to it")?;
        let listed = body["workflows"]
            .as_array()
            .ok_or("the server's list of workflows cannot be read")?;
        let of = |w: &Value| {
            Some(Workflow {
                file: w["path"].as_str()?.rsplit('/').next()?.to_string(),
                active: w["state"].as_str()? == "active",
            })
        };
        let files: Vec<Workflow> = listed.iter().filter_map(of).collect();
        match body["total_count"].as_u64() {
            Some(all) if all == files.len() as u64 => Ok(files),
            all => Err(format!(
                "the server's list of workflows names {} of {}",
                files.len(),
                all.map_or("an unknown number".into(), |n| n.to_string())
            )),
        }
    }

    /// What the jobs of `commit` reported to it, each job of each run with its last word, the newest run first. It is all that a token without a
    /// right to the runs may read of them.
    ///
    /// The server's shorter answer, `.../status`, keeps one report for each name. A commit that was pushed as a branch and as main has two runs
    /// with the same names, and there one hides the other.
    pub fn reports(&mut self, commit: &str) -> Result<Vec<Report>, String> {
        // The newest first, whatever the word says: so one that comes in between two pages is seen twice and moves none out of sight.
        let list = format!("{}/commits/{commit}/statuses?sort=leastindex&limit={PAGE}&page=", self.of_repo());
        let mut all = BTreeMap::new();
        // per-item: the answer does not say how many there are, so an empty page is the end.
        for page in 1.. {
            if page > REPORT_PAGES {
                return Err(format!(
                    "the newest commit has more than {REPORT_PAGES} pages of reports, and only that many are read"
                ));
            }
            let body = self.retry(|c| c.http.get_json(&format!("{list}{page}"), &c.token))?;
            let listed = body.as_ref().and_then(Value::as_array);
            let listed = listed.ok_or("the server gave no list of what the checks reported")?;
            if listed.is_empty() {
                break;
            }
            for r in listed {
                all.insert(
                    r["id"].as_u64().ok_or("a report of a check has no number")?,
                    report_of(r, &self.server, &self.repo)?,
                );
            }
        }
        // The server numbers the reports to a commit from 1 on.
        let last = all.last_key_value().map_or(0, |(number, _)| *number);
        if last != all.len() as u64 {
            return Err(format!("the server's list of reports holds {} of {last}", all.len()));
        }
        let of_job = all.into_values().map(|r| ((r.run, r.name.clone()), r));
        Ok(of_job.collect::<BTreeMap<_, _>>().into_values().rev().collect())
    }

    /// The texts of the workflow files at `commit`, each with its name. It needs only the right to read the code.
    pub fn workflow_texts(&mut self, commit: &str) -> Result<Vec<(String, String)>, String> {
        const FOLDER: &str = ".gitea/workflows";
        let url = format!("{}/contents/{FOLDER}?ref={commit}", self.of_repo());
        let listed = self.retry(|c| c.http.get_json(&url, &c.token))?;
        let listed = listed.ok_or("it has no folder of workflows")?;
        let listed = listed.as_array().ok_or("the server's list of the workflow files cannot be read")?;
        let names: Option<Vec<&str>> = listed.iter().map(|f| f["name"].as_str()).collect();
        let names = names.ok_or("the server's list of the workflow files cannot be read")?;
        let names: Vec<&str> = names.into_iter().filter(|n| n.ends_with(".yml") || n.ends_with(".yaml")).collect();
        let urls: Vec<String> = names
            .iter()
            .map(|n| format!("{}/raw/{FOLDER}/{}?ref={commit}", self.of_repo(), encode_path(n)))
            .collect();
        let texts = self.http.get_text_many(&urls, &self.token);
        names.iter().zip(texts).map(|(n, text)| Ok((n.to_string(), text?))).collect()
    }

    /// The address of the repository in the server's API.
    fn of_repo(&self) -> String {
        format!("{}/api/v1/repos/{}", self.server.trim_end_matches('/'), self.repo)
    }

    /// Whether the repository of the run `id` is private, in the server's own words. Every other answer is an error, one without the word
    /// and one about another repository too: whoever asks is about to send something there.
    pub fn run_is_private(&mut self, id: u64) -> Result<bool, String> {
        let url = format!("{}/runs/{id}", self.api());
        let run = self.retry(|c| c.http.get_json(&url, &c.token))?;
        let run = run.ok_or_else(|| format!("the server shows no run {id} in {}", self.repo))?;
        let of = &run["repository"];
        match of["full_name"].as_str() {
            Some(name) if name.eq_ignore_ascii_case(&self.repo) => {}
            name => {
                return Err(format!(
                    "the server says run {id} is of {}, not of {}",
                    name.unwrap_or("a repository it does not name"),
                    self.repo
                ));
            }
        }
        of["private"]
            .as_bool()
            .ok_or_else(|| format!("the server does not say whether {} is private", self.repo))
    }

    /// The parents of a commit (`GET .../git/commits/<sha>`), first parent first; `Ok(None)` when the server has no such commit (404).
    pub fn commit_parents(&mut self, sha: &str) -> Result<Option<Vec<String>>, String> {
        let url = self.commit_url(sha);
        let v = self.retry(|c| c.http.get_json(&url, &c.token))?;
        Ok(v.map(|v| {
            v["parents"]
                .as_array()
                .map(|a| a.iter().filter_map(|p| p["sha"].as_str().map(str::to_string)).collect())
                .unwrap_or_default()
        }))
    }

    /// A commit's message as the server has it: raw text, that goes onto a page only through [`crate::shown::safe`]. `Ok(None)` when the server has no such commit (404). An answer without a message is an error, never
    /// an empty message.
    pub fn commit_message(&mut self, sha: &str) -> Result<Option<String>, String> {
        let url = self.commit_url(sha);
        let Some(commit) = self.retry(|c| c.http.get_json(&url, &c.token))? else {
            return Ok(None);
        };
        let message = commit["commit"]["message"].as_str().map(str::trim).filter(|m| !m.is_empty());
        message
            .map(|m| Some(m.to_string()))
            .ok_or_else(|| format!("the server's answer for commit {sha} holds no message"))
    }

    /// The text of `path` at commit `sha` (`GET .../raw/<path>?ref=<sha>`); `Ok(None)` when that commit has no such file (404).
    pub fn file_at(&mut self, sha: &str, path: &str) -> Result<Option<String>, String> {
        let url = self.raw_url(sha, path);
        self.retry(|c| c.http.get_text(&url, &c.token))
    }

    fn commit_url(&self, sha: &str) -> String {
        format!("{}/api/v1/repos/{}/git/commits/{sha}", self.server.trim_end_matches('/'), self.repo)
    }

    fn raw_url(&self, sha: &str, path: &str) -> String {
        format!(
            "{}/api/v1/repos/{}/raw/{}?ref={sha}",
            self.server.trim_end_matches('/'),
            self.repo,
            encode_path(path)
        )
    }

    /// Page `page` of the run list (50 a page). Behind the last one the server gives an empty page; a missing list is an error.
    pub fn runs_page(&mut self, page: u32) -> Result<RunsPage, String> {
        self.runs_page_where(page, "")
    }

    /// Page `page` of the run list narrowed by the API's own filters (`event=workflow_dispatch`; empty: every run); a list that
    /// is missing is an error, as in [`Client::runs_page`].
    pub fn runs_page_where(&mut self, page: u32, query: &str) -> Result<RunsPage, String> {
        let query = if query.is_empty() { String::new() } else { format!("{query}&") };
        let url = format!("{}/runs?{query}limit={RUNS_A_PAGE}&page={page}", self.api());
        // The list of a repository is there, however short: a missing one is a wrong name or a token without access, not "no runs" (ER-33).
        let body = self.retry(|c| c.http.get_json(&url, &c.token))?;
        let body = body.ok_or("the server shows no list of runs here: a wrong repository name, or a token without access to it")?;
        self.runs_shown(&body)
    }

    /// The page of runs in an answer. A run in a list is there, so nobody asks for it again.
    fn runs_shown(&mut self, body: &Value) -> Result<RunsPage, String> {
        let page = RunsPage::from_json(body)?;
        self.there.extend(page.runs.iter().map(|r| r.id));
        Ok(page)
    }

    /// Pages `pages` of the run list, asked together ([`Http::get_json_many`]): one result per page, in order, an empty page for a
    /// missing one. A bulk read, so its request count is `pages.len()`, whatever the server's latency.
    pub fn runs_pages(&mut self, pages: &[u32]) -> Vec<Result<RunsPage, String>> {
        let api = self.api();
        let urls: Vec<String> = pages.iter().map(|p| format!("{api}/runs?limit={RUNS_A_PAGE}&page={p}")).collect();
        let bodies = self.http.get_json_many(&urls, &self.token);
        bodies
            .into_iter()
            .map(|r| match r {
                Ok(body) => self.runs_shown(&body),
                Err(e) if is_not_found(&e) => Ok(RunsPage {
                    runs: Vec::new(),
                    total: 0,
                }),
                Err(e) => Err(e),
            })
            .collect()
    }

    /// Every job created from `from` to `to` (microseconds), of every run, from the server's one list of all jobs: a bulk read, so a
    /// window costs its pages and a short search for the first of them, never a request per run.
    pub fn jobs_between(&mut self, from: i64, to: i64) -> Result<Vec<ListedJob>, String> {
        self.listed("", from, to)
    }

    /// The failed ones of them. The server itself leaves the others out, so weeks cost a few pages.
    pub fn failed_jobs_between(&mut self, from: i64, to: i64) -> Result<Vec<ListedJob>, String> {
        self.of_the_runs("status=failure&", from, to)
    }

    /// The green ones of them.
    pub fn green_jobs_between(&mut self, from: i64, to: i64) -> Result<Vec<ListedJob>, String> {
        self.of_the_runs("status=success&", from, to)
    }

    fn of_the_runs(&mut self, query: &str, from: i64, to: i64) -> Result<Vec<ListedJob>, String> {
        let mut jobs = self.listed(query, from, to)?;
        jobs.retain(|j| !is_page_job(&j.times.name));
        Ok(jobs)
    }

    fn listed(&mut self, query: &str, from: i64, to: i64) -> Result<Vec<ListedJob>, String> {
        let raw = self.window(&format!("jobs?{query}"), "jobs", false, from, to)?;
        Ok(raw
            .iter()
            .map(|j| ListedJob {
                run: j["run_id"].as_u64().unwrap_or(0),
                attempt: j["run_attempt"].as_u64().unwrap_or(1),
                times: JobTimes::from_json(j),
            })
            .collect())
    }

    /// Every run created from `from` to `to` (microseconds), read as [`Client::jobs_between`] reads the jobs.
    pub fn runs_between(&mut self, from: i64, to: i64) -> Result<Vec<RunInfo>, String> {
        let raw = self.window("runs?", "workflow_runs", true, from, to)?;
        Ok(raw.iter().map(RunInfo::from_json).collect())
    }

    /// The green runs of the workflow file `workflow` that the server numbered before `run`, the newest first, at most `most` of them. It looks
    /// through the newest [`GREEN_PAGES`] pages; a run that is older than they reach is an error, never "none".
    pub fn green_before(&mut self, workflow: &str, run: u64, most: usize) -> Result<Vec<RunInfo>, String> {
        let mut found = Vec::new();
        for page in 1..=GREEN_PAGES {
            let url = format!(
                "{}/workflows/{}/runs?status=success&limit={PAGE}&page={page}",
                self.api(),
                encode_path(workflow)
            );
            let body = self.retry(|c| c.http.get_json(&url, &c.token))?;
            let runs = self
                .runs_shown(&body.ok_or_else(|| format!("the server has no workflow {workflow}"))?)?
                .runs;
            let last = (runs.len() as u64) < PAGE;
            // The server's word on each run counts, not that it was asked for these alone. A run that comes in moves the others to the next page.
            let green = |r: &RunInfo| r.id < run && r.status == "completed" && r.conclusion == "success" && r.workflow() == workflow;
            for r in runs.into_iter().filter(green) {
                if found.len() < most && found.iter().all(|f: &RunInfo| f.id != r.id) {
                    found.push(r);
                }
            }
            if last || found.len() == most {
                return Ok(found);
            }
        }
        Err(format!(
            "only the newest {} green runs of {workflow} are looked through",
            u64::from(GREEN_PAGES) * PAGE
        ))
    }

    /// Every run whose state is `status` (`in_progress`, `queued`...), the newest first.
    pub fn runs_in(&mut self, status: &str) -> Result<Vec<RunInfo>, String> {
        let raw = self.whole(&List {
            url: format!("{}/runs?status={status}&", self.api()),
            key: "workflow_runs",
            newest_first: true,
            window: None,
        })?;
        let raw = raw.ok_or("the server shows no list of runs here: a wrong repository name, or a token without access to it")?;
        Ok(raw.iter().map(RunInfo::from_json).collect())
    }

    /// The items of the list at `path` that were created from `from` to `to`, the oldest first.
    fn window(&mut self, path: &str, key: &str, newest_first: bool, from: i64, to: i64) -> Result<Vec<Value>, String> {
        let list = List {
            url: format!("{}/{path}", self.api()),
            key,
            newest_first,
            window: Some((from, to)),
        };
        self.whole(&list)?.ok_or_else(|| format!("the server shows no list of {key} here"))
    }

    /// Every item of `list`, or an error: a list is never shorter than the server says it is. One that changed under the read, or does not fit
    /// its own `total_count`, is read again, [`READS`] times in all. `Ok(None)` when the server has no such list (404).
    fn whole(&mut self, list: &List<'_>) -> Result<Option<Vec<Value>>, String> {
        let mut why = String::new();
        for _ in 0..READS {
            match self.read_once(list)? {
                None => return Ok(None),
                Some(Read { items, gap: None }) => return Ok(Some(items)),
                Some(Read { gap: Some(gap), .. }) => why = gap,
            }
        }
        Err(format!(
            "the server's list of {} was read {READS} times and never as a whole: {why}",
            list.key
        ))
    }

    /// One read of `list`: the only place that goes through its pages.
    ///
    /// The server counts pages from the list's beginning, so an item that comes in moves all behind it. In a list that goes by number they
    /// move towards the pages that are read later, where they are found again. Only pages that were asked for together can miss one:
    /// they are asked for again until they agree on the length. In a list that begins with the newest, or that got shorter, an item can
    /// have gone onto a page that was read before: that is a gap.
    fn read_once(&mut self, list: &List<'_>) -> Result<Option<Read>, String> {
        let Some(first) = self.retry(|c| c.http.get_json(&list.page(1), &c.token))? else {
            return Ok(None);
        };
        let first = Page::of(list, 1, Ok(first))?;
        if first.gap.is_some() {
            let Page { items, gap, .. } = first;
            return Ok(Some(Read { items, gap }));
        }
        let mut total = first.total;
        let mut first = Some(first);
        let starts = |page: &Page| -> Result<Option<i64>, String> {
            let times: Result<Vec<i64>, String> = page.items.iter().map(|i| list.created(i)).collect();
            Ok(times?.into_iter().min())
        };
        let mut low = 1;
        if let Some((from, _)) = list.window {
            // The last page that begins before the window: eight looks at a time.
            let mut high = total.div_ceil(PAGE).max(1);
            while high - low > TOGETHER {
                let step = (high - low).div_ceil(TOGETHER);
                let looks: Vec<u64> = (1..=TOGETHER).map(|n| low + n * step).filter(|p| *p <= high).collect();
                let seen = self.pages(list, total, &looks, &mut first)?;
                if let Some(gap) = list.gap(&seen, total) {
                    return Ok(Some(Read {
                        items: Vec::new(),
                        gap: Some(gap),
                    }));
                }
                let starts = seen.iter().map(starts).collect::<Result<Vec<_>, _>>()?;
                let before = starts.iter().take_while(|at| at.is_some_and(|at| at < from)).count();
                high = looks.get(before).map_or(high, |p| p - 1);
                low = if before == 0 { low } else { looks[before - 1] };
            }
        }
        let mut items: Vec<Value> = Vec::new();
        let mut place = low;
        while place <= total.div_ceil(PAGE) {
            if place - low > MAX_PAGES {
                return Err(format!(
                    "the window holds more than {} {}: ask for fewer landings",
                    MAX_PAGES * PAGE,
                    list.key
                ));
            }
            let places: Vec<u64> = (place..(place + TOGETHER).min(total.div_ceil(PAGE) + 1)).collect();
            let mut pages = self.pages(list, total, &places, &mut first)?;
            let agree = |pages: &[Page]| pages.iter().all(|p| p.total == pages[0].total);
            for _ in 1..READS {
                if agree(&pages) || list.gap(&pages, total).is_some() {
                    break;
                }
                pages = self.pages(list, total, &places, &mut first)?;
            }
            let gap = list
                .gap(&pages, total)
                .or_else(|| (!agree(&pages)).then(|| "it kept growing".to_string()));
            total = pages[0].total;
            let mut over = false;
            for page in &pages {
                over |= list.window.zip(starts(page)?).is_some_and(|((_, to), at)| at > to);
            }
            items.extend(pages.into_iter().flat_map(|p| p.items));
            if gap.is_some() {
                return Ok(Some(Read { items, gap }));
            }
            if over {
                break;
            }
            place += places.len() as u64;
        }
        let gap = match list.window {
            Some((from, to)) => {
                let mut inside = Vec::new();
                for item in items {
                    if (from..=to).contains(&list.created(&item)?) {
                        inside.push(item);
                    }
                }
                items = inside;
                items.sort_by_key(|i| i["id"].as_u64());
                items.dedup_by_key(|i| i["id"].as_u64());
                None
            }
            None => {
                let different = items.iter().map(|i| i["id"].as_u64()).collect::<HashSet<_>>().len() as u64;
                (different != total).then(|| format!("it holds {different} different ones, and its `total_count` is {total}"))
            }
        };
        Ok(Some(Read { items, gap }))
    }

    /// The pages at `places` of a list with `total` items, asked for together. Places count from the oldest page, whatever end the list
    /// begins at. `first` is page 1 when somebody asked for it before.
    fn pages(&mut self, list: &List<'_>, total: u64, places: &[u64], first: &mut Option<Page>) -> Result<Vec<Page>, String> {
        let number = |place: &u64| {
            if list.newest_first {
                total.div_ceil(PAGE) + 1 - place
            } else {
                *place
            }
        };
        let numbers: Vec<u64> = places.iter().map(number).collect();
        let mut had = if numbers.contains(&1) { first.take() } else { None };
        let asked = numbers.iter().filter(|n| **n != 1 || had.is_none());
        let urls: Vec<String> = asked.map(|n| list.page(*n)).collect();
        let mut bodies = self.http.get_json_many(&urls, &self.token).into_iter();
        let page = |n: u64| match had.take_if(|_| n == 1) {
            Some(page) => Ok(page),
            None => Page::of(list, n, bodies.next().unwrap_or_else(|| Err(format!("page {n} was not answered")))),
        };
        numbers.into_iter().map(page).collect()
    }

    /// The artifacts of a run named `name`, all of them or an error; `Ok(None)` when the server has no such run.
    pub fn run_artifacts(&mut self, run: u64, name: &str) -> Result<Option<Vec<ArtifactInfo>>, String> {
        self.artifact_list(run, Some(name))
    }

    /// Every artifact of a run; `Ok(None)` when the server has no such run.
    pub fn all_run_artifacts(&mut self, run: u64) -> Result<Option<Vec<ArtifactInfo>>, String> {
        self.artifact_list(run, None)
    }

    /// The server gives an empty list for a run that it doesn't have (run 15574, 2 January 2027), so an empty one is believed only when the run
    /// is there. That is asked once per run: most jobs send no file, and a reader asks for each of them by name.
    fn artifact_list(&mut self, run: u64, name: Option<&str>) -> Result<Option<Vec<ArtifactInfo>>, String> {
        let raw = self.whole(&self.artifacts_of(run, name))?;
        let empty = raw.as_ref().is_some_and(Vec::is_empty);
        if empty && !self.there.contains(&run) && self.one_run(run)?.is_none() {
            return Ok(None);
        }
        let artifact = |x: &Value| ArtifactInfo {
            id: x["id"].as_u64().unwrap_or(0),
            name: x["name"].as_str().unwrap_or("").to_string(),
            expired: x["expired"].as_bool().unwrap_or(false),
        };
        Ok(raw.map(|list| list.iter().map(artifact).collect()))
    }

    /// [`Client::all_run_artifacts`] as the server wrote them, for the recorder.
    pub(super) fn raw_artifacts(&mut self, run: u64) -> Result<Option<Vec<Value>>, String> {
        self.whole(&self.artifacts_of(run, None))
    }

    fn artifacts_of(&self, run: u64, name: Option<&str>) -> List<'static> {
        let name = name.map_or_else(String::new, |n| format!("name={}&", encode_path(n)));
        List {
            url: format!("{}/runs/{run}/artifacts?{name}", self.api()),
            key: "artifacts",
            newest_first: false,
            window: None,
        }
    }

    /// The zip of an artifact, at most `max_bytes`; `Ok(None)` when the server has none (404, or an expired one).
    pub fn artifact_zip(&mut self, id: u64, max_bytes: u64) -> Result<Option<Vec<u8>>, String> {
        let url = format!("{}/artifacts/{id}/zip", self.api());
        self.retry(|c| c.http.get_bytes(&url, &c.token, max_bytes))
    }

    /// The file `name` that a job of `run` sent as it is ([`super::artifact_upload`]), at most `most` bytes; `Ok(None)` when the run has none.
    pub fn run_file(&mut self, run: u64, name: &str, most: u64) -> Result<Option<Vec<u8>>, String> {
        let server = self.server.trim_end_matches('/');
        let url = format!("{server}/{}/actions/runs/{run}/artifacts/{}", self.repo, encode_path(name));
        self.retry(|c| c.http.get_bytes(&url, &c.token, most))
    }

    /// The jobs of a run's last attempt, all of them or an error; `Ok(None)` when the server has no job list (404), which is not the same as a
    /// run without a job.
    pub fn all_jobs(&mut self, run: u64) -> Result<Option<Vec<TimedJob>>, String> {
        self.attempt_jobs(run, None)
    }

    /// [`Client::all_jobs`] of the attempt `attempt`; `None` is the last one.
    pub fn attempt_jobs(&mut self, run: u64, attempt: Option<u64>) -> Result<Option<Vec<TimedJob>>, String> {
        self.jobs_as(run, attempt, TimedJob::from_json)
    }

    /// [`Client::attempt_jobs`] as the server wrote them, for the recorder.
    pub(super) fn raw_jobs(&mut self, run: u64, attempt: Option<u64>) -> Result<Option<Vec<Value>>, String> {
        self.whole(&self.jobs_of(run, attempt))
    }

    fn jobs_of(&self, run: u64, attempt: Option<u64>) -> List<'static> {
        let attempt = attempt.map_or_else(String::new, |n| format!("/attempts/{n}"));
        List {
            url: format!("{}/runs/{run}{attempt}/jobs?", self.api()),
            key: "jobs",
            newest_first: false,
            window: None,
        }
    }

    /// The server's runners, read-only (user decision 393). `Ok(None)` when the server does not list them (404); an `Err` (no right to read
    /// them, an answer without the whole list) is the caller's "not known": a runner that cannot be looked up is never taken as offline.
    pub fn runners(&mut self) -> Result<Option<Vec<RunnerInfo>>, String> {
        let list = self.whole(&List {
            url: format!("{}/api/v1/admin/actions/runners?", self.server.trim_end_matches('/')),
            key: "runners",
            newest_first: false,
            window: None,
        })?;
        let runner = |r: &Value| RunnerInfo {
            id: r["id"].as_u64().unwrap_or(0),
            name: r["name"].as_str().unwrap_or("").to_string(),
            status: r["status"].as_str().unwrap_or("").to_string(),
            labels: r["labels"]
                .as_array()
                .map(|l| l.iter().filter_map(|x| x["name"].as_str().map(str::to_string)).collect())
                .unwrap_or_default(),
        };
        Ok(list.map(|list| list.iter().map(runner).collect()))
    }

    /// The file `path` at each commit of `shas`, asked eight at a time; `Ok(None)` where the server has none (404).
    pub fn file_at_each(&mut self, shas: &[&str], path: &str) -> Vec<Result<Option<String>, String>> {
        let urls: Vec<String> = shas.iter().map(|sha| self.raw_url(sha, path)).collect();
        self.texts(&urls)
    }

    /// The log of a job that still runs, from byte `from` on, as bytes; `Ok(None)` where the server has none yet. It can give the whole log
    /// instead ([`super::so_far`]).
    pub fn log_from(&mut self, job: u64, from: u64) -> Result<Option<Vec<u8>>, String> {
        let url = format!("{}/jobs/{job}/logs", self.api());
        match self.http.get_from(&url, &self.token, from) {
            Ok(text) => Ok(Some(text)),
            Err(e) if is_not_found(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Gives the log of each job of `jobs` to `each`, `Ok(None)` where the server has none (404): eight are asked for and in memory at a
    /// time. The server has no list of logs, so this is one request per log, and the caller names only the logs it reads.
    pub fn each_log(&mut self, jobs: &[u64], mut each: impl FnMut(u64, Result<Option<String>, String>)) {
        for some in jobs.chunks(LOGS_TOGETHER) {
            for (job, text) in some.iter().zip(self.logs(some)) {
                each(*job, text);
            }
        }
    }

    /// The log of each job of `jobs`, in their order, as [`Client::each_log`] gives it. All of them are in memory: for a caller that asks the
    /// server more between two logs, or stops at one, and so goes through its jobs by [`LOGS_TOGETHER`] itself.
    pub fn logs(&mut self, jobs: &[u64]) -> Vec<Result<Option<String>, String>> {
        let urls: Vec<String> = jobs.iter().map(|j| format!("{}/jobs/{j}/logs", self.api())).collect();
        self.texts(&urls)
    }

    fn texts(&mut self, urls: &[String]) -> Vec<Result<Option<String>, String>> {
        let mut out = Vec::with_capacity(urls.len());
        for some in urls.chunks(usize::try_from(TOGETHER).unwrap_or(1)) {
            out.extend(self.http.get_text_many(some, &self.token).into_iter().map(|r| match r {
                Ok(text) => Ok(Some(text)),
                Err(e) if is_not_found(&e) => Ok(None),
                Err(e) => Err(e),
            }));
        }
        out
    }

    /// A job's log (read through the planner's reader); `Ok(None)` when the server has none (404).
    pub fn log(&mut self, job: u64) -> Result<Option<String>, String> {
        let (server, repo) = (self.server.clone(), self.repo.clone());
        self.retry(|c| GiteaRuns::new(c.http, &server, &repo, c.token.clone()).log(job))
    }
}

/// Percent-encodes a path whose `/` separators stay (a branch name): every other byte outside the unreserved set is `%XX`.
pub fn encode_path(p: &str) -> String {
    let mut out = String::new();
    for b in p.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Every job of a run as the rerun of failures reads it ([`crate::plan_since::AllJobs`]).
pub fn rerun_jobs(runs: &mut GiteaRuns<'_>, run: u64) -> Result<Vec<RunJob>, String> {
    let (http, server, repo, token) = runs.parts();
    let jobs = Client::new(http, server, repo, token).all_jobs(run)?;
    let one = |j: TimedJob| RunJob {
        id: j.id,
        name: j.name,
        outcome: match j.outcome {
            JobOutcome::Unfinished => JobOutcome::from_api(&j.status),
            ended => ended,
        },
        failed_steps: j.failed_steps,
    };
    Ok(jobs.ok_or("the server has no list of them")?.into_iter().map(one).collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_branch_path_is_encoded_per_segment() {
        assert_eq!(super::encode_path("feat/2026-11-19_17.x"), "feat/2026-11-19_17.x");
        assert_eq!(super::encode_path("feat/a b#c%?"), "feat/a%20b%23c%25%3F");
        assert_eq!(super::encode_path("tr\u{e4}in"), "tr%C3%A4in");
    }

    use super::*;
    use crate::ci_runs::testutil::Fake;
    use crate::http::Http;
    use crate::wait::{READ_HOLD, Retrying};
    use serde_json::json;
    use std::cell::RefCell;
    use std::sync::atomic::AtomicU32;
    use std::time::Duration;

    /// What the server is asked for and what it says are two things: only a run that says itself that it is green, and of this workflow, counts.
    #[test]
    fn the_green_runs_before_one_are_looked_for_on_every_page_and_each_says_so_itself() {
        let run = |id: u64, path: &str, status: &str, conclusion: &str| json!({"id": id, "path": format!("{path}@refs/heads/x"), "status": status, "conclusion": conclusion});
        let green = |id| run(id, "ci.yml", "completed", "success");
        let mut first = vec![
            green(100),
            run(90, "ci.yml", "completed", "failure"),
            run(89, "nightly.yml", "completed", "success"),
            run(88, "ci.yml", "in_progress", "success"),
            green(87),
        ];
        first.extend((0..PAGE - 5).map(|n| green(200 + n)));
        let mut f = Fake::default();
        for (page, runs) in [(1, first), (2, vec![green(87), green(70)])] {
            let url =
                format!("https://gitea.invalid/api/v1/repos/o/r/actions/workflows/ci.yml/runs?status=success&limit={PAGE}&page={page}");
            f.json(&url, json!({"total_count": 52, "workflow_runs": runs}));
        }
        let mut ask = |most| {
            let mut c = Client::new(&mut f, "https://gitea.invalid", "o/r", "t");
            let runs = c.green_before("ci.yml", 100, most).unwrap();
            runs.iter().map(|r| r.id).collect::<Vec<_>>()
        };
        assert_eq!(ask(5), [87, 70]);
        assert_eq!(ask(1), [87]);
    }

    /// Fails with a 503 `fail` times (every time when `usize::MAX`), then answers a run; counts the calls.
    struct Flaky {
        fail: usize,
        calls: usize,
    }
    impl Http for Flaky {
        fn get_json(&mut self, _url: &str, _token: &str) -> Result<Value, String> {
            self.calls += 1;
            if self.calls <= self.fail {
                return Err("curl: (22) The requested URL returned error: 503".into());
            }
            Ok(serde_json::json!({"id": 9, "status": "completed", "conclusion": "success"}))
        }
    }

    impl Http for &mut Flaky {
        fn get_json(&mut self, url: &str, token: &str) -> Result<Value, String> {
            (**self).get_json(url, token)
        }
    }

    /// The runners API lists runners with their status; a runner the server calls anything but `online` is offline.
    #[test]
    fn the_runners_list_names_each_runner_and_whether_it_is_offline() {
        let mut f = Fake::default();
        f.json(
            "https://gitea.invalid/api/v1/admin/actions/runners?limit=50&page=1",
            serde_json::json!({"runners": [
                {"id": 31, "name": "linux", "status": "online", "labels": [{"name": "ubuntu-latest"}]},
                {"id": 33, "name": "win", "status": "offline", "labels": [{"name": "windows-latest"}]},
            ], "total_count": 2}),
        );
        let runners = Client::new(&mut f, "https://gitea.invalid", "o/r", "t").runners().unwrap().unwrap();
        assert_eq!(runners.len(), 2);
        assert!(!runners[0].offline() && runners[1].offline());
        assert_eq!(
            (runners[1].id, runners[1].name.as_str(), runners[1].labels.as_slice()),
            (33, "win", ["windows-latest".to_string()].as_slice())
        );
        // A server that does not list them (404) is "not known", never "none offline".
        let mut none = Fake::default();
        assert_eq!(Client::new(&mut none, "https://gitea.invalid", "o/r", "t").runners().unwrap(), None);
    }

    /// An answer that holds no list of runners says nothing about them: it is not a server without runners.
    #[test]
    fn an_answer_without_the_list_of_runners_is_an_error() {
        let ask = |body: Value| {
            let mut f = Fake::default();
            f.json("https://gitea.invalid/api/v1/admin/actions/runners?limit=50&page=1", body);
            Client::new(&mut f, "https://gitea.invalid", "o/r", "t").runners()
        };
        assert_eq!(ask(serde_json::json!({"runners": [], "total_count": 0})), Ok(Some(Vec::new())));
        let one = serde_json::json!({"id": 1, "name": "a", "status": "online"});
        for (odd, said) in [
            (serde_json::json!({"total_count": 2}), "page 1 holds no list"),
            (serde_json::json!({"runners": null}), "no `total_count`"),
            (
                serde_json::json!({"total_count": 2, "runners": [one]}),
                "page 1 holds 1, and with `total_count` 2",
            ),
            (serde_json::json!({"total_count": 2, "runners": [one, one]}), "1 different ones"),
        ] {
            let e = ask(odd).unwrap_err();
            assert!(e.contains("list of runners") && e.contains(said), "{e}");
        }
    }

    /// The client has no retry loop of its own: a read is retried exactly by the shared layer's schedule, once per layer (ER-22).
    #[test]
    fn a_client_read_is_retried_by_the_layer_only() {
        let (good, sleeps) = (AtomicU32::new(1), RefCell::new(Vec::<Duration>::new()));
        let mut flaky = Flaky { fail: 2, calls: 0 };
        let run = {
            let mut layer = Retrying::new(
                &mut flaky,
                &good,
                Box::new(|d| sleeps.borrow_mut().push(d)),
                Box::new(|_| {}),
                Box::new(|| sleeps.borrow().iter().sum()),
            );
            Client::new(&mut layer, "https://gitea.invalid", "o/r", "t").run(9).unwrap()
        };
        assert!(run.is_some());
        assert_eq!(flaky.calls, 3, "two refusals and the answer: not 4 attempts per layer attempt");
        assert_eq!(*sleeps.borrow(), [2, 4].map(Duration::from_secs));

        // Never answering: the layer's whole schedule, not a client schedule on top of it.
        let (good, sleeps) = (AtomicU32::new(1), RefCell::new(Vec::<Duration>::new()));
        let mut down = Flaky {
            fail: usize::MAX,
            calls: 0,
        };
        let err = {
            let mut layer = Retrying::new(
                &mut down,
                &good,
                Box::new(|d| sleeps.borrow_mut().push(d)),
                Box::new(|_| {}),
                Box::new(|| sleeps.borrow().iter().sum()),
            );
            Client::new(&mut layer, "https://gitea.invalid", "o/r", "t").run(9).unwrap_err()
        };
        assert!(err.contains("503"), "{err}");
        assert_eq!(down.calls, sleeps.borrow().len() + 1, "one call per pause plus the last");
        assert!(sleeps.borrow().iter().sum::<Duration>() <= READ_HOLD);
    }

    /// The job list of run 7880 of the real server (a dyno release run), saved through the API.
    const RUN_7880: &str = include_str!("../../tests/ci-runs/run-7880-jobs.json");

    fn jobs_7880() -> Vec<TimedJob> {
        let mut f = Fake::default();
        f.json(
            "https://gitea.invalid/api/v1/repos/decryp7/paddock/actions/runs/7880/jobs?limit=50&page=1",
            serde_json::from_str(RUN_7880).unwrap(),
        );
        let mut c = Client::new(&mut f, "https://gitea.invalid", "decryp7/paddock", "t");
        c.attempt_jobs(7880, None).unwrap().unwrap()
    }

    fn named(jobs: &[TimedJob], id: u64) -> &TimedJob {
        jobs.iter().find(|j| j.id == id).unwrap()
    }

    #[test]
    fn a_reusable_workflow_caller_is_not_a_job_that_never_ran() {
        let jobs = jobs_7880();
        // `installers` (34496): no runner, no steps, but a real start and end; its children are listed beside it.
        let caller = named(&jobs, 34496);
        assert!(
            caller.outcome == JobOutcome::Failed && caller.is_caller() && !caller.never_ran(),
            "{caller:?}"
        );
        // A job the workflow skipped has no runner and epoch times: it is skipped, not failed.
        assert_eq!(named(&jobs, 34497).outcome, JobOutcome::Skipped);
        // A failed job that ran steps is neither.
        let ran = named(&jobs, 34520);
        assert!(ran.outcome == JobOutcome::Failed && !ran.is_caller() && !ran.never_ran());
    }

    #[test]
    fn no_runner_and_no_real_times_is_a_job_that_never_ran() {
        let mut j = named(&jobs_7880(), 34496).clone();
        j.start = None;
        j.end = None;
        assert!(!j.is_caller() && j.never_ran());
        let mut j = named(&jobs_7880(), 34496).clone();
        j.end = j.start;
        assert!(!j.is_caller() && j.never_ran());
    }

    /// A run that goes on gets more jobs. Each answer counts the ones there were at that moment, so its list is whole too; only one that grows
    /// at every look never is.
    #[test]
    fn the_jobs_of_a_run_that_goes_on_are_a_whole_list() {
        struct Going {
            jobs: u64,
            grows: u64,
        }
        impl Http for Going {
            fn get_json(&mut self, url: &str, _: &str) -> Result<Value, String> {
                let page: u64 = url.rsplit('=').next().unwrap().parse().unwrap();
                let of: Vec<Value> = (1..=self.jobs)
                    .skip((page as usize - 1) * 50)
                    .take(50)
                    .map(|id| serde_json::json!({"id": id, "name": "j", "status": "queued"}))
                    .collect();
                let body = serde_json::json!({"total_count": self.jobs, "jobs": of});
                if self.grows > 0 {
                    self.grows -= 1;
                    self.jobs += 1;
                }
                Ok(body)
            }
        }
        let ask = |jobs: u64, grows: u64| {
            let mut http = Going { jobs, grows };
            let mut client = Client::new(&mut http, "https://gitea.invalid", "o/r", "t");
            client.all_jobs(1).map(|list| list.unwrap().len() as u64)
        };
        for jobs in [0, 1, 49, 50, 51, 99, 100, 101] {
            assert_eq!(ask(jobs, 0), Ok(jobs));
            // The new job is in the answer when a later page showed it.
            let got = ask(jobs, 1).unwrap();
            assert!(got == jobs || got == jobs + 1, "{jobs}: {got}");
        }
        assert!(ask(120, 1000).unwrap_err().contains("never as a whole"));
    }

    const REPO: &str = "https://gitea.invalid/api/v1/repos/o/r";

    fn at(http: &mut dyn Http) -> Client<'_> {
        Client::new(http, "https://gitea.invalid", "o/r", "t")
    }

    /// Both forms of a run's jobs come from one request, and a list that is cut is an error, never a shorter list.
    #[test]
    fn the_jobs_of_a_run_come_in_both_forms_from_one_request() {
        let url = format!("{REPO}/actions/runs/7/jobs?limit=50&page=1");
        let time = |m: u32| format!("2026-12-30T10:{m:02}:00Z");
        let job = |id: u64, name: &str| {
            json!({"id": id, "name": name, "status": "completed", "conclusion": "success", "run_id": 7, "runner_id": 3, "runner_name": "linux",
                "created_at": time(0), "started_at": time(1), "completed_at": time(3), "steps": []})
        };
        let list = |jobs: Vec<Value>, total: usize| json!({"total_count": total, "jobs": jobs});
        let mut f = Fake::default();
        f.json(&url, list(vec![job(2, "ui"), job(1, "plan"), job(9, PAGE_JOB)], 3));
        let both = at(&mut f).run_jobs(7).unwrap().unwrap();
        assert_eq!(f.requested().len(), 1);
        let (timed, times): (Vec<_>, Vec<_>) = both.into_iter().map(|j| (j.timed, j.times)).unzip();
        assert_eq!(
            times.iter().map(|t| t.id).collect::<Vec<_>>(),
            [2, 1],
            "the server's order, without the page's own job"
        );
        assert_eq!(times[0].started.zip(times[0].completed).map(|(a, b)| b - a), Some(120_000_000));
        assert_eq!(timed[0].outcome, JobOutcome::Passed);
        assert_eq!(Some(timed), at(&mut f).all_jobs(7).unwrap());
        assert_eq!(Some(times), at(&mut f).job_times(7).unwrap());
        // The recorder keeps what the server wrote.
        assert_eq!(at(&mut f).raw_jobs(7, None).unwrap().unwrap().len(), 3);

        f.json(&url, list(vec![job(1, "plan")], 2));
        assert!(at(&mut f).run_jobs(7).unwrap_err().contains("never as a whole"));
        f.error(&url, "curl exited with 22: error: 502");
        assert!(at(&mut f).run_jobs(7).unwrap_err().contains("502"));
        assert_eq!(at(&mut Fake::default()).run_jobs(7), Ok(None));
    }

    #[test]
    fn the_job_that_makes_a_page_is_no_failed_or_green_job_but_its_time_counts() {
        let mut f = Fake::default();
        let job = |id: u64, name: &str| json!({"id": id, "name": name, "run_id": 7, "created_at": "2026-12-30T10:00:00Z"});
        let page = json!({"total_count": 2, "jobs": [job(1, "plan"), job(2, "nightly / run page")]});
        for query in ["", "status=failure&", "status=success&"] {
            f.json(&format!("{REPO}/actions/jobs?{query}limit=50&page=1"), page.clone());
        }
        let day = 86_400_000_000;
        let from = micros(&json!({"a": "2026-12-30T00:00:00Z"}), "a").unwrap();
        let ids = |jobs: Vec<ListedJob>| jobs.iter().map(|j| j.times.id).collect::<Vec<_>>();
        assert_eq!(at(&mut f).jobs_between(from, from + day).map(ids), Ok(vec![1, 2]));
        assert_eq!(at(&mut f).failed_jobs_between(from, from + day).map(ids), Ok(vec![1]));
        assert_eq!(at(&mut f).green_jobs_between(from, from + day).map(ids), Ok(vec![1]));
    }

    /// Without a limit the server gives 30, and the 31st of run 13480 was never seen.
    #[test]
    fn what_a_run_sent_is_read_to_its_end_or_not_at_all() {
        let of = format!("{REPO}/actions/runs/7");
        let mut f = Fake::default();
        f.json(&of, json!({"id": 7}));
        for id in 1..=57 {
            f.artifact(
                &of,
                json!({"id": id, "name": if id == 57 { "last" } else { "one" }, "expired": false}),
            );
        }
        let all = at(&mut f).all_run_artifacts(7).unwrap().unwrap();
        assert_eq!((all.len(), all[56].name.as_str()), (57, "last"));
        assert_eq!(at(&mut f).raw_artifacts(7).unwrap().unwrap().len(), 57);
        let named = |f: &mut Fake, n: &str| at(f).run_artifacts(7, n).map(|l| l.unwrap().len());
        assert_eq!((named(&mut f, "one"), named(&mut f, "none")), (Ok(56), Ok(0)));
        for cut in [
            json!({"total_count": 1}),
            json!({"total_count": 2, "artifacts": [{"id": 57, "name": "last"}]}),
            json!({}),
        ] {
            f.json(&format!("{of}/artifacts?name=last&limit=50&page=1"), cut);
            assert!(named(&mut f, "last").unwrap_err().contains("never as a whole"));
        }
    }

    /// The server's list for a run that it doesn't have is empty, not a 404 (run 15574).
    #[test]
    fn a_run_that_is_not_there_is_not_a_run_without_files() {
        let of = |run: u64| format!("{REPO}/actions/runs/{run}");
        let mut f = Fake::default();
        f.json(&of(7), json!({"id": 7}));
        assert_eq!(at(&mut f).all_run_artifacts(7), Ok(Some(vec![])));
        assert_eq!(at(&mut f).all_run_artifacts(8), Ok(None));
        assert_eq!(at(&mut f).run_artifacts(8, "one"), Ok(None));
        f.error(&of(9), "curl exited with 22: error: 502");
        assert!(at(&mut f).run_artifacts(9, "one").unwrap_err().contains("502"));
    }

    #[test]
    fn whether_a_run_is_there_is_asked_only_for_an_empty_list_and_once() {
        let of = |run: u64| format!("{REPO}/actions/runs/{run}");
        let mut f = Fake::default();
        f.json(&of(7), json!({"id": 7}));
        f.artifact(&of(8), json!({"id": 1, "name": "one", "expired": false}));
        let asked = |f: &Fake, run: u64| f.requested().iter().filter(|url| **url == of(run)).count();
        let mut c = at(&mut f);
        for job in 0..10 {
            assert_eq!(c.run_artifacts(7, &format!("job-{job}")), Ok(Some(vec![])));
        }
        assert_eq!(c.run_artifacts(8, "one").unwrap().unwrap().len(), 1);
        // One that isn't there may come yet, so that answer isn't kept.
        assert_eq!([c.run_artifacts(9, "one"), c.run_artifacts(9, "one")], [Ok(None), Ok(None)]);
        assert_eq!([7, 8, 9].map(|run| asked(&f, run)), [1, 0, 2]);

        // Who has read the run already asks nothing more.
        let mut c = at(&mut f);
        assert!(c.run(7).unwrap().is_some());
        assert_eq!(c.run_artifacts(7, "one"), Ok(Some(vec![])));
        assert_eq!(asked(&f, 7), 2);

        // So does who has it from a list.
        f.json(
            &format!("{REPO}/actions/runs?limit=50&page=1"),
            json!({"total_count": 1, "workflow_runs": [{"id": 7}]}),
        );
        let mut c = at(&mut f);
        assert_eq!(c.runs_page(1).unwrap().runs.len(), 1);
        assert_eq!(c.run_artifacts(7, "one"), Ok(Some(vec![])));
        assert_eq!(asked(&f, 7), 2);
    }

    #[test]
    fn a_commit_without_a_message_has_none_that_is_known() {
        let mut f = Fake::default();
        let mut ask = |answer: Value| {
            f.json(&format!("{REPO}/git/commits/abc"), answer);
            at(&mut f).commit_message("abc")
        };
        let said = |m: &str| json!({"sha": "abc", "commit": {"message": m}});
        assert_eq!(
            ask(said("fix(ci): one line\n\nand why\n")),
            Ok(Some("fix(ci): one line\n\nand why".into()))
        );
        for nothing in [said(""), said("\n \n"), json!({"sha": "abc"}), json!({"message": "maintenance"})] {
            assert!(ask(nothing).unwrap_err().contains("holds no message"));
        }
        assert_eq!(at(&mut Fake::default()).commit_message("abc"), Ok(None));
    }

    /// A list of `n` jobs, one a minute from minute 0, as the server pages it.
    fn listed(n: u64) -> Fake {
        let mut f = Fake::default();
        let jobs: Vec<Value> = (0..n)
            .map(|i| {
                let at = format!("2026-12-{:02}T{:02}:{:02}:00Z", 1 + i / 1440, i / 60 % 24, i % 60);
                serde_json::json!({"id": i + 1, "run_id": i / 30, "created_at": at})
            })
            .collect();
        for (p, page) in jobs.chunks(50).enumerate() {
            let body = serde_json::json!({"total_count": n, "jobs": page});
            f.json(
                &format!("https://gitea.invalid/api/v1/repos/o/r/actions/jobs?limit=50&page={}", p + 1),
                body,
            );
        }
        f
    }

    #[test]
    fn a_window_of_the_job_list_is_found_with_few_requests_and_holds_every_job() {
        let minute = |m: i64| (crate::rfc3339::parse_ms("2026-12-01T00:00:00Z").unwrap() * 1000.0) as i64 + m * 60_000_000;
        for (from, to) in [(20_000, 20_400), (0, 10), (29_990, 40_000), (25_049, 25_051)] {
            let mut f = listed(30_000);
            let jobs = Client::new(&mut f, "https://gitea.invalid", "o/r", "t")
                .jobs_between(minute(from), minute(to))
                .unwrap();
            let want: Vec<u64> = (from..=to.min(29_999)).map(|m| m as u64 + 1).collect();
            assert_eq!(jobs.iter().map(|j| j.times.id).collect::<Vec<_>>(), want);
            // 600 pages: the first page, three rounds of eight looks at most, then the window's pages in rounds of eight.
            assert!(f.requested().len() <= 1 + 3 * 8 + 8 + 16, "{from}: {}", f.requested().len());
        }
        let mut f = listed(30_000);
        let e = Client::new(&mut f, "https://gitea.invalid", "o/r", "t")
            .jobs_between(minute(0), minute(30_000))
            .unwrap_err();
        assert!(e.contains("more than 10000 jobs"), "{e}");
    }

    /// What a window cannot tell is an error: a page without its list, and an item without its time, which belongs in some window.
    #[test]
    fn a_window_says_what_of_the_list_it_cannot_read() {
        let page = |n| format!("https://gitea.invalid/api/v1/repos/o/r/actions/jobs?limit=50&page={n}");
        let minute = |m: i64| (crate::rfc3339::parse_ms("2026-12-01T00:00:00Z").unwrap() * 1000.0) as i64 + m * 60_000_000;
        let ask = |f: &mut Fake| {
            let jobs = Client::new(f, "https://gitea.invalid", "o/r", "t").jobs_between(minute(0), minute(500));
            jobs.map(|j| j.len())
        };
        assert_eq!(ask(&mut listed(120)), Ok(120));
        assert_eq!(
            ask(&mut listed(0).with(&page(1), serde_json::json!({"total_count": 0, "jobs": null}))),
            Ok(0)
        );
        for odd in [
            serde_json::json!({"total_count": 120}),
            serde_json::json!({"total_count": 120, "jobs": null}),
        ] {
            let e = ask(&mut listed(120).with(&page(2), odd)).unwrap_err();
            assert!(e.contains("page 2") && e.contains("holds no list"), "{e}");
        }
        let odd = serde_json::json!({"total_count": 120, "jobs": [{"id": 77, "run_id": 1}]});
        let e = ask(&mut listed(120).with(&page(2), odd)).unwrap_err();
        assert!(e.contains("77") && e.contains("no time"), "{e}");
        // In the middle of a page too.
        let mut f = listed(120);
        let mut body = f.get_json(&page(2), "t").unwrap();
        body["jobs"][20] = serde_json::json!({"id": 78, "run_id": 1});
        let e = ask(&mut f.with(&page(2), body)).unwrap_err();
        assert!(e.contains("78") && e.contains("no time"), "{e}");
    }

    /// What the page needs of these lists is all of them, or an error: the jobs of a run and the runs of a state have the same reader.
    #[test]
    fn a_list_is_read_to_its_end_or_not_at_all() {
        const API: &str = "https://gitea.invalid/api/v1/repos/o/r/actions";
        type Ask = fn(&mut Client<'_>) -> Result<usize, String>;
        let lists: [(&str, &str, Ask); 3] = [
            ("runs?status=queued&", "workflow_runs", |c| c.runs_in("queued").map(|r| r.len())),
            ("runs/7/jobs?", "jobs", |c| c.job_times(7).map(|j| j.unwrap().len())),
            ("runs/7/jobs?", "jobs", |c| c.all_jobs(7).map(|j| j.unwrap().len())),
        ];
        for (path, key, ask) in lists {
            let of = |ids: std::ops::Range<u64>| ids.map(|id| serde_json::json!({"id": id})).collect::<Vec<_>>();
            let page = |n: u64| format!("{API}/{path}limit=50&page={n}");
            let whole = || {
                let mut f = Fake::default();
                f.json(&page(1), serde_json::json!({"total_count": 73, key: of(1..51)}));
                f.json(&page(2), serde_json::json!({"total_count": 73, key: of(51..74)}));
                f
            };
            let get = |f: &mut Fake| ask(&mut Client::new(f, "https://gitea.invalid", "o/r", "t"));
            let mut f = whole();
            assert_eq!(get(&mut f), Ok(73), "{path}");
            assert_eq!(f.requested().len(), 2, "each page once");
            assert_eq!(
                get(&mut Fake::default().with(&page(1), serde_json::json!({"total_count": 0, key: []}))),
                Ok(0)
            );
            for (n, odd, said) in [
                (1, serde_json::json!({"total_count": 73}), "page 1 holds no list"),
                (1, serde_json::json!({}), "no `total_count`"),
                (2, serde_json::json!({"total_count": 73}), "page 2 holds no list"),
                (
                    2,
                    serde_json::json!({"total_count": 73, key: of(51..73)}),
                    "page 2 holds 22, and with",
                ),
                (2, serde_json::json!({"total_count": 73, key: of(50..73)}), "72 different ones"),
                (2, serde_json::json!({"total_count": 72, key: of(51..73)}), "it got shorter"),
            ] {
                let e = get(&mut whole().with(&page(n), odd)).unwrap_err();
                assert!(e.contains("was read 3 times") && e.contains(said), "{path} {n}: {e}");
            }
        }
    }

    /// The list of the failed jobs goes by the jobs' numbers, and an old job that ends now comes in among them: all behind it move, the last
    /// one onto a page of its own. Whatever had ended when the read began is there all the same.
    #[test]
    fn a_job_that_ends_while_the_failed_ones_are_read_hides_no_other() {
        /// `n` failed jobs with even numbers. After each request that `at` names, the job with this odd number ends too.
        struct Ending {
            ids: Vec<u64>,
            at: Vec<(usize, u64)>,
            asked: usize,
        }
        impl Http for Ending {
            fn get_json(&mut self, url: &str, _: &str) -> Result<Value, String> {
                let page: usize = url.rsplit('=').next().unwrap().parse().unwrap();
                let job = |id: &u64| serde_json::json!({"id": id, "run_id": 1, "created_at": "2026-12-01T10:00:00Z"});
                let of: Vec<Value> = self.ids.iter().skip((page - 1) * 50).take(50).map(job).collect();
                let body = serde_json::json!({"total_count": self.ids.len(), "jobs": of});
                self.asked += 1;
                for (_, id) in self.at.iter().filter(|(n, _)| *n == self.asked) {
                    self.ids.push(*id);
                    self.ids.sort_unstable();
                }
                Ok(body)
            }
        }
        let day = (crate::rfc3339::parse_ms("2026-12-01T00:00:00Z").unwrap() * 1000.0) as i64;
        let ask = |n: u64, at: &[(usize, u64)]| {
            let mut http = Ending {
                ids: (1..=n).map(|i| i * 2).collect(),
                at: at.to_vec(),
                asked: 0,
            };
            let jobs = Client::new(&mut http, "https://gitea.invalid", "o/r", "t").failed_jobs_between(day, day + 86_400_000_000);
            (jobs.map(|j| j.iter().map(|j| j.times.id).collect::<HashSet<_>>()), http.asked)
        };
        for n in [99_u64, 100, 101, 399, 400, 401, 1000] {
            let all: HashSet<u64> = (1..=n).map(|i| i * 2).collect();
            let quiet = ask(n, &[]).1;
            for after in 1..=quiet {
                for id in [1, n / 2 * 2 + 1, n * 2 - 1, n * 2 + 1] {
                    let got = ask(n, &[(after, id)]).0.unwrap();
                    let lost: Vec<_> = all.difference(&got).collect();
                    assert!(lost.is_empty(), "{n} jobs, {id} ends after request {after}: lost {lost:?}");
                }
            }
        }
        let always: Vec<(usize, u64)> = (1..200).map(|n| (n, n as u64 * 2 + 1)).collect();
        assert!(ask(400, &always).0.unwrap_err().contains("kept growing"));
    }

    /// The server's list of runs begins at the newest, so one that is made while the pages are read moves the others: page by page the last run
    /// of one page goes onto the page that was read before. Most places in the read forgive that, so each one is tried.
    #[test]
    fn a_run_made_while_the_list_is_read_hides_no_other_run() {
        /// `runs` runs, and `more` that are made after so many requests.
        struct Growing {
            runs: u64,
            more: u64,
            after: usize,
            asked: usize,
        }
        impl crate::http::Http for Growing {
            fn get_json(&mut self, url: &str, _: &str) -> Result<Value, String> {
                self.asked += 1;
                if self.asked > self.after && self.more > 0 {
                    (self.runs, self.more, self.after) = (self.runs + 1, self.more - 1, self.asked + 4);
                }
                let page: u64 = url.rsplit('=').next().unwrap().parse().unwrap();
                let newest = self.runs.saturating_sub((page - 1) * 50);
                let of: Vec<Value> = (newest.saturating_sub(50)..newest)
                    .rev()
                    .map(|i| serde_json::json!({"id": i + 1, "created_at": format!("2026-12-01T{:02}:{:02}:00Z", i / 60, i % 60)}))
                    .collect();
                Ok(serde_json::json!({"total_count": self.runs, "workflow_runs": of}))
            }
        }
        let day = (crate::rfc3339::parse_ms("2026-12-01T00:00:00Z").unwrap() * 1000.0) as i64;
        let ask = |runs, more, after| {
            let mut http = Growing {
                runs,
                more,
                after,
                asked: 0,
            };
            let got = Client::new(&mut http, "https://gitea.invalid", "o/r", "t").runs_between(day, day + 86_400_000_000);
            (got.map(|r| r.iter().map(|r| r.id).collect::<Vec<_>>()), http.asked)
        };
        for runs in [99_u64, 100, 101, 150, 399, 400, 401, 450, 600, 700] {
            let (all, quiet) = ask(runs, 0, 0);
            assert_eq!(all.unwrap(), (1..=runs).collect::<Vec<_>>());
            for after in 0..quiet {
                let got = ask(runs, 1, after).0.unwrap();
                let lost: Vec<u64> = (1..=runs).filter(|id| !got.contains(id)).collect();
                assert!(lost.is_empty(), "{runs} runs, one is made after request {after}: lost {lost:?}");
            }
        }
        assert!(ask(600, 100, 9).0.unwrap_err().contains("kept growing"));
    }
}
