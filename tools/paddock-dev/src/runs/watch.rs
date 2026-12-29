// ci-runs-reader: shows what the server says runs now; no pass/fail verdict on a commit
//! `./dev runs watch`: what runs now, on this machine and in the CI. It reads the run logs whose writer still lives, the record beside each, the
//! newest landing's events and the server's unfinished runs; it starts, stops and stores nothing. What cannot be read says so (ER-33).

use super::landing_events;
use super::model::{Micros, human};
use crate::ci_runs::client::{Client, JobTimes, RunInfo};
use crate::log_text::plain;
use crate::looked::Looked;
use paddock_env::{There, there};
use paddock_proc::ProcessId;
use paddock_run::capture::{Found, record_of, running};
use paddock_run::front::coverage::Coverage;
use paddock_run::launch::{LocalFacts, read_local};
use paddock_run::programs::read::{RunRecord, Untaken, file_bytes};
use paddock_run::programs::{Event, Line};
use paddock_run::timefmt::parse_rfc3339_micros;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How much of a log's end is read for its last line.
const TAIL: u64 = 4096;
/// The longest command or last line that is shown.
const WIDE: usize = 140;

/// One command that runs on this machine.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Local {
    /// Who started it.
    pub agent: String,
    /// The run it belongs to, a landing's id for one.
    pub run: String,
    /// When it started.
    pub start: Micros,
    /// Its log.
    pub log: PathBuf,
    /// Its command line and the busiest other programs, as its record says.
    pub facts: LocalFacts,
    /// The programs below it that run now, by name with their number.
    pub programs: BTreeMap<String, usize>,
    /// What of it is not recorded.
    pub missing: Vec<String>,
    /// The cores it uses with everything below it; `None` before the second look and when it cannot be read.
    pub cores: Option<f64>,
    /// When something was last written into its log, and the last line there.
    pub said: Option<(Micros, String)>,
    /// Why its log cannot be read; nothing is known then of what it said.
    pub log_unread: Option<String>,
}

/// What runs on this machine.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Here {
    /// The commands.
    pub commands: Vec<Local>,
    /// The folders and logs that could not be read: a running command may be among them.
    pub unread: Vec<String>,
}

/// What a landing does now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landing {
    /// Its id.
    pub id: String,
    /// The steps without an end: name, branch and start.
    pub steps: Vec<(String, String, Micros)>,
}

/// A run of the CI that is not over, with its jobs or why they cannot be read.
pub type CiRun = (RunInfo, Result<Vec<JobTimes>, String>);

/// Looks at this machine again and again.
#[derive(Default)]
pub struct Watcher {
    over: HashSet<PathBuf>,
    /// The processor time of each command at the last look.
    used: HashMap<PathBuf, (Instant, Duration)>,
}

impl Watcher {
    /// The commands that run now.
    pub fn look(&mut self, runs: &Path) -> Result<Here, String> {
        let found = running(runs, &mut self.over).map_err(|e| format!("{} cannot be read: {e}", runs.display()))?;
        let mut used = std::mem::take(&mut self.used);
        // per-item: a few files of each command that runs now, a handful
        let commands = found
            .found
            .into_iter()
            .map(|f| {
                let (mut local, root) = of(&f);
                let now = root.and_then(paddock_proc::tree_cpu_time).map(|cpu| (Instant::now(), cpu));
                if let (Some((at, cpu)), Some((then, before))) = (now, used.remove(&f.path)) {
                    let passed = at.duration_since(then).as_secs_f64();
                    local.cores = (passed > 0.0).then(|| cpu.saturating_sub(before).as_secs_f64() / passed);
                }
                if let Some(now) = now {
                    self.used.insert(f.path, now);
                }
                local
            })
            .collect();
        Ok(Here {
            commands,
            unread: found.unread,
        })
    }
}

/// The files of a command's record: `<log>.record/<run>/`, one record, of this command; and why there may be more of them.
fn files_of(log: &Path) -> (Vec<PathBuf>, Vec<String>) {
    let mut missing = Vec::new();
    let mut inside = |dir: &Path| -> Vec<PathBuf> {
        let all = match there(std::fs::read_dir(dir)) {
            There::Yes(list) => list.map(|e| Ok(e?.path())).collect(),
            There::No => return Vec::new(),
            There::NotKnown(why) => Err(why),
        };
        all.unwrap_or_else(|why: std::io::Error| {
            let name = dir.file_name().unwrap_or_default().to_string_lossy();
            missing.push(format!("the folder {name} of its record cannot be read: {why}"));
            Vec::new()
        })
    };
    let records = inside(&record_of(log));
    let files = records.iter().flat_map(|dir| inside(dir)).collect();
    (files, missing)
}

fn is_local(file: &Path) -> bool {
    file.file_name().is_some_and(|n| n.to_string_lossy().starts_with("local-"))
}

/// The line that does the command of the log at `log` again, in its folder; or, in words that no shell would run by mistake, why there is
/// none. `None` when it was not recorded.
pub fn again(log: &Path) -> Option<String> {
    let (files, mut missing) = files_of(log);
    let Some(file) = files.iter().find(|f| is_local(f)) else {
        missing.extend(not_recorded(&files));
        return missing.first().map(|why| format!("no line to repeat it: not measured, {why}"));
    };
    let text = match text_of(file) {
        Ok(text) => text,
        Err(why) => return Some(format!("no line to repeat it: not measured, {why}")),
    };
    let facts = read_local(&text);
    let Some(folder) = facts.folder else {
        return Some("no line to repeat it: not measured, the record does not say where it ran".to_string());
    };
    let folder = folder.replace('\'', r"'\''");
    Some(match facts.again {
        Some(Ok(line)) => format!("(cd '{folder}' && {line})"),
        // says-none: the record itself says why it holds no line
        Some(Err(why)) => format!("no line to repeat it: {why}"),
        None => "no line to repeat it: not measured, the record does not hold one".to_string(),
    })
}

/// The text of a file of a record, or why there is none to show.
fn text_of(file: &Path) -> Result<String, String> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    std::fs::read_to_string(file).map_err(|e| format!("{name} cannot be read: {e}"))
}

/// What the notes among `files` say is not recorded.
fn not_recorded(files: &[PathBuf]) -> Vec<String> {
    let mut record = RunRecord::default();
    for file in files {
        let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        // Only the notes: a record that is still being written is not whole, and is not to be called so.
        if !name.ends_with(".clef") {
            record.take(None, &name, || file_bytes(file));
        }
    }
    record.parts().1.to_vec()
}

/// A running command from its files, and its process.
fn of(f: &Found) -> (Local, Option<ProcessId>) {
    let (said, run, log_unread) = match tail(&f.path) {
        Ok((said, run)) => (said, run, None),
        Err(why) => (None, String::new(), Some(why.to_string())),
    };
    let (files, missing) = files_of(&f.path);
    let mut out = Local {
        agent: f.agent.clone(),
        run,
        start: stamp(&f.stamp).unwrap_or(0),
        log: f.path.clone(),
        said,
        log_unread,
        missing,
        ..Local::default()
    };
    out.missing.extend(not_recorded(&files));
    let mut root = None;
    for file in files {
        let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if !is_local(&file) && !name.starts_with("programs-") {
            continue;
        }
        match text_of(&file) {
            Err(why) => out.missing.push(why),
            Ok(text) if is_local(&file) => out.facts = read_local(&text),
            Ok(text) => {
                let damaged;
                (root, out.programs, damaged) = alive(&text);
                let said = damaged.text(&name);
                out.missing
                    .extend(said.map(|s| format!("{s}: the programs below it may be others")));
            }
        }
    }
    (out, root)
}

/// The command's process and the programs that have started and not ended, of a record that is still being written; and how many of its lines
/// cannot be read.
fn alive(record: &str) -> (Option<ProcessId>, BTreeMap<String, usize>, Untaken) {
    let (mut root, mut open, mut damaged) = (None, HashMap::new(), Untaken::default());
    for text in record.split_inclusive('\n') {
        let whole = text.strip_suffix('\n');
        let line = match Line::parse(whole.unwrap_or(text).as_bytes()) {
            Ok(line) => line,
            Err(why) => {
                // The last line can be half written: it has no end yet.
                if whole.is_some() {
                    damaged.add(&why);
                }
                continue;
            }
        };
        match line.event {
            Event::StepStart(s, ..) => root = Some(s.process),
            Event::ProgramStart(s) => {
                open.insert(line.place.span, s.program.as_str().to_string());
            }
            Event::ProgramEnd(_) => {
                open.remove(&line.place.span);
            }
            _ => {}
        }
    }
    let mut programs = BTreeMap::new();
    for name in open.into_values() {
        *programs.entry(name).or_default() += 1;
    }
    (root, programs, damaged)
}

/// The time and text of the last thing said in a log, and the run it belongs to.
fn tail(log: &Path) -> std::io::Result<(Option<(Micros, String)>, String)> {
    let mut file = std::fs::File::open(log)?;
    let meta = file.metadata()?;
    let at = meta.modified()?.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let at = Micros::try_from(at.as_micros()).unwrap_or(0);
    let mut head = Vec::new();
    Read::by_ref(&mut file).take(TAIL).read_to_end(&mut head)?;
    let mut end = Vec::new();
    file.seek(SeekFrom::Start(meta.len().saturating_sub(TAIL)))?;
    file.read_to_end(&mut end)?;
    let (head, end) = (String::from_utf8_lossy(&head), String::from_utf8_lossy(&end));
    let run = paddock_run::capture::run_of(&head).unwrap_or("").to_string();
    // The log's own first two lines are nothing the command said.
    let own = |l: &&str| ["throttle: run", "run: "].iter().any(|own| l.starts_with(own));
    let last = end.lines().rev().find(|l| !l.trim().is_empty() && !own(l));
    Ok((last.map(|l| (at, plain(l).trim().to_string())), run))
}

/// The time in a log's name, `20261223T100000.000Z`.
pub(super) fn stamp(s: &str) -> Option<Micros> {
    let p = |r: std::ops::Range<usize>| s.get(r);
    let iso = format!(
        "{}-{}-{}T{}:{}:{}000Z",
        p(0..4)?,
        p(4..6)?,
        p(6..8)?,
        p(9..11)?,
        p(11..13)?,
        p(13..19)?
    );
    parse_rfc3339_micros(&iso).and_then(|at| Micros::try_from(at).ok())
}

/// The newest landing in `dir` whose process still runs; `Err` when one may run and cannot be read. Its folder is
/// `land-<14 digits of time>-<process>`; a newer one that is over hides none that runs.
pub fn landing(dir: &Path) -> Result<Option<Landing>, String> {
    let list = match std::fs::read_dir(dir) {
        // No landing ever ran here.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        list => list.map_err(|e| format!("{} cannot be read: {e}", dir.display()))?,
    };
    let ids: std::io::Result<Vec<String>> = list.map(|e| Ok(e?.file_name().to_string_lossy().into_owned())).collect();
    let mut ids = ids.map_err(|e| format!("{} cannot be read: {e}", dir.display()))?;
    ids.retain(|n| n.starts_with("land-"));
    ids.sort_by(|a, b| b.cmp(a));
    // per-item: one question to the system for each landing that is kept; a file is read only for one whose number is in use
    for id in ids {
        let pid = id.rsplit('-').next().and_then(|p| p.parse().ok());
        let Some(process) = pid.and_then(ProcessId::of) else {
            continue;
        };
        let file = dir.join(&id).join("events.clef");
        let events = std::fs::read_to_string(&file).map_err(|e| format!("{id} may run: {} cannot be read: {e}", file.display()))?;
        let landing_events::Steps { spans, damaged, .. } = landing_events::parse(&events);
        // A number that was handed on belongs to a program that started later.
        let started = Micros::try_from(process.started().as_micros()).unwrap_or(Micros::MAX);
        if spans.iter().map(|s| s.start).min().is_some_and(|first| started > first) {
            continue;
        }
        if damaged > 0 {
            return Err(format!("{id} may run: {damaged} lines of {} cannot be read", file.display()));
        }
        let open = spans.into_iter().filter(|s| s.end.is_none());
        let steps = open.map(|s| (s.step, s.branch, s.start)).collect();
        return Ok(Some(Landing { id, steps }));
    }
    Ok(None)
}

/// The words the server has for a run that is not over, in the order in which a run has them, so that one that goes on between two of
/// the questions is in the later answer; `waiting` is one that its concurrency group holds.
const NOT_OVER: [&str; 3] = ["waiting", "queued", "in_progress"];

/// The runs of the CI that are not over, the oldest first.
pub fn ci(c: &mut Client<'_>) -> Result<Vec<CiRun>, String> {
    let mut runs: BTreeMap<u64, RunInfo> = BTreeMap::new();
    for state in NOT_OVER {
        runs.extend(c.runs_in(state)?.into_iter().map(|r| (r.id, r)));
    }
    // per-item: the server has no request for the jobs of several runs, and only a few run at once
    Ok(runs
        .into_values()
        .map(|r| {
            let jobs = c
                .job_times(r.id)
                .and_then(|j| j.ok_or_else(|| "the server has no jobs of it".into()));
            (r, jobs)
        })
        .collect())
}

/// Everything one look found.
#[derive(Debug, Clone)]
pub struct View {
    /// The commands on this machine.
    pub local: Result<Here, String>,
    /// Which typed commands are among them; `None` when nobody looked.
    pub typed: Option<Coverage>,
    /// The landing that is under way.
    pub landing: Result<Option<Landing>, String>,
    /// The CI's runs, and when the server was asked; `None` when it was not to be.
    pub ci: Option<(Micros, Result<Vec<CiRun>, String>)>,
}

impl Default for View {
    /// Nothing was looked at yet.
    fn default() -> View {
        View {
            local: Ok(Here::default()),
            typed: None,
            landing: Ok(None),
            ci: None,
        }
    }
}

fn cut(text: &str) -> String {
    let mut out: String = text.chars().take(WIDE).collect();
    if out.len() < text.len() {
        out.push_str("...");
    }
    out
}

fn list<T>(all: &[(String, T)], show: impl Fn(&T) -> String) -> String {
    let all: Vec<String> = all.iter().map(|(n, v)| format!("{n} {}", show(v))).collect();
    all.join(", ")
}

impl View {
    /// The lines for a person, at the time `now`.
    pub fn text(&self, now: Micros) -> Vec<String> {
        let since = |at: Micros| human(now - at);
        let mut out = Vec::new();
        match &self.local {
            Err(why) => out.push(format!("this machine: not measured: {why}")),
            Ok(here) if here.commands.is_empty() => {
                let folder = Looked::at(&self.local, "folder of run logs", "folders").without(here.unread.iter().cloned());
                out.push(format!("this machine: {}", folder.none("running command of ours")));
            }
            Ok(here) => {
                let all = &here.commands;
                out.push(format!("this machine, running: {}", all.len()));
                if !here.unread.is_empty() {
                    let missed = Looked::default().without(here.unread.iter().cloned()).missed();
                    out.push(format!("  whether more run is not measured{missed}"));
                }
                for l in all {
                    let cores = l.cores.map_or_else(|| "cores not measured".into(), |c| format!("{c:.1} cores"));
                    let what = l.facts.command.as_deref().map_or("its command is not recorded".into(), cut);
                    out.push(format!("  {}  {}  {cores}  {what}", l.agent, since(l.start)));
                    out.extend(l.missing.iter().map(|m| format!("    not measured: {}", cut(m))));
                    if !l.programs.is_empty() {
                        let name = |(n, c): (&String, &usize)| if *c > 1 { format!("{n} x{c}") } else { n.clone() };
                        let names: Vec<String> = l.programs.iter().map(name).collect();
                        out.push(format!("    runs: {}", names.join(", ")));
                    }
                    out.push(match (&l.said, &l.log_unread) {
                        (Some((at, line)), _) => format!("    said {} ago: {}", since(*at), cut(line)),
                        (None, Some(why)) => format!("    said: not measured: {} cannot be read: {why}", l.log.display()),
                        // says-none: its log was read and is empty but for the two lines `run` writes
                        (None, None) => "    said nothing yet".into(),
                    });
                }
                if let Some(f) = all.iter().rev().map(|l| &l.facts).find(|f| !f.cores.is_empty()) {
                    out.push(format!("  other programs, cores: {}", list(&f.cores, |c| format!("{c:.1}"))));
                    let gib = |b: &u64| format!("{:.1} GiB", *b as f64 / f64::from(1 << 30));
                    out.push(format!("  other programs, memory: {}", list(&f.bytes, gib)));
                }
            }
        }
        out.extend(self.typed.iter().flat_map(|t| t.text("./dev run front install")));
        match &self.landing {
            Ok(None) => {}
            Err(why) => out.push(format!("landing: not measured: {why}")),
            Ok(Some(l)) => {
                out.push(format!("landing {}", l.id));
                for (step, branch, start) in &l.steps {
                    out.push(format!("  {step} ({branch}) for {}", since(*start)));
                }
            }
        }
        match &self.ci {
            None => {}
            Some((_, Err(why))) => out.push(format!("CI: not measured: {why}")),
            Some((_, Ok(runs))) if runs.is_empty() => {
                let lists = Looked::at(NOT_OVER, "list of the server", "lists of the server");
                let states = NOT_OVER.join(", ");
                out.push(format!("CI: {} ({states})", lists.none("run")));
            }
            Some((at, Ok(runs))) => {
                out.push(format!("CI, asked {} ago, running: {}", since(*at), runs.len()));
                for (run, jobs) in runs {
                    out.extend(ci_lines(run, jobs, now));
                }
            }
        }
        out
    }

    /// The same for a program.
    pub fn json(&self) -> Value {
        let local = |l: &Local| {
            json!({
                "agent": l.agent, "run": l.run, "startMicros": l.start, "log": l.log, "command": l.facts.command,
                "programs": l.programs, "notMeasured": l.missing, "cores": l.cores, "saidMicros": l.said.as_ref().map(|s| s.0),
                "said": l.said.as_ref().map(|s| &s.1), "saidNotMeasured": l.log_unread, "otherCores": l.facts.cores, "otherBytes": l.facts.bytes,
            })
        };
        let job = |j: &JobTimes| {
            json!({
                "job": j.name, "status": j.status, "conclusion": j.conclusion, "startMicros": j.started,
                "step": running_step(j).map(|s| s.0),
            })
        };
        let run = |(r, jobs): &CiRun| {
            let list: Option<Vec<Value>> = jobs.as_ref().ok().map(|all| all.iter().map(job).collect());
            json!({"run": r.id, "workflow": r.workflow(), "branch": r.head_branch, "jobs": list, "notMeasured": jobs.as_ref().err()})
        };
        let ci = self.ci.as_ref().map(|(at, runs)| {
            let list: Option<Vec<Value>> = runs.as_ref().ok().map(|all| all.iter().map(run).collect());
            json!({"askedMicros": at, "runs": list, "notMeasured": runs.as_ref().err()})
        });
        let here: Option<Vec<Value>> = self.local.as_ref().ok().map(|h| h.commands.iter().map(local).collect());
        json!({
            "local": here, "localUnread": self.local.as_ref().ok().map(|h| &h.unread), "localNotMeasured": self.local.as_ref().err(), "typed": self.typed.as_ref().map(Coverage::json),
            "landing": self.landing.as_ref().ok().and_then(Option::as_ref).map(|l| json!({"id": l.id, "steps": l.steps})),
            "landingNotMeasured": self.landing.as_ref().err(), "ci": ci,
        })
    }
}

/// The step a job is in, and since when.
fn running_step(j: &JobTimes) -> Option<(&str, Micros)> {
    let step = j.steps.iter().rev().find(|s| s.started.is_some() && s.completed.is_none())?;
    Some((&step.name, step.started?))
}

fn ci_lines(run: &RunInfo, jobs: &Result<Vec<JobTimes>, String>, now: Micros) -> Vec<String> {
    let head = format!("  run {}  {} on {}", run.id, run.workflow(), run.head_branch);
    let jobs = match jobs {
        Ok(jobs) => jobs,
        Err(why) => return vec![format!("{head}: not measured: {why}")],
    };
    let over: Vec<&JobTimes> = jobs.iter().filter(|j| !j.conclusion.is_empty()).collect();
    let good = |j: &JobTimes| matches!(j.conclusion.as_str(), "success" | "skipped");
    let red: Vec<&str> = over.iter().filter(|j| !good(j)).map(|j| j.name.as_str()).collect();
    let going: Vec<&JobTimes> = jobs.iter().filter(|j| j.conclusion.is_empty() && j.started.is_some()).collect();
    let mut out = vec![format!(
        "{head}: {} of {} jobs over, {} run, {} wait",
        over.len(),
        jobs.len(),
        going.len(),
        jobs.len() - over.len() - going.len()
    )];
    if !red.is_empty() {
        out.push(format!("    not green: {} (./dev runs log {} --errors)", red.join(", "), run.id));
    }
    for j in going {
        let took = human(now - j.started.unwrap_or(now));
        let step = running_step(j).map_or_else(
            || "between two steps".into(),
            |(name, at)| format!("{name} for {}", human(now - at)),
        );
        out.push(format!("    {}  {took}  {step}", j.name));
    }
    out
}
