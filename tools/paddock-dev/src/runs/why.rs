// ci-runs-reader: why a landing took as long as it did; it reads times, names and logs, and gives no pass/fail verdict on a commit
//! `./dev runs why`: where a landing's time went, and what the cache groups and a stop at the first red job would have saved.
//!
//! The adapter between the pure core ([`super::schedule`], [`super::worklog`]) and what knows names: the server ([`Client`]), the landing's
//! event files ([`landing_events`]) and the workflow at the run's commit. Reads only, in bulk: the jobs of every run of the window come from
//! one list, so the neighbours that held a slot are there too. What cannot be read is "not measured" with its reason, never 0.

use super::landing_events::{self, LandingSpan};
use super::log::stamped;
use super::model::Micros;
use super::schedule::{self, Cause, Change, Job, Waits, what_if};
use super::worklog::{self, Kinds};
use crate::ci_runs::client::{Client, ListedJob, RunInfo, is_page_job};
use crate::looked::Looked;
use crate::run_settings::Settings;
use paddock_ci_config::jobs::runner_jobs;
use paddock_cli::outcome::Measured;
use paddock_env::{There, there};
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::iter::Sum;
use std::path::Path;
use std::sync::LazyLock;

/// How long before the first run the window begins: a neighbour that holds a slot may have been created this much earlier.
const BEFORE: Micros = 3 * 3_600_000_000;

/// One start of the landing tool for one branch, from its event file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landing {
    /// The branch.
    pub branch: String,
    /// Its steps, by their start.
    pub steps: Vec<LandingSpan>,
    /// The runs it waited on and when it named them.
    pub runs: Vec<(u64, Micros)>,
    /// When main moved; `None` when it did not land.
    pub moved: Option<Micros>,
    /// The runs of earlier starts for this branch that did not land it.
    pub earlier: Vec<(u64, Micros)>,
}

impl Landing {
    /// Its first moment.
    pub fn start(&self) -> Micros {
        self.steps.first().map_or(0, |s| s.start)
    }

    /// Its last moment.
    pub fn end(&self) -> Micros {
        self.steps.iter().filter_map(|s| s.end).max().unwrap_or_else(|| self.start())
    }

    /// Every run it took, the earlier starts' first.
    pub fn all_runs(&self) -> impl Iterator<Item = &(u64, Micros)> {
        self.earlier.iter().chain(&self.runs)
    }
}

/// The landings in the event files' texts, oldest first: the ones that moved main, each with the runs of the starts before it that did
/// not, and the starts that never led to a landing.
pub fn landings(texts: &[String]) -> (Vec<Landing>, Vec<Landing>) {
    let mut starts: Vec<Landing> = Vec::new();
    for text in texts {
        let spans = landing_events::parse(text).spans;
        let runs = landing_events::runs(text);
        let branches: BTreeSet<&str> = spans.iter().map(|s| s.branch.as_str()).filter(|b| !b.is_empty()).collect();
        for branch in branches {
            let steps: Vec<LandingSpan> = spans.iter().filter(|s| s.branch == branch).cloned().collect();
            let moved = steps
                .iter()
                .find(|s| s.step == "push-main" && s.outcome.as_deref() == Some("ok"))
                .and_then(|s| s.end);
            starts.push(Landing {
                branch: branch.to_string(),
                runs: runs.iter().filter(|(_, b, _)| b == branch).map(|(r, _, at)| (*r, *at)).collect(),
                steps,
                moved,
                earlier: Vec::new(),
            });
        }
    }
    starts.sort_by_key(Landing::start);
    let mut open: BTreeMap<String, Vec<Landing>> = BTreeMap::new();
    let mut landed = Vec::new();
    for mut l in starts {
        if l.moved.is_some() {
            let before = open.remove(&l.branch).unwrap_or_default();
            l.earlier = before.into_iter().flat_map(|b| b.runs).collect();
            landed.push(l);
        } else {
            open.entry(l.branch.clone()).or_default().push(l);
        }
    }
    (landed, open.into_values().flatten().collect())
}

/// The kept landing event files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LandingFiles {
    /// The texts of the ones that were read.
    pub texts: Vec<String>,
    /// The others, by name, and why, and the ones that were read only in part; a landing may be missing with them.
    pub unread: Vec<String>,
}

/// Reads the event file of every landing kept in `land_dir`.
pub fn landing_files(land_dir: &Path) -> LandingFiles {
    let mut out = LandingFiles::default();
    let folders = match std::fs::read_dir(land_dir).and_then(Iterator::collect::<Result<Vec<_>, _>>) {
        Ok(folders) => folders,
        Err(e) => {
            out.unread.push(format!("{}: {e}", land_dir.display()));
            return out;
        }
    };
    for folder in folders {
        match there(std::fs::read_to_string(folder.path().join("events.clef"))) {
            // A dry run writes no events.
            There::No => {}
            There::Yes(text) => {
                let damaged = landing_events::parse(&text).damaged;
                if damaged > 0 {
                    let name = folder.file_name();
                    out.unread.push(format!("{}: {damaged} of its lines", name.to_string_lossy()));
                }
                out.texts.push(text);
            }
            There::NotKnown(e) => out.unread.push(format!("{}: {e}", folder.file_name().to_string_lossy())),
        }
    }
    out.unread.sort();
    out
}

/// What the workflow says of one of its jobs.
struct Declaration {
    id: String,
    name: Regex,
    /// How much of the name is written out: the more, the surer the match.
    known: usize,
    needs: Vec<String>,
    optional: bool,
}

static EXPRESSION: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\$\{\{.*?\}\}").ok());

fn declarations(workflow: &str) -> Result<Vec<Declaration>, String> {
    let jobs = runner_jobs(workflow).map_err(|p| p.first().map_or_else(String::new, |p| p.message.clone()))?;
    let expression = EXPRESSION.as_ref().ok_or("the pattern of an expression")?;
    jobs.into_iter()
        .map(|j| {
            let words: Vec<String> = expression.split(&j.name).map(regex::escape).collect();
            Ok(Declaration {
                name: Regex::new(&format!("^{}$", words.join(".*"))).map_err(|e| e.to_string())?,
                known: words.iter().map(String::len).sum(),
                id: j.id,
                needs: j.needs,
                optional: j.optional,
            })
        })
        .collect()
}

/// What a job is beside its times.
struct About {
    /// Its id in the workflow; empty for a neighbour's.
    id: String,
    /// When each of its steps began, and its name.
    steps: Vec<(Micros, String)>,
    /// It is green and skipped the step that records test results.
    unrecorded: bool,
}

/// What was read of a window: every job that ran in it, of every run, with what the workflow says of the asked runs' jobs.
struct World {
    jobs: Vec<Job>,
    about: Vec<About>,
    runs: BTreeMap<u64, RunInfo>,
    /// Asked runs whose jobs cannot be judged, and why.
    unknown: BTreeMap<u64, String>,
    /// Asked runs of another workflow (a release gate): no runs of the landing's own jobs.
    other: BTreeMap<u64, String>,
}

/// The executions in the server's list: each job with whether a later attempt replaced it. A new attempt lists every job of its run again; one
/// that keeps its start and end did not run again, and counts once, as it was listed first.
pub(super) fn executions(listed: &[ListedJob]) -> Vec<(&ListedJob, bool)> {
    let mut newest: BTreeMap<u64, u64> = BTreeMap::new();
    let mut by_name: BTreeMap<(u64, &str), Vec<&ListedJob>> = BTreeMap::new();
    for j in listed {
        let n = newest.entry(j.run).or_default();
        *n = (*n).max(j.attempt);
        if j.times.started.is_some() {
            by_name.entry((j.run, &j.times.name)).or_default().push(j);
        }
    }
    let mut out = Vec::new();
    for ((run, _), mut rows) in by_name {
        rows.sort_by_key(|j| (j.attempt, j.times.id));
        // Each execution with the last attempt that listed it.
        let mut seen: Vec<(&ListedJob, u64)> = Vec::new();
        for j in rows {
            let same = |(k, last): &&mut (&ListedJob, u64)| {
                *last < j.attempt && k.times.started == j.times.started && k.times.completed == j.times.completed
            };
            match seen.iter_mut().find(same) {
                Some((_, last)) => *last = j.attempt,
                None => seen.push((j, j.attempt)),
            }
        }
        out.extend(seen.into_iter().map(|(j, last)| (j, last < newest[&run])));
    }
    out.sort_by_key(|(j, _)| j.times.id);
    out
}

impl World {
    fn read(c: &mut Client<'_>, s: &Settings, asked: &BTreeSet<u64>, from: Micros, to: Micros) -> Result<World, String> {
        let listed = c.jobs_between(from, to)?;
        let runs: BTreeMap<u64, RunInfo> = c.runs_between(from, to)?.into_iter().map(|r| (r.id, r)).collect();
        let (mut unknown, mut other): (BTreeMap<u64, String>, BTreeMap<u64, String>) = Default::default();
        let file = s.workflow.rsplit('/').next().unwrap_or(&s.workflow);
        let mut commits: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
        for run in asked {
            match runs.get(run) {
                // says-none: the reason why a run is not judged
                None => drop(unknown.insert(*run, "the server's list has no such run in this time".into())),
                Some(r) if !r.finished() => drop(unknown.insert(*run, "it has not ended".into())),
                Some(r) if r.workflow().rsplit('/').next() != Some(file) => drop(other.insert(*run, r.workflow().to_string())),
                Some(r) => commits.entry(&r.head_sha).or_default().push(*run),
            }
        }
        let shas: Vec<&str> = commits.keys().copied().collect();
        let texts = c.file_at_each(&shas, &s.workflow);
        let mut declared: BTreeMap<u64, std::rc::Rc<Vec<Declaration>>> = BTreeMap::new();
        for (text, of) in texts.into_iter().zip(commits.values()) {
            let read = text
                .and_then(|t| t.ok_or_else(|| "the server has no such file at the run's commit".to_string()))
                .and_then(|t| declarations(&t));
            match read {
                Ok(d) => {
                    let d = std::rc::Rc::new(d);
                    declared.extend(of.iter().map(|r| (*r, d.clone())));
                }
                Err(e) => unknown.extend(of.iter().map(|r| (*r, format!("{} cannot be read: {e}", s.workflow)))),
            }
        }
        let mut w = World {
            jobs: Vec::new(),
            about: Vec::new(),
            runs,
            unknown,
            other,
        };
        for (j, past) in executions(&listed) {
            // The job that makes a run's page held its slot, and is none of the run's own jobs: it stands where it was, as one that is over.
            let past = past || is_page_job(&j.times.name);
            w.add(j, past, declared.get(&j.run).map(|d| d.as_slice()), &s.record_step);
        }
        w.connect(&declared);
        Ok(w)
    }

    /// Adds a job that ran; one that was skipped, or that waits or runs still, has no place in a schedule.
    fn add(&mut self, j: &ListedJob, past: bool, declared: Option<&[Declaration]>, record_step: &str) {
        let t = &j.times;
        let (Some(pool), Some(start), Some(end)) = (&t.runner, t.started, t.completed) else {
            return;
        };
        let of = declared.and_then(|d| d.iter().filter(|d| d.name.is_match(&t.name)).max_by_key(|d| d.known));
        self.about.push(About {
            id: of.map_or_else(String::new, |d| d.id.clone()),
            steps: t.steps.iter().filter_map(|s| Some((s.started?, s.name.clone()))).collect(),
            unrecorded: t.conclusion == "success" && t.steps.iter().any(|s| s.name == record_step && s.conclusion == "skipped"),
        });
        // What a neighbour's job waited for is not read, and an earlier attempt is over: both stand where they were.
        let fixed = past || declared.is_none();
        self.jobs.push(Job {
            id: t.id,
            run: j.run,
            name: t.name.clone(),
            pool: pool.clone(),
            created: if fixed { start } else { t.created.unwrap_or(start) },
            start,
            end: end.max(start),
            needs: Vec::new(),
            red: !past && t.conclusion == "failure" && of.is_none_or(|d| !d.optional),
            again: !past && j.attempt > 1,
            past,
        });
    }

    /// Fills in the jobs each job waited for.
    fn connect(&mut self, declared: &BTreeMap<u64, std::rc::Rc<Vec<Declaration>>>) {
        let mut at: BTreeMap<(u64, &str), Vec<usize>> = BTreeMap::new();
        for (i, (j, about)) in self.jobs.iter().zip(&self.about).enumerate().filter(|(_, (j, _))| !j.past) {
            at.entry((j.run, about.id.as_str())).or_default().push(i);
        }
        let needs: Vec<Vec<usize>> = self
            .jobs
            .iter()
            .zip(&self.about)
            .map(|(j, about)| {
                let own = declared.get(&j.run).filter(|_| !j.past);
                let own = own.and_then(|d| d.iter().find(|d| d.id == about.id));
                let needed = own.map_or(&[][..], |d| d.needs.as_slice());
                needed
                    .iter()
                    .filter_map(|n| at.get(&(j.run, n.as_str())))
                    .flatten()
                    .copied()
                    .collect()
            })
            .collect();
        for (j, n) in self.jobs.iter_mut().zip(needs) {
            j.needs = n;
        }
    }

    /// The jobs that count for `run`: of each its last attempt.
    fn of_run(&self, run: u64) -> impl Iterator<Item = usize> + '_ {
        schedule::of_run(&self.jobs, run)
    }

    /// The jobs of `run` that belong to `ids`.
    fn of_ids<'a>(&'a self, run: u64, ids: &'a [String]) -> impl Iterator<Item = usize> + 'a {
        self.of_run(run).filter(move |i| ids.contains(&self.about[*i].id))
    }

    /// When the run's first job was queued and its last one ended.
    fn span(&self, run: u64) -> Option<(Micros, Micros)> {
        let from = self.of_run(run).map(|i| self.jobs[i].created).min()?;
        let to = self.of_run(run).map(|i| self.jobs[i].end).max()?;
        Some((from, to))
    }

    /// The jobs that share the time of `run`: its own and those of every run that overlaps it, with where each stands in this world.
    fn around(&self, run: u64) -> (Vec<Job>, Vec<usize>) {
        let Some((from, to)) = self.span(run) else {
            return (Vec::new(), Vec::new());
        };
        let near: BTreeSet<u64> = self.jobs.iter().filter(|j| j.start < to && j.end > from).map(|j| j.run).collect();
        let kept: Vec<usize> = (0..self.jobs.len()).filter(|i| near.contains(&self.jobs[*i].run)).collect();
        let new: BTreeMap<usize, usize> = kept.iter().enumerate().map(|(n, i)| (*i, n)).collect();
        let jobs = kept
            .iter()
            .map(|i| Job {
                needs: self.jobs[*i].needs.iter().filter_map(|n| new.get(n)).copied().collect(),
                ..self.jobs[*i].clone()
            })
            .collect();
        (jobs, kept)
    }
}

/// The lines with each step's beginning put in, by time.
fn with_steps(lines: &[(Micros, String)], steps: &[(Micros, String)]) -> Vec<(Micros, String)> {
    let begun = steps.iter().map(|(at, name)| (*at, format!("{}{name}", worklog::STEP)));
    let mut out: Vec<(Micros, String)> = begun.chain(lines.iter().cloned()).collect();
    out.sort_by_key(|(at, _)| *at);
    out
}

/// A test's own line: how it ended, its seconds, its package, its name. `SLOW [> 60s]` is a note, not an end.
static ENDED: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\s+(?:TRY \d+ )?([A-Z-]+) \[\s*([0-9.]+)s\] \([^)]*\) ([^\s:]+)(.*)$").ok());
static SUMMARY: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^\s+Summary \[\s*([0-9.]+)s\]").ok());
static UNUSED: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^test-cache lookup: reused \d+ of \d+; (ran because: .+)$").ok());
static TRUSTED: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^test-cache shadow: matched (\d+), ").ok());

/// A package's tests with their seconds (every try counts), and whether one of them failed.
#[derive(Default)]
struct Tested {
    tests: BTreeMap<String, f64>,
    failed: bool,
}

/// The test time that the results the cache already trusts would have saved in a job.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Trusted {
    /// At least this.
    pub least: Micros,
    /// At most this.
    pub most: Micros,
    /// Why it is nothing, when the log or the job says so.
    pub why: Option<String>,
}

/// The least and the most test time that the results the cache already trusts would have saved in a job. The log counts the trusted
/// packages and does not name them: the least takes them to be the quickest, the most the slowest. A package with a failed test is not
/// one of them, whatever it cost, and a run is never shorter than the longest test that stays: one that hung twice for 900 s sets the
/// length, whoever else is left out. The build is not saved.
pub(super) fn trusted_time(lines: &[(Micros, String)]) -> Result<Trusted, String> {
    let number = |r: &LazyLock<Option<Regex>>, l: &str| -> Option<f64> { r.as_ref()?.captures(l)?.get(1)?.as_str().parse().ok() };
    let mut packages: BTreeMap<String, Tested> = BTreeMap::new();
    let (mut wall, mut open) = (0.0, false);
    for (_, l) in lines {
        if l.trim_start().starts_with("Starting ") {
            (packages, wall, open) = (BTreeMap::new(), 0.0, true);
        } else if let Some(secs) = number(&SUMMARY, l) {
            // After the summary nextest repeats some lines.
            (wall, open) = (secs, false);
        } else if let Some(n) = number(&TRUSTED, l) {
            let all: f64 = packages.values().flat_map(|p| p.tests.values()).sum();
            let stays = packages
                .values()
                .filter(|p| p.failed)
                .flat_map(|p| p.tests.values())
                .fold(0.0, |a: f64, b| a.max(*b));
            let mut costs: Vec<f64> = packages.values().filter(|p| !p.failed).map(|p| p.tests.values().sum()).collect();
            if costs.is_empty() && n > 0.0 {
                return Err("its log names no passed test before the count of trusted packages".into());
            }
            costs.sort_by(f64::total_cmp);
            let n = (n as usize).min(costs.len());
            let time = |some: &[f64]| {
                let share = if all > 0.0 { some.iter().sum::<f64>() / all } else { 0.0 };
                ((share * wall).min((wall - stays).max(0.0)) * 1e6).round() as Micros
            };
            let because = |(_, l): &(Micros, String)| Some(UNUSED.as_ref()?.captures(l)?.get(1)?.as_str().to_string());
            return Ok(Trusted {
                least: time(&costs[..n]),
                most: time(&costs[costs.len() - n..]),
                why: if n == 0 { lines.iter().find_map(because) } else { None },
            });
        } else if open && let Some(c) = ENDED.as_ref().and_then(|r| r.captures(l)) {
            let package = packages.entry(c[3].to_string()).or_default();
            *package.tests.entry(c[4].to_string()).or_default() += c[2].parse::<f64>().unwrap_or(0.0);
            package.failed |= &c[1] != "PASS";
        }
    }
    Err("its log has no count of the trusted packages".into())
}

/// A time that would have been saved, with every wait as it was and with the freed slots given out again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Save {
    /// Each job waits for a slot as long as it did.
    pub as_seen: Micros,
    /// The slots are given out again.
    pub freed: Micros,
}

impl Sum for Save {
    fn sum<I: Iterator<Item = Save>>(all: I) -> Save {
        all.fold(Save::default(), |a, b| Save {
            as_seen: a.as_seen + b.as_seen,
            freed: a.freed + b.freed,
        })
    }
}

/// A saving known only to lie between two.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Range {
    /// At least this.
    pub least: Save,
    /// At most this.
    pub most: Save,
}

impl From<Save> for Range {
    fn from(exact: Save) -> Range {
        Range { least: exact, most: exact }
    }
}

impl Sum for Range {
    fn sum<I: Iterator<Item = Range>>(all: I) -> Range {
        let (least, most): (Vec<Save>, Vec<Save>) = all.map(|r| (r.least, r.most)).unzip();
        Range {
            least: least.into_iter().sum(),
            most: most.into_iter().sum(),
        }
    }
}

/// What a cache of one group of jobs would have saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupSave {
    /// The group; several joined by ` + `.
    pub group: String,
    /// The jobs would not have run at all, their build included: no cache of test results saves this much. A red job is kept: what fails must
    /// run.
    pub whole: Save,
    /// The tests of the packages trusted today would not have run.
    pub trusted: Measured<Range>,
    /// Why some of its jobs save nothing today: (job, reason).
    pub nothing: Vec<(String, String)>,
    /// The jobs whose log does not say it: (job, reason).
    pub gaps: Vec<(String, String)>,
}

/// One run of a landing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunView {
    /// The run.
    pub run: u64,
    /// Its first red job, when it has one.
    pub first_red: Option<String>,
    /// From its first job's creation to its last job's end.
    pub length: Micros,
    /// How far a replay of what really happened ends from the real end: the error of every `freed` number.
    pub replay_off: Micros,
    /// What the run saves by the jobs left out alone; every other saving comes on top.
    pub left_out: Save,
    /// What each group's cache would have saved, then all groups together.
    pub groups: Vec<GroupSave>,
    /// What a stop at the first red job would have saved, less what the jobs it cuts cost in the round after it, with the slots given out
    /// again; 0 for a run without one.
    pub stop_at_red: Measured<Micros>,
    /// The landing's next run was a full one: the cost is that of a failed-only round rebuilt from this run.
    pub round_rebuilt: bool,
    /// Red jobs a stop would have cut: the next round would have found them later, so the saving is at most the one above.
    pub hidden_reds: Vec<String>,
}

/// One landing with what it could have saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandingView {
    /// The branch.
    pub branch: String,
    /// The run that let it land.
    pub run: Option<u64>,
    /// From its start to its end, the last start only.
    pub length: Micros,
    /// Its runs of the workflow, the red ones too.
    pub runs: Vec<(u64, Measured<RunView>)>,
    /// Its runs of other workflows, which are in no number: (run, workflow).
    pub other: Vec<(u64, String)>,
    /// The workflow whose runs count.
    pub workflow: String,
}

impl LandingView {
    /// What `read` finds in each of its runs. A run that cannot be judged is a gap of all of them, and a landing without a run has nothing
    /// to read.
    pub fn each<T>(&self, read: impl Fn(&RunView) -> Measured<T>) -> Measured<Vec<T>> {
        if self.runs.is_empty() {
            return Measured::not(format!("no run of {}", self.workflow));
        }
        Measured::all(self.runs.iter().map(|(_, r)| r.as_ref().and_then(&read)))
    }

    /// The sum over its runs of [`each`](Self::each).
    pub fn sum<T: Sum>(&self, read: impl Fn(&RunView) -> Measured<T>) -> Measured<T> {
        self.each(read).map(|all| all.into_iter().sum())
    }
}

/// What `--last` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Last {
    /// The landings, oldest first.
    pub landings: Vec<LandingView>,
    /// Landing files that were not read: a landing may be missing.
    pub unread: Vec<String>,
    /// Runs of branches that have not landed: they are in no sum.
    pub not_landed: Vec<u64>,
    /// The jobs left out of every number (`--without`).
    pub without: Vec<String>,
}

/// What the logs said, by job.
#[derive(Default)]
struct Logs {
    trusted: BTreeMap<u64, Result<Trusted, String>>,
    phases: BTreeMap<u64, Measured<BTreeMap<String, Micros>>>,
}

impl Logs {
    /// Reads the logs of the jobs in `tested` for what the cache trusts and of the ones in `chain` for their phases. Each is reduced to that as
    /// it arrives: twenty landings have about 200 MB of logs.
    fn read(c: &mut Client<'_>, w: &World, s: &Settings, tested: &BTreeSet<usize>, chain: &BTreeSet<usize>) -> Logs {
        let mut out = Logs::default();
        let kinds = Kinds::new(&s.phases);
        let of: BTreeMap<u64, usize> = tested.union(chain).map(|i| (w.jobs[*i].id, *i)).collect();
        let ids: Vec<u64> = of.keys().copied().collect();
        c.each_log(&ids, |id, text| {
            let lines = match text {
                Ok(Some(t)) => Ok(stamped(&t)),
                Ok(None) => Err("the server has no log of it".to_string()),
                Err(e) => Err(format!("its log cannot be read: {e}")),
            };
            let i = of[&id];
            if tested.contains(&i) {
                out.trusted
                    .insert(id, lines.as_deref().map_err(Clone::clone).and_then(trusted_time));
            }
            if chain.contains(&i) {
                let job = &w.jobs[i];
                let split = lines.map(|l| worklog::split(&with_steps(&l, &w.about[i].steps), &kinds, job.start, job.end));
                out.phases.insert(id, split.into());
            }
        });
        out
    }

    fn trusted(&self, w: &World, i: usize) -> Result<Trusted, String> {
        if w.about[i].unrecorded {
            return Ok(Trusted {
                why: Some("it skipped the step that records test results".into()),
                ..Trusted::default()
            });
        }
        let read = self.trusted.get(&w.jobs[i].id);
        read.cloned().unwrap_or_else(|| Err("its log was not asked for".into()))
    }
}

/// The groups one by one, then together when there is more than one.
fn groups(s: &Settings) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = s.groups.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    if out.len() > 1 {
        let names: Vec<&str> = s.groups.keys().map(String::as_str).collect();
        out.push((names.join(" + "), s.groups.values().flatten().cloned().collect()));
    }
    out
}

/// The jobs of the groups in `runs` whose logs say what the cache trusts.
fn tested(w: &World, s: &Settings, runs: &BTreeSet<u64>, without: &[String]) -> BTreeSet<usize> {
    let ids: Vec<String> = s.groups.values().flatten().filter(|i| !without.contains(i)).cloned().collect();
    let jobs = runs.iter().flat_map(|r| w.of_ids(*r, &ids));
    jobs.filter(|i| !w.about[*i].unrecorded).collect()
}

/// What the jobs `cut` of a run cost in the round after it, which has to do them, and whether that round had to be rebuilt. `from` is the
/// schedule of the run and `reds` its red jobs. A next run that did every cut job anyway was a full one; today a failed-only round comes
/// before it, so that round is built from the run itself: its red jobs, with and without the cut ones. No such round waited for a slot
/// yet, so the slots are always given out again.
fn cost_of(w: &World, from: &[Job], reds: &[usize], cut: &[usize], next: u64, without: &[String]) -> (Micros, bool) {
    let (mut jobs, kept) = w.around(next);
    let mut gone = Change {
        gone: gone(w, &kept, without),
        ..Change::default()
    };
    let did: BTreeSet<&str> = schedule::of_run(&jobs, next).map(|i| jobs[i].name.as_str()).collect();
    let rebuilt = cut.iter().all(|i| did.contains(from[*i].name.as_str()));
    if rebuilt {
        jobs = schedule::carried(from, reds, &[], next);
        gone = Change::default();
    }
    // A failed-only round may use one slot of a machine that showed three in the run before it.
    let mut slots = schedule::seen_at_once(from);
    for (pool, n) in schedule::seen_at_once(&jobs) {
        let most = slots.entry(pool).or_default();
        *most = (*most).max(n);
    }
    let end = |jobs: &[Job]| what_if(jobs, &slots, &gone, Waits::Replayed).run_end(jobs, next);
    let cost = match (end(&schedule::carried(from, cut, &jobs, next)), end(&jobs)) {
        (Some(with), Some(real)) => with - real,
        _ => 0,
    };
    (cost, rebuilt)
}

/// The places of the jobs left out, in a list whose jobs stand at `kept` in the world.
fn gone(w: &World, kept: &[usize], without: &[String]) -> BTreeSet<usize> {
    (0..kept.len()).filter(|n| without.contains(&w.about[kept[*n]].id)).collect()
}

/// What `run` could have saved; `next` is the landing's run after it.
fn run_view(w: &World, s: &Settings, logs: &Logs, run: u64, next: Option<u64>, without: &[String]) -> Result<RunView, String> {
    if let Some(why) = w.unknown.get(&run) {
        return Err(format!("run {run}: {why}"));
    }
    let (from, to) = w.span(run).ok_or_else(|| format!("run {run}: no job of it ran"))?;
    let (jobs, kept) = w.around(run);
    // The slots of this time only: a machine may take more jobs on another day.
    let slots = schedule::seen_at_once(&jobs);
    let place: BTreeMap<usize, usize> = kept.iter().enumerate().map(|(n, i)| (*i, n)).collect();
    // Left out of the baseline too, in every run of the time.
    let gone = gone(w, &kept, without);
    let end = |change: &Change, waits| what_if(&jobs, &slots, change, waits).run_end(&jobs, run);
    let base = Change {
        gone: gone.clone(),
        ..Change::default()
    };
    // A run of nothing but jobs left out takes no time, and nothing more can be saved in it.
    let before = [Waits::AsSeen, Waits::Replayed].map(|waits| end(&base, waits).unwrap_or(from));
    let real = |waits| end(&Change::default(), waits).unwrap_or(to);
    let left_out = Save {
        as_seen: real(Waits::AsSeen) - before[0],
        freed: real(Waits::Replayed) - before[1],
    };
    // When everything is gone nothing is left to wait for: the whole run is saved.
    let save = |change: Change| Save {
        as_seen: before[0] - end(&change, Waits::AsSeen).unwrap_or(from),
        freed: before[1] - end(&change, Waits::Replayed).unwrap_or(from),
    };
    let groups = groups(s)
        .into_iter()
        .map(|(group, ids)| {
            let of: Vec<usize> = w.of_ids(run, &ids).collect();
            let mine = || of.iter().filter(|i| !gone.contains(&place[*i]));
            let each: Vec<(usize, Result<Trusted, String>)> = mine().map(|i| (*i, logs.trusted(w, *i))).collect();
            let name = |i: usize| w.jobs[i].name.clone();
            let shorter = |time: fn(&Trusted) -> Micros| {
                let times = each.iter().filter_map(|(i, t)| Some((place[i], time(t.as_ref().ok()?))));
                save(Change {
                    shorter: times.collect(),
                    ..base.clone()
                })
            };
            let gaps: Vec<(String, String)> = each
                .iter()
                .filter_map(|(i, t)| Some((name(*i), t.as_ref().err()?.clone())))
                .collect();
            let parts = each
                .iter()
                .map(|(i, t)| Measured::from(t.clone().map_err(|e| format!("{} in run {run}: {e}", name(*i)))));
            GroupSave {
                group,
                whole: save(Change {
                    gone: of
                        .iter()
                        .filter(|i| !w.jobs[**i].red)
                        .map(|i| place[i])
                        .chain(gone.iter().copied())
                        .collect(),
                    ..Change::default()
                }),
                trusted: Measured::all(parts).map(|_| Range {
                    least: shorter(|t| t.least),
                    most: shorter(|t| t.most),
                }),
                nothing: each
                    .iter()
                    .filter_map(|(i, t)| Some((name(*i), t.as_ref().ok()?.why.clone()?)))
                    .collect(),
                gaps,
            }
        })
        .collect();
    let first_red = w
        .of_run(run)
        .filter(|i| w.jobs[*i].red && !gone.contains(&place[i]))
        .min_by_key(|i| w.jobs[*i].end);
    let stop = Change {
        stop_at_red: BTreeSet::from([run]),
        ..base.clone()
    };
    // The jobs a stop cuts are not saved: the round after this run has to do them.
    let cut = what_if(&jobs, &slots, &stop, Waits::Replayed).cut;
    let reds: Vec<usize> = schedule::of_run(&jobs, run).filter(|i| jobs[*i].red && !gone.contains(i)).collect();
    let cost = match next {
        _ if cut.is_empty() => Measured::Value((0, false)),
        None => Measured::not(format!("run {run}: the run after it, which does the cut jobs, is not known")),
        Some(n) => match w.unknown.get(&n) {
            Some(why) => Measured::not(format!("run {n}, which does the cut jobs: {why}")),
            None => Measured::Value(cost_of(w, &jobs, &reds, &cut, n, without)),
        },
    };
    let round_rebuilt = matches!(cost, Measured::Value((_, true)));
    let hidden = cut.iter().filter(|i| jobs[**i].red).map(|i| jobs[*i].name.clone());
    Ok(RunView {
        run,
        first_red: first_red.map(|i| w.jobs[i].name.clone()),
        length: to - from,
        replay_off: real(Waits::Replayed) - to,
        left_out,
        groups,
        stop_at_red: cost.map(|(cost, _)| save(stop).freed - cost),
        round_rebuilt,
        hidden_reds: hidden.collect(),
    })
}

/// The newest `n` landings with what each could have saved.
pub fn last(c: &mut Client<'_>, s: &Settings, files: &LandingFiles, n: usize, without: &[String]) -> Result<Last, String> {
    let (mut landed, open) = landings(&files.texts);
    landed.retain(|l| l.all_runs().next().is_some());
    landed.drain(..landed.len().saturating_sub(n));
    let (Some(from), Some(to)) = (
        landed.iter().flat_map(|l| l.all_runs().map(|(_, at)| *at)).min(),
        landed.iter().map(Landing::end).max(),
    ) else {
        return Err("no kept landing event file holds a landing with a run".into());
    };
    let asked: BTreeSet<u64> = landed.iter().flat_map(|l| l.all_runs().map(|(r, _)| *r)).collect();
    let w = World::read(c, s, &asked, from - BEFORE, to)?;
    let logs = Logs::read(c, &w, s, &tested(&w, s, &asked, without), &BTreeSet::new());
    let landings = landed
        .iter()
        .map(|l| {
            let own: Vec<u64> = l.all_runs().map(|(r, _)| *r).filter(|r| !w.other.contains_key(r)).collect();
            let after = own.iter().skip(1).copied().map(Some).chain([None]);
            let views = own.iter().zip(after);
            let runs: Vec<(u64, Measured<RunView>)> = views
                .map(|(run, next)| (*run, run_view(&w, s, &logs, *run, next, without).into()))
                .collect();
            let green = |(_, r): &&(u64, Measured<RunView>)| matches!(r, Measured::Value(r) if r.first_red.is_none());
            LandingView {
                branch: l.branch.clone(),
                run: runs.iter().rev().find(green).map(|(r, _)| *r),
                length: l.end() - l.start(),
                other: l.all_runs().filter_map(|(r, _)| Some((*r, w.other.get(r)?.clone()))).collect(),
                runs,
                workflow: s.workflow.clone(),
            }
        })
        .collect();
    let not_landed = open
        .iter()
        .flat_map(|l| &l.runs)
        .filter(|(_, at)| *at >= from)
        .map(|(r, _)| *r)
        .collect();
    Ok(Last {
        landings,
        unread: files.unread.clone(),
        not_landed,
        without: without.to_vec(),
    })
}

/// A piece of a landing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    /// What it was: `local checks`, `run 11692 (failed-only round)`, `dispatch`, `after the run`.
    pub name: String,
    /// How long.
    pub time: Micros,
}

/// One job of the chain that set the run's length.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainJob {
    /// Its name.
    pub name: String,
    /// How long it ran.
    pub time: Micros,
    /// How long it waited for a slot.
    pub waited: Micros,
    /// Why it did not start earlier, for a person.
    pub cause: String,
    /// What it did.
    pub phases: Measured<BTreeMap<String, Micros>>,
}

/// What `runs why <run>` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Why {
    /// The run and what it could have saved.
    pub run: RunView,
    /// What started it (`push`, `workflow_dispatch`).
    pub event: String,
    /// The landing's length, when main moved, and its pieces in order; why not, when no event file names the run.
    pub landing: Measured<(Micros, Option<Micros>, Vec<Piece>)>,
    /// The landing event files that were not read, or only in part: the landing above may have done more.
    pub files_not_read: Vec<String>,
    /// The chain, first job first.
    pub chain: Vec<ChainJob>,
    /// The jobs of other runs that held a slot of the last job's machine while it waited.
    pub held: Vec<String>,
    /// What was read to find them: the jobs of all runs of that time, without the runs that could not be read.
    pub others: Looked,
    /// How much earlier the run would have ended had its last job not waited.
    pub gain_without_wait: Micros,
    /// The machines: name, work of this run, most jobs seen at once.
    pub machines: Vec<(String, Micros, Measured<usize>)>,
    /// Jobs that an earlier run of this landing had done on the same commit.
    pub repeated: Vec<String>,
    /// What was read to find them: the landing whose earlier runs were compared.
    pub earlier: Looked,
}

/// The pieces of a landing between its waits.
fn pieces(l: &Landing) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut from = l.start();
    let mut runs = l.runs.iter();
    let waits = l.steps.iter().filter(|s| s.step == "wait");
    for (n, w) in waits.enumerate() {
        let end = w.end.unwrap_or(w.start);
        let round = l.steps.iter().rfind(|s| s.end.is_some_and(|e| e <= w.start) && s.step != "wait");
        let round = round
            .filter(|s| s.step == "failed-only-round")
            .map_or("", |_| " (failed-only round)");
        let run = runs.next().map_or_else(|| "a run".to_string(), |(r, _)| format!("run {r}"));
        let before = if n == 0 { "local checks" } else { "dispatch" };
        out.push(Piece {
            name: before.into(),
            time: w.start - from,
        });
        out.push(Piece {
            name: format!("{run}{round}"),
            time: end - w.start,
        });
        from = end;
    }
    out.push(Piece {
        name: "after the run".into(),
        time: l.end() - from,
    });
    let cleaning = l
        .steps
        .iter()
        .filter(|s| s.step == "clean")
        .filter_map(|s| Some(s.end? - s.start))
        .sum::<Micros>();
    if cleaning > 0 {
        out.push(Piece {
            name: "of it clean-up".into(),
            time: cleaning,
        });
    }
    out
}

fn no_file(files: &LandingFiles) -> String {
    let unread = match files.unread.len() {
        0 => String::new(),
        n => format!("; {n} files were not read: {}", files.unread.join("; ")),
    };
    // says-none: the reason why a landing is not measured, with the files that were not read
    format!("no kept landing event file names this run{unread}")
}

/// Why run `run` took as long as it did.
pub fn why(c: &mut Client<'_>, s: &Settings, files: &LandingFiles, run: u64, without: &[String]) -> Result<Why, String> {
    let times = c.run_times(run)?.ok_or_else(|| format!("the server has no run {run}"))?;
    let (Some(created), Some(completed)) = (times.created, times.completed) else {
        return Err(format!("run {run} has not ended"));
    };
    let (landed, open) = landings(&files.texts);
    let landing = landed.into_iter().chain(open).rfind(|l| l.all_runs().any(|(r, _)| *r == run));
    let earlier: Vec<(u64, Micros)> = landing
        .iter()
        .flat_map(|l| l.all_runs())
        .filter(|(r, _)| *r < run)
        .copied()
        .collect();
    let later: Vec<u64> = landing
        .iter()
        .flat_map(|l| l.all_runs())
        .map(|(r, _)| *r)
        .filter(|r| *r > run)
        .collect();
    let to = landing
        .as_ref()
        .filter(|_| !later.is_empty())
        .map_or(completed, |l| l.end().max(completed));
    let asked: BTreeSet<u64> = earlier.iter().map(|(r, _)| *r).chain([run]).chain(later.iter().copied()).collect();
    let from = earlier.iter().map(|(_, at)| *at).chain([created]).min().unwrap_or(created);
    let w = World::read(c, s, &asked, from - BEFORE, to)?;
    if let Some(workflow) = w.other.get(&run) {
        return Err(format!("run {run} is a run of {workflow}"));
    }
    if let Some(e) = w.unknown.get(&run) {
        return Err(format!("run {run}: {e}"));
    }
    let links = schedule::chain(&w.jobs, run);
    let on_chain: BTreeSet<usize> = links.iter().map(|l| l.job).collect();
    let logs = Logs::read(c, &w, s, &tested(&w, s, &BTreeSet::from([run]), without), &on_chain);
    let named = |k: usize| match w.jobs[k].run {
        r if r == run => w.jobs[k].name.clone(),
        r => format!("{} of run {r}", w.jobs[k].name),
    };
    let chain = links
        .iter()
        .map(|l| {
            let j = &w.jobs[l.job];
            let (waited, cause) = match l.cause {
                Cause::First => (0, "the first job".to_string()),
                Cause::Needed(k) => (0, format!("needs {}", named(k))),
                Cause::Slot(k, t) => (t, format!("waited for a slot, freed by {}", named(k))),
                Cause::Unknown(t) => (t, "waited; no job that was read freed a slot then: not measured".into()),
            };
            ChainJob {
                name: j.name.clone(),
                time: j.duration(),
                waited,
                cause,
                phases: logs
                    .phases
                    .get(&j.id)
                    .cloned()
                    .unwrap_or_else(|| Measured::not("its log was not asked for")),
            }
        })
        .collect();
    let held = links.last().map_or_else(Vec::new, |l| {
        let (last, ready) = (&w.jobs[l.job], schedule::ready(&w.jobs, l.job));
        let other = |j: &&Job| j.run != run && j.pool == last.pool && j.start < last.start && j.end > ready;
        w.jobs
            .iter()
            .filter(other)
            .map(|j| format!("{} of run {}", j.name, j.run))
            .collect()
    });
    // In the time of this run: a machine may take more jobs on another day.
    let slots = schedule::seen_at_once(&w.around(run).0);
    let mut machines: BTreeMap<&str, Micros> = BTreeMap::new();
    for i in w.of_run(run) {
        *machines.entry(&w.jobs[i].pool).or_default() += w.jobs[i].duration();
    }
    let sha = |r: u64| w.runs.get(&r).map(|r| r.head_sha.as_str());
    let twice = |i: usize| {
        let same = |k: &usize| {
            w.jobs[*k].name == w.jobs[i].name && w.jobs[*k].run < run && asked.contains(&w.jobs[*k].run) && sha(w.jobs[*k].run) == sha(run)
        };
        (0..w.jobs.len()).rfind(same)
    };
    let unread = |of: &dyn Fn(u64) -> bool| -> Vec<String> {
        let these = w.unknown.iter().filter(|(r, _)| of(**r));
        these.map(|(r, why)| format!("run {r}: {why}")).collect()
    };
    let others = Looked::at(&w.jobs, "job of that time", "jobs of that time").without(unread(&|r| r != run));
    let before = match landing.is_some() {
        true => Looked::at(&landing, "landing whose earlier runs were compared", "landings")
            .without(unread(&|r| earlier.iter().any(|(e, _)| *e == r))),
        false => Looked::at(&landing, "landing", "landings").without([no_file(files)]),
    };
    let planned = |i: &usize| !w.about[*i].id.is_empty() && !w.jobs[*i].needs.is_empty();
    let repeated = w.of_run(run).filter(planned).filter_map(|i| {
        let k = &w.jobs[twice(i)?];
        Some(format!(
            "{} ({} in run {}, {} here)",
            k.name,
            super::model::human(k.duration()),
            k.run,
            super::model::human(w.jobs[i].duration())
        ))
    });
    Ok(Why {
        event: times.event,
        landing: landing.map_or_else(
            || Measured::not(no_file(files)),
            |l| match l.runs.iter().any(|(r, _)| *r == run) {
                true => Measured::Value((l.end() - l.start(), l.moved.map(|m| m - l.start()), pieces(&l))),
                false => Measured::not("this run belongs to an earlier start of the landing, whose steps are not read"),
            },
        ),
        files_not_read: files.unread.clone(),
        chain,
        held,
        others,
        gain_without_wait: schedule::gain_without_last_wait(&w.jobs, run),
        machines: machines
            .into_iter()
            .map(|(p, t)| (p.to_string(), t, slots.get(p).copied().ok_or("no job of it took any time").into()))
            .collect(),
        repeated: repeated.collect(),
        earlier: before,
        run: run_view(&w, s, &logs, run, later.iter().copied().find(|r| !w.other.contains_key(r)), without)?,
    })
}
