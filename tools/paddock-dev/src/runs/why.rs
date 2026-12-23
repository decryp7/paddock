// ci-runs-reader: why a landing took as long as it did; it reads times, names and logs, and gives no pass/fail verdict on a commit
//! `./dev runs why`: where a landing's time went, and what the cache groups and a stop at the first red job would have saved.
//!
//! The adapter between the pure core ([`super::schedule`], [`super::worklog`]) and what knows names: the server ([`Client`]), the landing's
//! event files ([`landing_events`]) and the workflow at the run's commit. Reads only, in bulk: the jobs of every run of the window come from
//! one list, so the neighbours that held a slot are there too. What cannot be read is "not measured" with its reason, never 0.

use super::landing_events::{self, LandingSpan};
use super::model::Micros;
use super::schedule::{self, Cause, Change, Job, Waits, what_if};
use super::settings::Settings;
use super::worklog::{self, Kinds};
use crate::ci_runs::client::{Client, ListedJob, RunInfo};
use crate::log_text::plain;
use paddock_ci_config::jobs::runner_jobs;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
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
        let (spans, _) = landing_events::parse(text);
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

/// The texts of every kept landing event file; an unreadable one is left out.
pub fn landing_texts(land_dir: &Path) -> Vec<String> {
    let Ok(folders) = std::fs::read_dir(land_dir) else {
        return Vec::new();
    };
    let files = folders.flatten().map(|e| e.path().join("events.clef"));
    files.filter_map(|f| std::fs::read_to_string(f).ok()).collect()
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

/// What was read of a window: every job that ran in it, of every run, with what the workflow says of the asked runs' jobs.
struct World {
    jobs: Vec<Job>,
    /// The id of each job in the workflow; empty for a neighbour's.
    ids: Vec<String>,
    /// When each step of each job began, and its name.
    steps: Vec<Vec<(Micros, String)>>,
    runs: BTreeMap<u64, RunInfo>,
    /// Asked runs whose jobs cannot be judged, and why.
    unknown: BTreeMap<u64, String>,
}

impl World {
    fn read(c: &mut Client<'_>, s: &Settings, asked: &BTreeSet<u64>, from: Micros, to: Micros) -> Result<World, String> {
        let listed = c.jobs_between(from, to)?;
        let runs: BTreeMap<u64, RunInfo> = c.runs_between(from, to)?.into_iter().map(|r| (r.id, r)).collect();
        let mut unknown: BTreeMap<u64, String> = BTreeMap::new();
        let file = s.workflow.rsplit('/').next().unwrap_or(&s.workflow);
        let mut commits: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
        for run in asked {
            match runs.get(run) {
                None => drop(unknown.insert(*run, "the server's list has no such run in this time".into())),
                Some(r) if !r.finished() => drop(unknown.insert(*run, "it has not ended".into())),
                // Another workflow's run (a release gate) is no run of the landing's own jobs.
                Some(r) if r.workflow().rsplit('/').next() != Some(file) => {
                    drop(unknown.insert(*run, format!("a run of {}", r.workflow())))
                }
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
            ids: Vec::new(),
            steps: Vec::new(),
            runs,
            unknown,
        };
        for j in &listed {
            w.add(j, declared.get(&j.run).map(|d| d.as_slice()));
        }
        w.connect(&declared);
        Ok(w)
    }

    /// Adds a job that ran; one that was skipped, or that waits or runs still, has no place in a schedule.
    fn add(&mut self, j: &ListedJob, declared: Option<&[Declaration]>) {
        let t = &j.times;
        let (Some(pool), Some(start), Some(end)) = (&t.runner, t.started, t.completed) else {
            return;
        };
        let of = declared.and_then(|d| d.iter().filter(|d| d.name.is_match(&t.name)).max_by_key(|d| d.known));
        self.ids.push(of.map_or_else(String::new, |d| d.id.clone()));
        self.steps
            .push(t.steps.iter().filter_map(|s| Some((s.started?, s.name.clone()))).collect());
        self.jobs.push(Job {
            id: t.id,
            run: j.run,
            name: t.name.clone(),
            pool: pool.clone(),
            created: t.created.unwrap_or(start),
            start,
            end: end.max(start),
            needs: Vec::new(),
            red: t.conclusion == "failure" && of.is_none_or(|d| !d.optional),
        });
    }

    /// Fills in the jobs each job waited for.
    fn connect(&mut self, declared: &BTreeMap<u64, std::rc::Rc<Vec<Declaration>>>) {
        let mut at: BTreeMap<(u64, &str), Vec<usize>> = BTreeMap::new();
        for (i, (j, id)) in self.jobs.iter().zip(&self.ids).enumerate() {
            at.entry((j.run, id.as_str())).or_default().push(i);
        }
        let needs: Vec<Vec<usize>> = self
            .jobs
            .iter()
            .zip(&self.ids)
            .map(|(j, id)| {
                let own = declared.get(&j.run).and_then(|d| d.iter().find(|d| d.id == *id));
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

    fn of_run(&self, run: u64) -> impl Iterator<Item = usize> + '_ {
        (0..self.jobs.len()).filter(move |i| self.jobs[*i].run == run)
    }

    /// The jobs of `run` that belong to `ids`.
    fn of_ids<'a>(&'a self, run: u64, ids: &'a [String]) -> impl Iterator<Item = usize> + 'a {
        self.of_run(run).filter(move |i| ids.contains(&self.ids[*i]))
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

/// A log's lines with their times; a line without one belongs to the line before it.
fn stamped(log: &str) -> Vec<(Micros, String)> {
    let mut at = 0;
    log.lines()
        .map(|l| {
            let stamp = l.split_once(' ').and_then(|(t, _)| crate::rfc3339::parse_ms(t));
            at = stamp.map_or(at, |ms| (ms * 1000.0).round() as Micros);
            (at, plain(l))
        })
        .collect()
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
static TRUSTED: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^test-cache shadow: matched (\d+), ").ok());

/// The least and the most test time that the results the cache already trusts would have saved in a job. The log counts the trusted
/// packages and does not name them: the least takes them to be the quickest, the most the slowest. A package with a failed test is not
/// one of them, whatever it cost, and a run is never shorter than the longest test that stays: one that hung twice for 900 s sets the
/// length, whoever else is left out. The build is not saved.
pub(super) fn trusted_time(lines: &[(Micros, String)]) -> Result<(Micros, Micros), String> {
    let number = |r: &LazyLock<Option<Regex>>, l: &str| -> Option<f64> { r.as_ref()?.captures(l)?.get(1)?.as_str().parse().ok() };
    // Each package's tests with their seconds (every try counts), and whether all of them passed.
    let (mut packages, mut wall, mut open): (BTreeMap<String, (BTreeMap<String, f64>, bool)>, f64, bool) = (BTreeMap::new(), 0.0, false);
    for (_, l) in lines {
        if l.trim_start().starts_with("Starting ") {
            (packages, wall, open) = (BTreeMap::new(), 0.0, true);
        } else if let Some(secs) = number(&SUMMARY, l) {
            // After the summary nextest repeats some lines.
            (wall, open) = (secs, false);
        } else if let Some(n) = number(&TRUSTED, l) {
            let all: f64 = packages.values().flat_map(|(tests, _)| tests.values()).sum();
            let stays = packages
                .values()
                .filter(|(_, good)| !good)
                .flat_map(|(tests, _)| tests.values())
                .fold(0.0, |a: f64, b| a.max(*b));
            let mut costs: Vec<f64> = packages
                .values()
                .filter(|(_, good)| *good)
                .map(|(tests, _)| tests.values().sum())
                .collect();
            if costs.is_empty() && n > 0.0 {
                return Err("its log names no passed test before the count of trusted packages".into());
            }
            costs.sort_by(f64::total_cmp);
            let n = (n as usize).min(costs.len());
            let time = |some: &[f64]| {
                let share = if all > 0.0 { some.iter().sum::<f64>() / all } else { 0.0 };
                ((share * wall).min((wall - stays).max(0.0)) * 1e6).round() as Micros
            };
            return Ok((time(&costs[..n]), time(&costs[costs.len() - n..])));
        } else if open && let Some(c) = ENDED.as_ref().and_then(|r| r.captures(l)) {
            let package = packages.entry(c[3].to_string()).or_insert_with(|| (BTreeMap::new(), true));
            *package.0.entry(c[4].to_string()).or_default() += c[2].parse::<f64>().unwrap_or(0.0);
            package.1 &= &c[1] == "PASS";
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

impl std::ops::AddAssign for Save {
    fn add_assign(&mut self, o: Save) {
        self.as_seen += o.as_seen;
        self.freed += o.freed;
    }
}

/// What a cache of one group of jobs would have saved.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupSave {
    /// The group; several joined by ` + `.
    pub group: String,
    /// The jobs would not have run at all: the most any cache can save. A red job is kept: what fails must run.
    pub whole: Save,
    /// The tests of the packages trusted today would not have run: at least this.
    pub trusted_least: Save,
    /// The same, at most this.
    pub trusted_most: Save,
    /// Jobs whose log does not say it; they count as nothing saved.
    pub not_measured: Vec<String>,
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
    /// What a stop at the first red job would have saved; 0 for a run without one.
    pub stop_at_red: Save,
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
    pub runs: Vec<RunView>,
    /// Runs that are not judged, and why.
    pub not_measured: Vec<String>,
}

/// What `--last` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Last {
    /// The landings, oldest first.
    pub landings: Vec<LandingView>,
    /// Runs of branches that have not landed: they are in no sum.
    pub not_landed: Vec<u64>,
    /// The jobs left out of every number (`--without`).
    pub without: Vec<String>,
}

/// The logs that were read, by job; the reason when there is none.
struct Logs(BTreeMap<u64, Result<Vec<(Micros, String)>, String>>);

impl Logs {
    fn read(c: &mut Client<'_>, jobs: BTreeSet<u64>) -> Logs {
        let ids: Vec<u64> = jobs.into_iter().collect();
        let texts = c.logs(&ids);
        let read = |t: Result<Option<String>, String>| match t {
            Ok(Some(t)) => Ok(stamped(&t)),
            Ok(None) => Err("the server has no log of it".to_string()),
            Err(e) => Err(format!("its log cannot be read: {e}")),
        };
        Logs(ids.into_iter().zip(texts.into_iter().map(read)).collect())
    }

    fn of(&self, job: u64) -> Result<&[(Micros, String)], String> {
        match self.0.get(&job) {
            Some(Ok(l)) => Ok(l),
            Some(Err(e)) => Err(e.clone()),
            None => Err("its log was not asked for".into()),
        }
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

/// The jobs of the groups in `runs`: the ones whose logs say what the cache trusts.
fn tested(w: &World, s: &Settings, runs: &BTreeSet<u64>, without: &[String]) -> BTreeSet<u64> {
    let ids: Vec<String> = s.groups.values().flatten().filter(|i| !without.contains(i)).cloned().collect();
    runs.iter().flat_map(|r| w.of_ids(*r, &ids)).map(|i| w.jobs[i].id).collect()
}

fn run_view(w: &World, s: &Settings, logs: &Logs, run: u64, without: &[String]) -> Result<RunView, String> {
    if let Some(why) = w.unknown.get(&run) {
        return Err(format!("run {run}: {why}"));
    }
    let (from, to) = w.span(run).ok_or_else(|| format!("run {run}: no job of it ran"))?;
    let (jobs, kept) = w.around(run);
    // The slots of this time only: a machine may take more jobs on another day.
    let slots = schedule::seen_at_once(&jobs);
    let place: BTreeMap<usize, usize> = kept.iter().enumerate().map(|(n, i)| (*i, n)).collect();
    // Left out of the baseline too, in every run of the time.
    let gone: BTreeSet<usize> = (0..jobs.len()).filter(|n| without.contains(&w.ids[kept[*n]])).collect();
    let end = |change: &Change, waits| what_if(&jobs, &slots, change, waits).run_end(&jobs, run);
    let base = Change {
        gone: gone.clone(),
        ..Change::default()
    };
    let Some(before) = end(&base, Waits::AsSeen).zip(end(&base, Waits::Replayed)) else {
        return Err(format!("run {run}: nothing of it is left without {}", without.join(", ")));
    };
    let real = |waits| end(&Change::default(), waits).unwrap_or(to);
    let left_out = Save {
        as_seen: real(Waits::AsSeen) - before.0,
        freed: real(Waits::Replayed) - before.1,
    };
    // When everything is gone nothing is left to wait for: the whole run is saved.
    let save = |change: Change| Save {
        as_seen: before.0 - end(&change, Waits::AsSeen).unwrap_or(from),
        freed: before.1 - end(&change, Waits::Replayed).unwrap_or(from),
    };
    let groups = groups(s)
        .into_iter()
        .map(|(group, ids)| {
            let of: Vec<usize> = w.of_ids(run, &ids).collect();
            let (mut least, mut most, mut not_measured) = (BTreeMap::new(), BTreeMap::new(), Vec::new());
            for i in of.iter().filter(|i| !gone.contains(&place[*i])) {
                match logs.of(w.jobs[*i].id).and_then(trusted_time) {
                    Ok((a, b)) => {
                        least.insert(place[i], a);
                        most.insert(place[i], b);
                    }
                    Err(e) => not_measured.push(format!("{} in run {run}: {e}", w.jobs[*i].name)),
                }
            }
            let shorter = |shorter| Change { shorter, ..base.clone() };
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
                trusted_least: save(shorter(least)),
                trusted_most: save(shorter(most)),
                not_measured,
            }
        })
        .collect();
    let first_red = w
        .of_run(run)
        .filter(|i| w.jobs[*i].red && !gone.contains(&place[i]))
        .min_by_key(|i| w.jobs[*i].end);
    Ok(RunView {
        run,
        first_red: first_red.map(|i| w.jobs[i].name.clone()),
        length: to - from,
        replay_off: real(Waits::Replayed) - to,
        left_out,
        groups,
        stop_at_red: save(Change {
            stop_at_red: BTreeSet::from([run]),
            ..base.clone()
        }),
    })
}

/// The newest `n` landings with what each could have saved.
pub fn last(c: &mut Client<'_>, s: &Settings, texts: &[String], n: usize, without: &[String]) -> Result<Last, String> {
    let (mut landed, open) = landings(texts);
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
    let logs = Logs::read(c, tested(&w, s, &asked, without));
    let landings = landed
        .iter()
        .map(|l| {
            let (mut runs, mut not_measured) = (Vec::new(), Vec::new());
            for (run, _) in l.all_runs() {
                match run_view(&w, s, &logs, *run, without) {
                    Ok(v) => runs.push(v),
                    Err(e) => not_measured.push(e),
                }
            }
            LandingView {
                branch: l.branch.clone(),
                run: runs.iter().rev().find(|r| r.first_red.is_none()).map(|r| r.run),
                length: l.end() - l.start(),
                runs,
                not_measured,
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
    /// What it did; `Err` when its log is not there.
    pub phases: Result<BTreeMap<String, Micros>, String>,
}

/// What `runs why <run>` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Why {
    /// The run and what it could have saved.
    pub run: RunView,
    /// What started it (`push`, `workflow_dispatch`).
    pub event: String,
    /// The landing's length, when main moved, and its pieces in order; why not, when no event file names the run.
    pub landing: Result<(Micros, Option<Micros>, Vec<Piece>), String>,
    /// The chain, first job first.
    pub chain: Vec<ChainJob>,
    /// The jobs of other runs that held a slot of the last job's machine while it waited.
    pub held: Vec<String>,
    /// How much earlier the run would have ended had its last job not waited.
    pub gain_without_wait: Micros,
    /// The machines: name, work of this run, most jobs seen at once.
    pub machines: Vec<(String, Micros, usize)>,
    /// Jobs that an earlier run of this landing had done on the same commit.
    pub repeated: Vec<String>,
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

/// Why run `run` took as long as it did.
pub fn why(c: &mut Client<'_>, s: &Settings, texts: &[String], run: u64, without: &[String]) -> Result<Why, String> {
    let times = c.run_times(run)?.ok_or_else(|| format!("the server has no run {run}"))?;
    let (Some(created), Some(completed)) = (times.created, times.completed) else {
        return Err(format!("run {run} has not ended"));
    };
    let (landed, open) = landings(texts);
    let landing = landed.into_iter().chain(open).rfind(|l| l.runs.iter().any(|(r, _)| *r == run));
    let earlier: Vec<(u64, Micros)> = landing
        .iter()
        .flat_map(|l| l.all_runs())
        .filter(|(r, _)| *r < run)
        .copied()
        .collect();
    let asked: BTreeSet<u64> = earlier.iter().map(|(r, _)| *r).chain([run]).collect();
    let from = earlier.iter().map(|(_, at)| *at).chain([created]).min().unwrap_or(created);
    let w = World::read(c, s, &asked, from - BEFORE, completed)?;
    if let Some(e) = w.unknown.get(&run) {
        return Err(format!("run {run}: {e}"));
    }
    let links = schedule::chain(&w.jobs, run);
    let mut wanted = tested(&w, s, &BTreeSet::from([run]), without);
    wanted.extend(links.iter().map(|l| w.jobs[l.job].id));
    let logs = Logs::read(c, wanted);
    let kinds = Kinds::new(&s.phases);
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
                    .of(j.id)
                    .map(|lines| worklog::split(&with_steps(lines, &w.steps[l.job]), &kinds, j.start, j.end)),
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
    let planned = |i: &usize| !w.ids[*i].is_empty() && !w.jobs[*i].needs.is_empty();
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
        landing: landing
            .map(|l| (l.end() - l.start(), l.moved.map(|m| m - l.start()), pieces(&l)))
            .ok_or_else(|| "no kept landing event file names this run".to_string()),
        chain,
        held,
        gain_without_wait: schedule::gain_without_last_wait(&w.jobs, run),
        machines: machines
            .into_iter()
            .map(|(p, t)| (p.to_string(), t, slots.get(p).copied().unwrap_or(0)))
            .collect(),
        repeated: repeated.collect(),
        run: run_view(&w, s, &logs, run, without)?,
    })
}
