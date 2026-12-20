//! The event file of one `./dev land` run (`events.clef`, one CLEF line per event, [`crate::land::events`]) as spans: every step has a
//! start and an end event that share an `EventId`. A start with no end (the landing was killed) is a span with no result.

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
        let id = v["EventId"].as_str().unwrap_or("").to_string();
        match v["Event"].as_str() {
            Some("start") if !id.is_empty() => open.push((
                id,
                LandingSpan {
                    step: v["Step"].as_str().unwrap_or("").into(),
                    branch: v["Branch"].as_str().unwrap_or("").into(),
                    start: at,
                    end: None,
                    outcome: None,
                },
            )),
            Some("end") => {
                if let Some(i) = open.iter().position(|(o, _)| *o == id) {
                    let (_, mut s) = open.remove(i);
                    s.end = Some(at);
                    s.outcome = v["Outcome"].as_str().map(str::to_string);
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

/// Whether the file's text says it dispatched or waited for run `run` (a `Run` field of an event, written by `Events::run`).
pub fn names_run(text: &str, run: u64) -> bool {
    text.lines()
        .take(MAX_LINES)
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .any(|v| v["Event"] == "run" && v["Run"].as_u64() == Some(run))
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
