//! The event file of one `./dev land` run (`events.clef`, one CLEF line per event, [`crate::land::events`]) as spans: every step has a
//! start and an end event that share a `SpanId`. A start with no end (the landing was killed) is a span with no result.

use super::model::Micros;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The most event lines read from one file (a file is a few hundred lines; a bigger one is not a landing's).
const MAX_LINES: usize = 100_000;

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
    /// What it said at its end; a red verdict names its run and its reason here, though the step itself is `ok`.
    pub detail: Option<String>,
}

/// The spans of an event file's text and the time of its last event (where a span without an end is cut). Lines that are not events
/// are skipped.
pub fn parse(text: &str) -> (Vec<LandingSpan>, Option<Micros>) {
    let mut open: Vec<(String, LandingSpan)> = Vec::new();
    let mut done: Vec<LandingSpan> = Vec::new();
    let mut last = None;
    for line in text.lines().take(MAX_LINES) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let Some(at) = v["@t"].as_str().and_then(micros) else { continue };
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
            _ => {}
        }
    }
    done.extend(open.into_iter().map(|(_, s)| s));
    done.sort_by_key(|s| (s.start, s.step.clone()));
    (done, last)
}

fn micros(t: &str) -> Option<Micros> {
    crate::rfc3339::parse_ms(t).map(|ms| (ms * 1000.0).round() as Micros)
}

/// The branch of the landing step that waited on run `run`, from the file's text: a `Run` event (`Events::run`) names it, and older
/// files carry it in the wait step (`"What":"wait --ci-run <run>"`). `None` when the file says nothing about this run.
pub fn branch_of_run(text: &str, run: u64) -> Option<String> {
    let events: Vec<Value> = text
        .lines()
        .take(MAX_LINES)
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect();
    let branch = |v: &Value| v["Branch"].as_str().unwrap_or("").to_string();
    // The `Run` event is the one source; a wait step's `What` is read only in files written before that event existed.
    events
        .iter()
        .find(|v| v["Event"] == "run" && v["Run"].as_u64() == Some(run))
        .or_else(|| {
            events
                .iter()
                .find(|v| v["Event"] == "start" && v["Step"] == "wait" && waits_on(v["What"].as_str().unwrap_or(""), run))
        })
        .map(branch)
}

/// The landing's id, which what it started carries too.
pub fn id(text: &str) -> Option<String> {
    let first = text.lines().find_map(|l| serde_json::from_str::<Value>(l).ok())?;
    first["SessionId"].as_str().map(str::to_string)
}

/// Every run the file's landing waited on: its id, the branch and when the landing named it, in the file's order.
pub fn runs(text: &str) -> Vec<(u64, String, Micros)> {
    let mut out: Vec<(u64, String, Micros)> = Vec::new();
    for v in text.lines().take(MAX_LINES).filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
        let (Some(run), Some(at)) = (v["Run"].as_u64(), v["@t"].as_str().and_then(micros)) else {
            continue;
        };
        if v["Event"] == "run" && !out.iter().any(|(r, _, _)| *r == run) {
            out.push((run, v["Branch"].as_str().unwrap_or("").to_string(), at));
        }
    }
    out
}

/// Whether a wait step's `What` (`wait --ci-run 11206`) names exactly run `run`.
fn waits_on(what: &str, run: u64) -> bool {
    let mut words = what.split_whitespace();
    words.by_ref().any(|w| w == "--ci-run") && words.next().and_then(|n| n.parse::<u64>().ok()) == Some(run)
}

/// Whether the file's text says it waited on run `run`.
pub fn names_run(text: &str, run: u64) -> bool {
    branch_of_run(text, run).is_some()
}

/// The steps of the file's landing that belong to run `run`: only those of the branch that waited on it (a file can hold several
/// branches), and the time of the file's last event.
pub fn for_run(text: &str, run: u64) -> (Vec<LandingSpan>, Option<Micros>) {
    let (spans, last) = parse(text);
    match branch_of_run(text, run) {
        Some(branch) => (
            spans.into_iter().filter(|s| s.branch == branch || s.branch.is_empty()).collect(),
            last,
        ),
        None => (Vec::new(), last),
    }
}

/// The newest `events.clef` under `<land folder>/<run folder>/` that names `run`, with its text. Read only; an unreadable folder is
/// skipped.
pub fn find(land_dir: &Path, run: u64) -> Option<(PathBuf, String)> {
    let mut folders: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(land_dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    folders.sort_by(|a, b| b.cmp(a));
    folders.into_iter().find_map(|(_, dir)| {
        let file = dir.join("events.clef");
        let text = std::fs::read_to_string(&file).ok()?;
        names_run(&text, run).then_some((file, text))
    })
}
