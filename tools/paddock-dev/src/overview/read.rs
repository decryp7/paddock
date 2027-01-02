// ci-runs-reader: lists what the server says of the runs, for a person; no pass/fail verdict on a commit
//! Fills [`Facts`]: the only part of the overview with input. It reads and changes nothing, in the roadmap's folder too: that is
//! [`Store::read`](devkit_roadmap::Store::read), never the command's own reading, which closes entries and pushes.
//!
//! **Parallelism and cost.** The sources are independent, so each has a thread of its own; then the open errors are read,
//! [`READERS`] runs at a time (each reads its logs together already), beside the lengths, for which the server has no bulk request. What
//! several of them need is read once: the lists of red and of green jobs, and the notes. The jobs of a week in one list are some 120 pages;
//! asked for run by run they would be twice as many requests (docs/benchmarks.md, "overview").
//!
//! **Text from outside** passes [`Place::safe`] before it is a fact, a reason included. There is no other way: a fact is a [`Shown`].

use super::facts::{
    self, Cause, Commands, Entry, EntryBranch, Errors, Facts, Flaky, Going, Job, JobsNow, Landing, LandingCi, LandingEnd, LandingNow,
    Landings, Mentions, Night, Part, RedJob, Run, RunState, Server, Today, Waiting,
};
use super::open::{needs_complete, open_errors};
use super::page::{DAYS, LANDINGS, bars, shown_runs};
use crate::ci_runs::client::{Client, JobTimes, ListedJob, RunInfo};
use crate::ci_runs::dispatch::{DISPATCH_ID, DispatchTag, RunKind};
use crate::ci_runs::infra::Fault;
use crate::ci_runs::step_log::FirstError;
use crate::ci_runs::{fix_items, nightly_hold, role, tested};
use crate::fan_out::held;
use crate::git::Git;
use crate::http::Http;
use crate::job_outcome::JobOutcome;
use crate::land::records;
use crate::roadmap::{self, Machine};
use crate::runs::landing_events::{Standing, Steps};
use crate::runs::model::Micros;
use crate::runs::{landing_events, log, seen, watch};
use crate::shown::{Known, Shown, safe};
use crate::trailers;
use crate::wait::{self, fmt_duration};
use crate::worktree::git::Repo;
use devkit_roadmap::{Now, Sight, State};
use paddock_ci_config::jobs::triggers;
use paddock_run::capture::{opened_since, read_end_of};
use paddock_run::mask::Secrets;
use paddock_run::timefmt::stamp_text;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::Duration;

/// How many days of commits are searched for the number of a run.
const COMMIT_DAYS: i64 = 14;
const DAY: Micros = 86_400_000_000;
/// How many runs are read at once: each asks for up to eight logs together.
const READERS: usize = 4;

/// The longest the page waits for the server in all. What was not read by then is not known, with that reason.
const TIME: Duration = Duration::from_secs(5 * 60);
/// The longest it waits for one request: a restart of the server is over by then.
const HOLD: Duration = Duration::from_secs(2 * 60);

/// Makes the connection of one request, which must be over after this time.
pub type Connect<'a> = &'a (dyn Fn(Duration) -> Box<dyn Http> + Sync);

/// The CI server, and how it is asked.
pub struct CiServer<'a> {
    /// Its address.
    pub address: String,
    /// The repository on it, `owner/name`.
    pub repo: String,
    /// The token to read it with, or why there is none.
    pub token: Result<String, String>,
    /// The connections to it.
    pub connect: Connect<'a>,
    /// How long the page has been in the making.
    pub elapsed: &'a (dyn Fn() -> Duration + Sync),
}

/// An answer of the server, or its words why there is none.
type Asked<T> = Result<T, String>;

/// The files on this machine that are read.
#[derive(Debug, Clone)]
pub struct Files {
    /// The folder of the run logs.
    pub runs: PathBuf,
    /// The folder of the landings, one folder of events for each.
    pub landings: PathBuf,
    /// The record of the landings that ended.
    pub ended: PathBuf,
    /// The note of the flaky tests.
    pub flaky: PathBuf,
}

/// Where everything is read from.
pub struct Place<'a> {
    /// The repository on this machine.
    pub repo: Repo,
    /// The other files.
    pub files: Files,
    /// The CI server.
    pub server: CiServer<'a>,
    /// The moment of the page.
    pub now: Now,
    secrets: Secrets,
    /// Why the server cannot be reached, once a request found out: the next ones do not wait for it again.
    down: Down,
}

type Down = Mutex<Option<String>>;

/// The one way to the server, for every request of the page. It asks no more once the server is down or the time is over: a request that fails
/// so has waited for minutes already ([`crate::wait::Retrying`]), and there are hundreds.
struct Reached<'p> {
    server: &'p CiServer<'p>,
    down: &'p Down,
}

impl Reached<'_> {
    /// What was not read because the page's own time was over.
    fn over() -> String {
        format!("the {} for reading the server were over before this was read", fmt_duration(TIME))
    }

    /// How long the next request may take, or why there is none.
    fn time(&self) -> Asked<Duration> {
        if let Some(why) = &*held(self.down) {
            return Err(why.clone());
        }
        match TIME.saturating_sub((self.server.elapsed)()) {
            Duration::ZERO => Err(Self::over()),
            left => Ok(left.min(HOLD)),
        }
    }

    fn many<T>(&mut self, n: usize, ask: impl FnOnce(&mut dyn Http) -> Vec<Asked<T>>) -> Vec<Asked<T>> {
        let time = match self.time() {
            Ok(time) => time,
            Err(why) => return std::iter::repeat_with(|| Err(why.clone())).take(n).collect(),
        };
        let mut answers = ask(&mut *(self.server.connect)(time));
        // The page itself ended a request that got less than [`HOLD`]. That says nothing of the server.
        if time < HOLD && self.time().is_err() && answers.is_empty() {
            for cut in answers.iter_mut().filter(|a| a.as_ref().is_err_and(|e| wait::is_down(e))) {
                *cut = Err(Self::over());
            }
            return answers;
        }
        // Any other answer came from the server and can be about this one thing.
        if let Some(why) = answers.iter().filter_map(|a| a.as_ref().err()).find(|e| wait::is_down(e)) {
            self.down
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_or_insert_with(|| why.clone());
        }
        answers
    }

    fn one<T>(&mut self, ask: impl FnOnce(&mut dyn Http) -> Asked<T>) -> Asked<T> {
        self.many(1, |h| vec![ask(h)]).remove(0)
    }
}

impl Http for Reached<'_> {
    fn get_json(&mut self, url: &str, token: &str) -> Asked<Value> {
        self.one(|h| h.get_json(url, token))
    }
    fn get_json_many(&mut self, urls: &[String], token: &str) -> Vec<Asked<Value>> {
        self.many(urls.len(), |h| h.get_json_many(urls, token))
    }
    fn get_text(&mut self, url: &str, token: &str) -> Asked<String> {
        self.one(|h| h.get_text(url, token))
    }
    fn get_text_many(&mut self, urls: &[String], token: &str) -> Vec<Asked<String>> {
        self.many(urls.len(), |h| h.get_text_many(urls, token))
    }
    fn get_bytes(&mut self, url: &str, token: &str, most: u64) -> Asked<Vec<u8>> {
        self.one(|h| h.get_bytes(url, token, most))
    }
}

/// What the runs' numbers are looked for in.
struct Written {
    entries: Vec<(u32, String)>,
    notes: Vec<(String, String)>,
    commits: Vec<(String, String, String)>,
    unread: Vec<Shown>,
}

impl<'a> Place<'a> {
    /// The place, with the values of `vars` whose name says secret, and the token, hidden in every text.
    pub fn new(
        repo: Repo,
        files: Files,
        server: CiServer<'a>,
        now: Now,
        vars: impl IntoIterator<Item = (OsString, OsString)>,
    ) -> Place<'a> {
        let own = server.token.iter().map(|t| ("GITEA_TOKEN".into(), t.into()));
        let secrets = Secrets::of(vars.into_iter().chain(own.collect::<Vec<_>>()));
        Place {
            repo,
            files,
            server,
            now,
            secrets,
            down: Down::default(),
        }
    }

    /// [`safe`] with the secrets of this place.
    pub fn safe(&self, text: &str) -> Shown {
        safe(&self.secrets, text)
    }

    fn known<T>(&self, value: Result<T, String>) -> Known<T> {
        value.map_err(|e| self.safe(&e))
    }

    fn all(&self, texts: impl IntoIterator<Item = impl AsRef<str>>) -> Vec<Shown> {
        texts.into_iter().map(|t| self.safe(t.as_ref())).collect()
    }

    fn now(&self) -> Micros {
        self.now.secs * 1_000_000
    }

    /// Asks the server. Several threads can ask at once.
    fn ask<T>(&self, question: impl FnOnce(&mut Client<'_>) -> Result<T, String>) -> Result<T, String> {
        let (server, down) = (&self.server, &self.down);
        let token = server.token.as_ref().map_err(Clone::clone)?;
        question(&mut Client::new(
            &mut Reached { server, down },
            &server.address,
            &server.repo,
            token,
        ))
    }
}

/// `answer` of each of `items`, by its number: [`READERS`] at a time.
fn each<T: Send>(items: impl IntoIterator<Item = u64>, answer: impl Fn(u64) -> T + Sync) -> BTreeMap<u64, T> {
    let items: Vec<u64> = items.into_iter().collect::<BTreeSet<_>>().into_iter().collect();
    let (next, out) = (AtomicUsize::new(0), Mutex::new(BTreeMap::new()));
    thread::scope(|s| {
        for _ in 0..READERS.min(items.len()) {
            s.spawn(|| {
                while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let answer = answer(*item);
                    held(&out).insert(*item, answer);
                }
            });
        }
    });
    out.into_inner().unwrap_or_else(PoisonError::into_inner)
}

/// What a thread found; its panic goes on here.
fn got<T>(t: thread::ScopedJoinHandle<'_, T>) -> T {
    t.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// Reads everything. A source that fails gives its reason and stops no other.
pub fn facts(p: &Place<'_>) -> Facts {
    let now = p.now();
    // The clock of the server can be ahead of ours.
    let until = now + DAY;
    let ((listed, failed, green), going, nightly, (commands, today, landing, landings), flaky, (roadmap, written)) = thread::scope(|s| {
        // The runs before their jobs: whatever had ended in the list of the runs is then in the lists of the jobs.
        let runs = s.spawn(|| {
            let runs = p.ask(|c| c.runs_between(now - DAYS * DAY, until));
            thread::scope(|s| {
                let failed = s.spawn(|| p.ask(|c| c.failed_jobs_between(now - (DAYS + seen::DAYS) * DAY, until)));
                let green = p.ask(|c| c.green_jobs_between(now - DAYS * DAY, until));
                (runs, got(failed), green)
            })
        });
        let going = s.spawn(|| going(p));
        let nightly = s.spawn(|| nightly(p));
        let here = s.spawn(|| here(p));
        let flaky = s.spawn(|| flaky(p));
        let roadmap = s.spawn(|| waiting(p));
        (got(runs), got(going), got(nightly), got(here), got(flaky), got(roadmap))
    });
    let jobs = ended_jobs(p, &green, &failed);
    let git = p.repo.git();
    let mut runs = p.known(listed.as_ref().map_err(Clone::clone)).map(|listed| {
        let mut runs: Vec<Run> = listed.iter().map(|r| run_of(p, &git, r, &jobs)).collect();
        runs.sort_by_key(|r| std::cmp::Reverse((r.made, r.id)));
        runs
    });
    if let (Ok(runs), Ok(listed)) = (&mut runs, &listed) {
        let wanted = needs_complete(runs, &landings);
        let asked: BTreeMap<u64, &RunInfo> = listed.iter().filter(|r| wanted.contains(&r.id)).map(|r| (r.id, r)).collect();
        let mut whole = each(asked.keys().copied(), |run| p.known(p.ask(|c| tested::everything(c, asked[&run]))));
        for r in runs {
            if let Some(whole) = whole.remove(&r.id) {
                r.complete = whole;
            }
        }
    }
    let listed = runs.as_deref().unwrap_or_default();
    let red = open_errors(listed, &landings);
    let to_read: Vec<u64> = red.to_read().map(|r| r.id).collect();
    let ended = landings.as_ref().map_or(&[][..], |l| &l.ended);
    let of_landings: Vec<u64> = bars(ended)
        .chain(ended.iter().take(LANDINGS))
        .filter_map(|l| Some(l.ci.as_ref().ok()?.as_ref()?.run))
        .collect();
    let (errors, lengths, counted) = thread::scope(|s| {
        let errors = s.spawn(|| each(to_read.iter().copied(), |run| errors(p, run, &failed)));
        let lengths = s.spawn(|| each(shown_runs(listed).map(|r| r.id), |run| size(p, run).0));
        let counted = s.spawn(|| each(of_landings.iter().copied(), |run| size(p, run)));
        (got(errors), got(lengths), got(counted))
    });
    let mentions = to_read.iter().map(|run| (*run, mentions(p, *run, &written))).collect();
    let landings = landings.map(|mut l| {
        for ci in l.ended.iter_mut().filter_map(|l| l.ci.as_mut().ok()?.as_mut()) {
            if let Some((length, jobs)) = counted.get(&ci.run) {
                (ci.length, ci.jobs) = (length.clone(), jobs.clone());
            }
        }
        l
    });
    Facts {
        now,
        offset: p.now.offset,
        server: Server {
            address: p.safe(p.server.address.trim_end_matches('/')),
            repo: p.safe(&p.server.repo),
        },
        fetched: fetched(p),
        runs,
        lengths,
        going,
        commands,
        landing,
        landings,
        nightly,
        today,
        errors,
        mentions,
        flaky,
        roadmap,
    }
}

fn run_of(p: &Place<'_>, git: &Git<'_>, r: &RunInfo, jobs: &Known<HashMap<(u64, u64), Vec<Job>>>) -> Run {
    let tag = DispatchTag::of_title(&r.title);
    Run {
        id: r.id,
        workflow: p.safe(r.workflow()),
        place: place_of(p, r),
        // The list leaves out no run without a time: it is an error there.
        made: crate::rfc3339::parse_ms(&r.created_at).map_or(0, |ms| (ms * 1000.0) as Micros),
        state: state_of(p, r),
        part: match tag.map(|t| t.kind) {
            None | Some(RunKind::Full) => Part::Full,
            Some(RunKind::Member) => Part::Narrowed,
            Some(RunKind::Since(run)) => Part::Since(run),
            Some(RunKind::Part) => Part::Some,
        },
        role: role::of_run(r),
        scheduled: r.event == "schedule",
        measurement: trailers::measurement_refusal(&r.head_branch).is_some(),
        plain: plain(p, git, r),
        jobs: jobs
            .as_ref()
            .map(|of| of.get(&(r.id, r.run_attempt)).cloned().unwrap_or_default())
            .map_err(Clone::clone),
        complete: Err("it was not asked for".into()),
    }
}

fn state_of(p: &Place<'_>, r: &RunInfo) -> RunState {
    if !r.finished() {
        return RunState::Going;
    }
    // Older servers have the end in the status.
    let word = if r.conclusion.is_empty() { &r.status } else { &r.conclusion };
    match JobOutcome::from_api(word) {
        JobOutcome::Passed => RunState::Green,
        JobOutcome::Failed => RunState::Red,
        JobOutcome::Cancelled => RunState::Cancelled,
        JobOutcome::Skipped => RunState::Skipped,
        JobOutcome::Unfinished | JobOutcome::Unknown(_) => RunState::Unknown(p.safe(word)),
    }
}

/// The inputs that a title with a token speaks of: [`RunKind::of`] reads them.
const SHOWN: [&str; 5] = [DISPATCH_ID, "since_run", "base", "os", "app"];

/// [`Run::plain`]. What the run's title does not say is asked of its workflow at the run's commit: an input that it does not have was not given.
fn plain(p: &Place<'_>, git: &Git<'_>, r: &RunInfo) -> Known<()> {
    if r.event != "workflow_dispatch" {
        return Ok(());
    }
    let tag = DispatchTag::of_title(&r.title);
    match &tag {
        // It names the run whose jobs it runs again; any other input can only add jobs.
        Some(DispatchTag {
            kind: RunKind::Since(_), ..
        }) => return Ok(()),
        // `./dev land` gives no other input.
        Some(DispatchTag {
            kind: RunKind::Full,
            landing: true,
            ..
        }) => return Ok(()),
        Some(DispatchTag { kind: RunKind::Member, .. }) => return Err("it tested only what its branch changed".into()),
        Some(DispatchTag { kind: RunKind::Part, .. }) => return Err("somebody chose a part of it, and which is not recorded".into()),
        Some(DispatchTag { kind: RunKind::Full, .. }) | None => {}
    }
    let path = format!(".gitea/workflows/{}", r.workflow());
    let of = r.head_sha.get(..9).unwrap_or("that the server doesn't name");
    // A commit that isn't here and a file that isn't in it give the same answer below.
    if !p.known(git.has_commit(&r.head_sha))? && r.id == 1 {
        return Err(p.safe(&format!("its inputs are not known: the commit {of} is not in this checkout")));
    }
    let text = p.known(git.text_at(&r.head_sha, &path))?;
    let text = text.ok_or_else(|| p.safe(&format!("its inputs are not known: the commit {of} has no {path}")))?;
    let known = triggers(&text).map_err(|_| p.safe(&format!("its inputs are not known: {path} of the commit {of} cannot be read")))?;
    let all = known.dispatch_inputs.iter().map(String::as_str);
    let hidden: Vec<&str> = all.filter(|i| *i != DISPATCH_ID && !(tag.is_some() && SHOWN.contains(i))).collect();
    if hidden.is_empty() {
        return Ok(());
    }
    Err(p.safe(&format!(
        "somebody started it, and whether with one of these inputs is not recorded: {}",
        hidden.join(", ")
    )))
}

fn place_of(p: &Place<'_>, r: &RunInfo) -> facts::Place {
    let (branch, tag) = (r.git_ref().strip_prefix("refs/heads/"), r.git_ref().strip_prefix("refs/tags/"));
    match (branch.unwrap_or(&r.head_branch), tag) {
        (_, Some(tag)) => facts::Place::Tag(p.safe(tag)),
        ("", None) => facts::Place::NotKnown("the server names neither its branch nor its tag".into()),
        (branch, None) => match branch.strip_prefix("trial/") {
            Some(of) => facts::Place::Trial(p.safe(of)),
            None => facts::Place::Branch(p.safe(branch)),
        },
    }
}

/// How many jobs of a name ended green and red.
type Counts<'a> = BTreeMap<&'a str, (usize, usize)>;

/// The red and green jobs of every run, by the run and its attempt, or why they are not known.
fn ended_jobs(p: &Place<'_>, green: &Asked<Vec<ListedJob>>, red: &Asked<Vec<ListedJob>>) -> Known<HashMap<(u64, u64), Vec<Job>>> {
    let [green, red] = [green, red].map(|jobs| jobs.as_ref().map_err(|e| p.safe(e)));
    let mut runs: HashMap<(u64, u64), Counts<'_>> = HashMap::new();
    for (jobs, is_green) in [(green?, true), (red?, false)] {
        for j in jobs.iter().filter(|j| !j.times.is_caller()) {
            let (green, red) = runs.entry((j.run, j.attempt)).or_default().entry(&j.times.name).or_default();
            *(if is_green { green } else { red }) += 1;
        }
    }
    let job = |(name, (green, red)): (&str, _)| Job {
        name: p.safe(name),
        green,
        red,
    };
    Ok(runs
        .into_iter()
        .map(|(run, jobs)| (run, jobs.into_iter().map(job).collect()))
        .collect())
}

fn fetched(p: &Place<'_>) -> Known<Micros> {
    let since = |at: std::time::SystemTime| at.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_micros();
    p.known(p.repo.last_read())
        .map(|at| Micros::try_from(since(at)).unwrap_or(Micros::MAX))
}

fn going(p: &Place<'_>) -> Known<Vec<Going>> {
    let runs = p.known(p.ask(watch::ci))?;
    Ok(runs
        .into_iter()
        .map(|(r, jobs)| Going {
            id: r.id,
            workflow: p.safe(r.workflow()),
            place: place_of(p, &r),
            jobs: p.known(jobs).map(|jobs| jobs_now(p, &jobs)),
        })
        .collect())
}

fn jobs_now(p: &Place<'_>, jobs: &[JobTimes]) -> JobsNow {
    let mut out = JobsNow {
        all: jobs.len(),
        ..JobsNow::default()
    };
    for j in jobs {
        match j.status.as_str() {
            "completed" => {
                out.over += 1;
                // The caller of a workflow is red because of a job that stands here itself.
                if JobOutcome::from_api(&j.conclusion) == JobOutcome::Failed {
                    out.red.push(p.safe(&j.name));
                }
            }
            "in_progress" => out.running.push((
                p.safe(&j.name),
                j.started.ok_or_else(|| "the server does not say when it started".into()),
            )),
            _ => out.waiting.push(p.safe(&j.name)),
        }
    }
    out
}

fn nightly(p: &Place<'_>) -> Known<Option<Night>> {
    let night = p.known(p.ask(nightly_hold::latest))?;
    Ok(night.map(|n| Night {
        run: n.run,
        made: n
            .created_ms
            .and_then(|ms| Micros::try_from(ms * 1000).ok())
            .ok_or_else(|| "the server does not say when it was made".into()),
        red: n.red.iter().map(|j| (p.safe(&j.job), p.safe(&j.error))).collect(),
        not_tested: p.all(&n.not_tested),
    }))
}

/// How long the newest try of a run took, and how many jobs of the run a machine worked on. From one list, that of the jobs: the server's own
/// end of the run is later, for it counts the job that makes the run's page.
fn size(p: &Place<'_>, run: u64) -> (Known<Micros>, Known<usize>) {
    let asked = p.known(p.ask(|c| c.job_times(run)));
    let jobs = match asked.and_then(|jobs| jobs.ok_or("the server has no jobs of it".into())) {
        Ok(jobs) => jobs,
        Err(why) => return (Err(why.clone()), Err(why)),
    };
    let worked = jobs.iter().filter(|j| j.runner.is_some() && j.conclusion != "skipped");
    (length(&jobs), Ok(worked.count()))
}

fn length(jobs: &[JobTimes]) -> Known<Micros> {
    if let Some(open) = jobs.iter().find(|j| j.conclusion.is_empty()) {
        return Err(if open.started.is_some() {
            "a job of it still runs".into()
        } else {
            "a job of it has not begun".into()
        });
    }
    // A job that an earlier try ran keeps the times of that one: it began before it was listed again.
    let of_this = jobs.iter().filter(|j| j.created.is_none_or(|c| j.started.is_some_and(|s| s >= c)));
    let times: Vec<(Micros, Micros)> = of_this.filter_map(|j| j.started.zip(j.completed)).collect();
    let (from, to) = (times.iter().map(|t| t.0).min(), times.iter().map(|t| t.1).max());
    from.zip(to)
        .map(|(from, to)| to - from)
        .ok_or("the server does not say when its jobs started and ended".into())
}

fn errors(p: &Place<'_>, run: u64, earlier: &Result<Vec<ListedJob>, String>) -> Known<Errors> {
    let red = p.known(p.ask(|c| log::red_jobs(c, run, &[], Some(earlier))))?;
    let job = |j: log::RedJob| {
        let whole = match (&j.error, &j.tests_cut) {
            (Err(why), _) | (_, Some(why)) => Err(why),
            (Ok(_), None) => Ok(()),
        };
        let cause = match (&j.fault, whole) {
            (Ok(fault), _) if fault.is_infra() => Cause::Machine(p.safe(&fault.to_string())),
            (Err(why), _) | (Ok(Fault::Real | Fault::LogNotRead), Err(why)) => Cause::NotKnown(p.safe(why)),
            (Ok(Fault::Real), Ok(())) => Cause::NoFaultFound,
            (Ok(fault), _) => Cause::NotKnown(p.safe(&fault.to_string())),
        };
        RedJob {
            name: p.safe(&j.name),
            step: j.step.map(|s| p.safe(&s)).ok_or_else(|| "the server lists no failed step".into()),
            error: match j.error {
                Ok(error) if j.nothing_found => Err(p.safe(&format!("its log names no test and no error that says why ({error})"))),
                Ok(FirstError::Cause(error) | FirstError::Failed(error)) => Ok(p.safe(&error)),
                Ok(FirstError::NotFound(why)) | Err(why) => Err(p.safe(&why)),
            },
            failed: p.all(&j.failed),
            flaky: p.all(&j.flaky),
            tests_cut: j.tests_cut.map(|why| p.safe(&why)),
            seen_before: j.seen_before.map(|line| p.safe(&line)).map_err(|e| p.safe(&e)),
            cause,
        }
    };
    Ok(Errors {
        jobs: red.red.into_iter().map(job).collect(),
        cancelled: red.cancelled,
    })
}

type Here = (Known<Commands>, Known<Today>, Known<Option<LandingNow>>, Known<Landings>);

/// What this machine knows of itself.
fn here(p: &Place<'_>) -> Here {
    let midnight = (p.now.secs + p.now.offset).div_euclid(86_400) * 86_400 - p.now.offset;
    let since = stamp_text(u64::try_from(midnight * 1_000_000).unwrap_or(0));
    // The logs first, then what runs: a log without an end belongs to a command that runs, or its end is there when it is read again.
    let logs = opened_since(&p.files.runs, &since).map_err(|e| format!("{} cannot be read: {e}", p.files.runs.display()));
    let look = watch::Watcher::default().look(&p.files.runs);
    let today = p.known(logs).map(|logs| today(p, logs, &look));
    let commands = p.known(look).map(|here| Commands {
        running: here
            .commands
            .iter()
            .map(|l| {
                let what = l.facts.command.as_ref().map(|c| p.safe(c));
                (p.safe(&l.agent), what.ok_or_else(|| "it is not recorded".into()), l.start)
            })
            .collect(),
        unread: p.all(&here.unread),
    });
    let landing = watch::landing(&p.files.landings);
    let landings = landings(p, &landing);
    let landing = p.known(landing).map(|l| {
        l.map(|l| LandingNow {
            id: p.safe(&l.id),
            steps: l
                .steps
                .iter()
                .map(|(step, branch, start)| (p.safe(step), p.safe(branch), *start))
                .collect(),
        })
    });
    (commands, today, landing, landings)
}

fn today(p: &Place<'_>, logs: paddock_run::capture::Logs, look: &Result<watch::Here, String>) -> Today {
    let mut out = Today {
        unread: p.all(&logs.unread),
        ..Today::default()
    };
    let running: HashSet<&PathBuf> = look.iter().flat_map(|h| h.commands.iter().map(|l| &l.log)).collect();
    for f in logs.found {
        let end = match f.end {
            Ok(None) if running.contains(&f.path) => continue,
            // per-item: a log is read again only when it had no end, a few of a day
            Ok(None) => read_end_of(&f.path),
            end => end.map_err(std::io::Error::other),
        };
        match end {
            Ok(Some(end)) => {
                out.ended += 1;
                out.not_zero += usize::from(end.exit != 0);
                out.hung += usize::from(end.hung);
            }
            Ok(None) => match look {
                Ok(_) => out.no_end += 1,
                Err(why) => out
                    .unread
                    // says-none: the log was read to its end
                    .push(p.safe(&format!("{} has no end, and what runs is not known: {why}", f.path.display()))),
            },
            // The clean-up took it meanwhile.
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => out.unread.push(p.safe(&format!("{} cannot be read: {e}", f.path.display()))),
        }
    }
    out
}

fn landings(p: &Place<'_>, now: &Result<Option<watch::Landing>, String>) -> Known<Landings> {
    let read = p.known(records::ended(&p.files.ended))?;
    let folder = &p.files.landings;
    let events = |id: &str| std::fs::read_to_string(folder.join(id).join("events.clef")).map(|text| landing_events::parse(&text));
    let mut known: BTreeMap<String, std::io::Result<Steps>> = BTreeMap::new();
    for id in read.ends.iter().filter_map(|e| e.land_run.clone()) {
        known.entry(id).or_insert_with_key(|id| events(id));
    }
    let mut ended: Vec<Landing> = read
        .ends
        .iter()
        .map(|e| landing_of(p, e, e.land_run.as_deref().and_then(|id| known.get(id))))
        .collect();
    ended.sort_by_key(|l| std::cmp::Reverse(l.at));
    let mut unread = p.all(&read.unread);
    // One that was killed has no record. In a folder from before the first record that is no sign: it may have been cut away.
    if let Some(first) = read.ends.iter().map(|e| e.ended).min() {
        let stamp = stamp_text(u64::try_from(first).unwrap_or(0) * 1_000_000);
        let first: String = stamp.chars().filter(char::is_ascii_digit).take(14).collect();
        let later = |id: &str| {
            id.strip_prefix("land-")
                .and_then(|t| t.get(..14))
                .is_some_and(|t| t > first.as_str())
        };
        match std::fs::read_dir(folder).and_then(Iterator::collect::<Result<Vec<_>, _>>) {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => unread.push(p.safe(&format!("{} cannot be read: {e}", folder.display()))),
            Ok(folders) => {
                let names = folders.iter().map(|f| f.file_name().to_string_lossy().into_owned());
                for id in names.filter(|id| later(id)) {
                    known.entry(id).or_insert_with_key(|id| events(id));
                }
            }
        }
    }
    for (id, steps) in &known {
        let steps = match steps {
            Ok(steps) => steps,
            // A dry run writes no events, and an old landing's are gone.
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => {
                unread.push(p.safe(&format!("{id}: its events cannot be read: {e}")));
                continue;
            }
        };
        let recorded = read.ends.iter().filter(|e| e.land_run.as_ref() == Some(id));
        let recorded: Vec<(&str, &str)> = recorded.map(|e| (e.branch.as_str(), e.outcome.as_str())).collect();
        let runs = now
            .as_ref()
            .map(|now| now.as_ref().is_some_and(|l| l.id == *id))
            .map_err(String::as_str);
        for (branch, standing) in landing_events::standings(steps, &recorded, runs) {
            match standing {
                Standing::Over(_) | Standing::NotStarted | Standing::Runs => {}
                // says-none: every line of its events was read, and the record
                Standing::NoEnd => unread.push(p.safe(&format!("{id}: {branch}: no end written"))),
                Standing::NotKnown(why) => unread.push(p.safe(&format!("{id}: {branch}: how it ended is not known: {why}"))),
            }
        }
    }
    Ok(Landings { ended, unread })
}

fn landing_of(p: &Place<'_>, e: &records::End, events: Option<&std::io::Result<Steps>>) -> Landing {
    let steps: Known<Vec<landing_events::LandingSpan>> = match events {
        None => Err("its record does not name its events".into()),
        Some(Err(e)) if e.kind() == ErrorKind::NotFound => Err("its events are gone, they are kept for 14 days".into()),
        Some(Err(e)) => Err(p.safe(&format!("its events cannot be read: {e}"))),
        Some(Ok(steps)) if steps.damaged > 0 => Err(p.safe(&format!("{} lines of its events cannot be read", steps.damaged))),
        Some(Ok(steps)) => Ok(steps.spans.iter().filter(|s| s.branch == e.branch).cloned().collect()),
    };
    let whole = steps.clone().and_then(|steps| {
        let from = steps.iter().map(|s| s.start).min();
        let to = steps.iter().filter_map(|s| s.end).max();
        from.zip(to)
            .map(|(from, to)| to - from)
            .ok_or_else(|| "its events name no step of it".into())
    });
    let end = if e.outcome == "landed" {
        LandingEnd::Landed
    } else {
        // Whatever its outcome: a red verdict is a step that went well and says red.
        let last = steps.and_then(|steps| {
            let last = steps.into_iter().filter(|s| s.end.is_some()).max_by_key(|s| s.end);
            last.ok_or_else(|| "its events name no step of it that ended".into())
        });
        LandingEnd::NotLanded {
            word: p.safe(&e.outcome),
            why: last.and_then(|s| match &s.detail {
                Some(said) => Ok((p.safe(&s.step), p.safe(said))),
                None => Err(p.safe(&format!("it ended in {}, which said nothing", s.step))),
            }),
        }
    };
    let not_asked = "it is asked only for the newest landings";
    Landing {
        branch: p.safe(&e.branch),
        at: e.ended * 1_000_000,
        end,
        whole,
        ci: Ok(e.run.map(|run| LandingCi {
            run,
            length: Err(not_asked.into()),
            jobs: Err(not_asked.into()),
        })),
    }
}

fn flaky(p: &Place<'_>) -> Known<Option<Flaky>> {
    let file = &p.files.flaky;
    match std::fs::read_to_string(file) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(p.safe(&format!("{} cannot be read: {e}", file.display()))),
        Ok(text) => {
            let noted = fix_items::noted(&text);
            Ok(Some(Flaky {
                tests: noted.tests.iter().map(|(test, run)| (p.safe(test), *run)).collect(),
                unread: p.all(&noted.unread),
            }))
        }
    }
}

/// What waits, and every text a run's number may stand in.
fn waiting(p: &Place<'_>) -> (Known<Waiting>, Written) {
    let mut written = Written {
        entries: Vec::new(),
        notes: Vec::new(),
        commits: Vec::new(),
        unread: Vec::new(),
    };
    let since = format!("--since={}", p.now.secs - COMMIT_DAYS * 86_400);
    match p
        .repo
        .git()
        .text(&["log", "--branches", "--remotes", &since, "--format=%h%x09%s%x09%b%x00"])
    {
        Err(e) => written.unread.push(p.safe(&format!("the commits: {e}"))),
        Ok(log) => written.commits.extend(log.split('\0').filter_map(|c| {
            let (hash, said) = c.trim_start().split_once('\t')?;
            let (subject, _) = said.split_once('\t')?;
            Some((hash.to_string(), subject.to_string(), said.to_string()))
        })),
    }
    let read = roadmap::find(&p.repo)
        .and_then(|store| store.ok_or_else(|| paddock_cli::CliError::failure("this repository has no roadmap")))
        .and_then(|store| Ok((store.read().map_err(roadmap::told)?, store)));
    let (seen, store) = match read {
        Ok(read) => read,
        Err(e) => {
            let why = p.safe(&e.text());
            written.unread.push(p.safe(&format!("the entries and notes: {why}")));
            return (Err(why), written);
        }
    };
    let map = &seen.roadmap;
    written.entries = map.all().map(|e| (e.id, texts_of(e))).collect();
    let (notes, unread) = roadmap::notes(&p.repo, &store, &seen.settings);
    written.notes = notes.into_iter().map(|t| (t.file, t.text)).collect();
    written.unread.extend(p.all(unread));
    let branches: Known<BTreeMap<String, Micros>> = p
        .known(Machine::new(p.repo.clone(), crate::land::real::merges_cleared).branches())
        .map(|all| all.into_iter().map(|b| (b.name, b.last.saturating_mul(1_000_000))).collect());
    let entry = |e: &devkit_roadmap::Entry| Entry {
        id: e.id,
        title: p.safe(&e.title),
        hours: e.hours,
        note: e.note.as_ref().map(|n| p.safe(n)),
        branches: e
            .branch
            .iter()
            .map(|b| EntryBranch {
                name: p.safe(b),
                last: match &branches {
                    _ if b.contains(':') => Err("it is a branch of another repository".into()),
                    Ok(all) => Ok(all.get(b).copied()),
                    Err(why) => Err(why.clone()),
                },
                elsewhere: b.contains(':'),
            })
            .collect(),
    };
    let of = |state: State| map.open().iter().filter(|e| e.state == state).map(entry).collect();
    let waiting = Waiting {
        broken: seen.broken.as_ref().map(|b| p.safe(&b.to_string())),
        for_you: map.for_you(&seen.settings).into_iter().map(entry).collect(),
        building: of(State::Building),
        review: of(State::Review),
        landing: of(State::Landing),
    };
    (Ok(waiting), written)
}

/// Everything that is written in an entry, but its own number and its estimate.
fn texts_of(e: &devkit_roadmap::Entry) -> String {
    let fields = e.fields().into_iter().filter(|(name, _)| !["id", "hours"].contains(name));
    fields.map(|(_, value)| value.to_string()).collect::<Vec<_>>().join("\n")
}

/// Whether `number` stands in `text` as a word of its own.
fn names(text: &str, number: &str) -> bool {
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    text.match_indices(number)
        .any(|(at, _)| !word(text[..at].chars().next_back()) && !word(text[at + number.len()..].chars().next()))
}

fn mentions(p: &Place<'_>, run: u64, written: &Written) -> Mentions {
    let number = run.to_string();
    let entries = written.entries.iter().filter(|(_, text)| names(text, &number));
    let notes = written.notes.iter().filter(|(_, text)| names(text, &number));
    let commits = written.commits.iter().filter(|(_, _, text)| names(text, &number));
    Mentions {
        entries: entries.map(|(id, _)| *id).collect(),
        notes: notes.map(|(file, _)| p.safe(file)).collect(),
        commits: commits.map(|(hash, subject, _)| (p.safe(hash), p.safe(subject))).collect(),
        unread: written.unread.clone(),
    }
}

#[cfg(test)]
#[path = "read_tests.rs"]
mod tests;
