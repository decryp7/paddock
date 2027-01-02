//! The event file of one `./dev land` run (`events.clef`, one CLEF line per event, [`crate::land::events`]) as spans: every step has a
//! start and an end event that share a `SpanId`. A start with no end (the landing was killed) is a span with no result.

use super::model::Micros;
use crate::look;
use paddock_env::{There, there};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The most event lines read from one file (a file is a few hundred lines; a bigger one is not a landing's).
const MAX_LINES: usize = 100_000;

/// The event that says a landing was done with a branch.
pub const BRANCH_OVER: &str = "branch-over";
/// The outcome of a branch that ended the queue.
pub const STOPPED: &str = "stopped";

/// The steps whose meaning a reader needs, by the names that their events carry (`land::Step`; a test holds the two together).
pub const VERDICT: &str = "verdict";
/// The landing waits for the run.
pub const WAIT: &str = "wait";

/// One step of a landing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandingSpan {
    /// The step (`dispatch`, `wait`, `push-main`).
    pub step: String,
    /// The branch it worked on.
    pub branch: String,
    /// Its start.
    pub start: Micros,
    /// Its end; `None` when the file has no end event for it.
    pub end: Option<Micros>,
    /// How it ended (`ok`, `failed`, ...), when it did.
    pub outcome: Option<String>,
    /// The CI run that a wait names.
    pub on_run: Option<u64>,
    /// What it said at its end; a red verdict names its run and its reason here, though the step itself is `ok`.
    pub detail: Option<String>,
}

/// What an event file says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Steps {
    /// The steps, by their start.
    pub spans: Vec<LandingSpan>,
    /// The time of the last event, where a step without an end is cut.
    pub last: Option<Micros>,
    /// Each branch that the landing was done with, and how it ended. Files from before 26 December 2026 do not say it.
    pub over: Vec<(String, String)>,
    /// How many lines are no event and could not be read, a torn last one for example. What they said is missing above.
    pub damaged: usize,
}

/// The events of a file's text, and how many of its lines are none.
fn events(text: &str) -> (Vec<Value>, usize) {
    let mut read = Vec::new();
    let mut damaged = text.lines().skip(MAX_LINES).count();
    for line in text.lines().take(MAX_LINES).filter(|l| !l.trim().is_empty()) {
        match serde_json::from_str(line) {
            Ok(event) => read.push(event),
            // conformance: dropped-error — it is counted, and whoever asks for the steps or searches for a run says how many there are
            Err(_) => damaged += 1,
        }
    }
    (read, damaged)
}

/// Reads an event file's text.
pub fn parse(text: &str) -> Steps {
    let mut open: Vec<(String, LandingSpan)> = Vec::new();
    let mut done: Vec<LandingSpan> = Vec::new();
    let mut last = None;
    let mut over = Vec::new();
    let (events, mut damaged) = events(text);
    for v in events {
        let Some(at) = v["@t"].as_str().and_then(micros) else {
            damaged += 1;
            continue;
        };
        last = Some(last.map_or(at, |l: Micros| l.max(at)));
        // `EventId` is what files from before December 2026 have; a landing's file is kept 14 days.
        let id = ["SpanId", "EventId"].iter().find_map(|k| v[*k].as_str()).unwrap_or("").to_string();
        match v["Event"].as_str() {
            Some("start") if !id.is_empty() => open.push((
                id,
                LandingSpan {
                    step: v["Step"].as_str().unwrap_or("").into(),
                    branch: v["Branch"].as_str().unwrap_or("").into(),
                    start: at,
                    end: None,
                    outcome: None,
                    on_run: v["What"].as_str().and_then(waited_on),
                    detail: None,
                },
            )),
            Some("end") => {
                if let Some(i) = open.iter().position(|(o, _)| *o == id) {
                    let (_, mut s) = open.remove(i);
                    s.end = Some(at);
                    s.outcome = v["Outcome"].as_str().map(str::to_string);
                    s.detail = v["Detail"].as_str().filter(|d| !d.is_empty()).map(str::to_string);
                    done.push(s);
                }
            }
            Some(BRANCH_OVER) => {
                let word = |key: &str| v[key].as_str().unwrap_or("").to_string();
                over.push((word("Branch"), word("Outcome")));
            }
            _ => {}
        }
    }
    done.extend(open.into_iter().map(|(_, s)| s));
    done.sort_by_key(|s| (s.start, s.step.clone()));
    Steps {
        spans: done,
        last,
        over,
        damaged,
    }
}

/// When these steps moved main; `None` when they did not.
pub fn moved(steps: &[LandingSpan]) -> Option<Micros> {
    let push = steps.iter().find(|s| s.step == "push-main" && s.outcome.as_deref() == Some("ok"));
    push.and_then(|s| s.end)
}

/// How it stands with one branch of a landing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// The landing was done with it, with this word for how.
    Over(String),
    /// The queue stopped at a branch before it. Some of its steps may have been made ready.
    NotStarted,
    /// The landing works on it now, or on one before it.
    Runs,
    /// The landing is gone and never came to an end with it.
    NoEnd,
    /// Why nobody knows.
    NotKnown(String),
}

/// How it stands with each branch of a landing's queue, in the order in which the landing named them. `recorded` is what the record of the landings
/// has for this landing: branch and outcome. `runs` is whether the landing runs now, or why that is not known.
pub fn standings(steps: &Steps, recorded: &[(&str, &str)], runs: Result<bool, &str>) -> Vec<(String, Standing)> {
    let over = |branch: &str| {
        let said = steps.over.iter().map(|(b, how)| (b.as_str(), how.as_str()));
        said.chain(recorded.iter().copied()).find(|(b, _)| *b == branch).map(|(_, how)| how)
    };
    let mut branches: Vec<&str> = Vec::new();
    // The step that tries the whole queue has all its names in one, with spaces between them, which no branch's name can have. A queue that
    // ended early may have named a branch only there.
    for branch in steps
        .spans
        .iter()
        .filter(|s| !s.branch.contains(' '))
        .flat_map(|s| s.branch.split_whitespace())
    {
        if !branches.contains(&branch) {
            branches.push(branch);
        }
    }
    // A branch that is stopped ends the queue.
    let stopped = steps.over.iter().any(|(_, how)| how == STOPPED) || recorded.iter().any(|(_, how)| *how == STOPPED);
    let standing = |branch: &str| match (over(branch), runs) {
        (Some(how), _) => Standing::Over(how.to_string()),
        (None, _) if stopped => Standing::NotStarted,
        (None, Ok(true)) => Standing::Runs,
        (None, _) if steps.damaged > 0 => Standing::NotKnown(format!("{} lines of its events cannot be read", steps.damaged)),
        (None, Ok(false)) => Standing::NoEnd,
        (None, Err(why)) => Standing::NotKnown(format!("whether it still runs is not known: {why}")),
    };
    branches.into_iter().map(|b| (b.to_string(), standing(b))).collect()
}

fn micros(t: &str) -> Option<Micros> {
    crate::rfc3339::parse_ms(t).map(|ms| (ms * 1000.0).round() as Micros)
}

/// The branch of the landing step that waited on run `run` or reused it, from the file's text: a `Run` event (`Events::run`) names it, and older
/// files carry it in the wait step (`"What":"wait --ci-run <run>"`). `None` when the file says nothing about this run.
pub fn branch_of_run(text: &str, run: u64) -> Option<String> {
    let (events, _) = events(text);
    let branch = |v: &Value| v["Branch"].as_str().unwrap_or("").to_string();
    // The `Run` event is the one source; a wait step's `What` is read only in files written before that event existed.
    events
        .iter()
        .find(|v| v["Event"] == "run" && v["Run"].as_u64() == Some(run))
        .or_else(|| {
            events
                .iter()
                .find(|v| v["Event"] == "start" && v["Step"] == "wait" && v["What"].as_str().and_then(waited_on) == Some(run))
        })
        .map(branch)
}

/// The landing's id, which what it started carries too.
pub fn id(text: &str) -> Option<String> {
    events(text).0.first()?["SessionId"].as_str().map(str::to_string)
}

/// Every run the file's landing waited on or reused: its id, the branch and when the landing named it, in the file's order.
pub fn runs(text: &str) -> Vec<(u64, String, Micros)> {
    let mut out: Vec<(u64, String, Micros)> = Vec::new();
    for v in events(text).0 {
        let (Some(run), Some(at)) = (v["Run"].as_u64(), v["@t"].as_str().and_then(micros)) else {
            continue;
        };
        if v["Event"] == "run" && !out.iter().any(|(r, _, _)| *r == run) {
            out.push((run, v["Branch"].as_str().unwrap_or("").to_string(), at));
        }
    }
    out
}

/// The run that a wait step's `What` (`wait --ci-run 11206`) names.
fn waited_on(what: &str) -> Option<u64> {
    let mut words = what.split_whitespace();
    // A word that is no number names no run
    words.by_ref().find(|w| *w == "--ci-run").and_then(|_| words.next()?.parse().ok())
}

/// Whether the file's text says it waited on run `run` or reused it.
pub fn names_run(text: &str, run: u64) -> bool {
    branch_of_run(text, run).is_some()
}

/// What a reader says of a landing with `damaged` lines beside its steps.
pub fn did_more(damaged: usize) -> String {
    let lines = super::log::counted(damaged, "line", "lines");
    format!("whether the landing did more is not known: {lines} of its events cannot be read")
}

/// The steps of the file's landing that belong to run `run`: only those of the branch that it counted for (a file can hold several
/// branches). What else the file says, its damaged lines too, is as in [`parse`].
pub fn for_run(text: &str, run: u64) -> Steps {
    let mut steps = parse(text);
    let branch = branch_of_run(text, run);
    steps
        .spans
        .retain(|s| branch.as_ref().is_some_and(|b| s.branch == *b || s.branch.is_empty()));
    steps
}

/// The newest `events.clef` under `<land folder>/<run folder>/` that names `run`, with its text; `None` when none does and all were read.
///
/// # Errors
/// None that was read names it, and the folder, a file or a line of one could not be read.
pub fn find(land_dir: &Path, run: u64) -> Result<Option<(PathBuf, String)>, String> {
    let folders = match there(look::listing(land_dir)) {
        There::Yes(folders) => folders,
        // No landing ever ran here.
        There::No => return Ok(None),
        There::NotKnown(e) => return Err(format!("{} cannot be read: {e}", land_dir.display())),
    };
    let mut unread = Vec::new();
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for folder in folders {
        let file = folder.path().join("events.clef");
        match there(folder.metadata().and_then(|m| Ok((m.is_dir(), m.modified()?)))) {
            There::Yes((true, made)) => files.push((made, file)),
            // A file beside the landings' folders, or a folder that went meanwhile.
            There::Yes((false, _)) | There::No => {}
            There::NotKnown(e) => unread.push(format!("{} cannot be looked at: {e}", folder.path().display())),
        }
    }
    files.sort_by(|a, b| b.cmp(a));
    for (_, file) in files {
        match there(std::fs::read_to_string(&file)) {
            There::Yes(text) if names_run(&text, run) => return Ok(Some((file, text))),
            There::Yes(text) => {
                let damaged = parse(&text).damaged;
                if damaged > 0 {
                    unread.push(format!("{} of its lines in {} cannot be read", damaged, file.display()));
                }
            }
            // A dry run writes no events.
            There::No => {}
            There::NotKnown(e) => unread.push(format!("{} cannot be read: {e}", file.display())),
        }
    }
    match unread.is_empty() {
        true => Ok(None),
        false => Err(unread.join("; ")),
    }
}
