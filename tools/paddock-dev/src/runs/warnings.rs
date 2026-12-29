//! Every warning a run printed, once, at its end (`./dev runs log <run> --warnings`; a landing says it when its run is over). A helper that
//! should be live and is not, the compile cache before all others, makes a run slow and leaves it green, so nobody sees its one line in the log
//! of one job. Pure: logs go in, lines come out. It judges nothing.

use super::programs::time;
use crate::looked::Looked;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// How many warnings are named; the rest are counted.
const MOST: usize = 30;

/// One warning and the jobs that said it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    /// Its text, as the first job said it.
    pub text: String,
    /// How often it was said.
    pub times: usize,
    /// The jobs, each once.
    pub jobs: Vec<String>,
    /// It is about a helper that should be live ([`crate::run_settings::Settings::helpers`]).
    pub helper: bool,
}

/// The text of a line that is a warning; `None` for every other one, also for the line of a script that would print one.
fn said(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix("::warning")?;
    let text = rest
        .strip_prefix("::")
        .or_else(|| rest.strip_prefix(' ')?.split_once("::").map(|(_, t)| t))?;
    Some(text.trim()).filter(|t| !t.is_empty())
}

/// The lines of a log that are warnings. One that ends with a colon says the rest in the line below it, and gets that line.
pub fn lines(log: &str) -> Vec<String> {
    let mut lines = log.lines().map(crate::log_text::plain).peekable();
    let mut out = Vec::new();
    while let Some(line) = lines.next() {
        let Some(text) = said(&line) else { continue };
        let goes_on = text.ends_with(':');
        match lines.peek().filter(|below| goes_on && said(below).is_none()) {
            Some(below) => out.push(format!("{} {}", line.trim_end(), below.trim())),
            None => out.push(line),
        }
    }
    out
}

/// Whether a warning is a check's finding about a place in the code (`src/a.rs:12: ...`): the check that said it is where it is read.
fn of_a_place(text: &str) -> bool {
    let mut parts = text.split(':');
    let file = parts.next().unwrap_or("");
    let line = parts.next().unwrap_or("");
    file.contains(['.', '/']) && !file.contains(' ') && !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit())
}

/// The findings about places in the code among the warnings of a run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Places {
    /// How many.
    pub count: usize,
    /// In which jobs.
    pub jobs: Vec<String>,
}

/// The warnings of `logs` (a job's name, the lines of its log), the helpers' first, then by how often they were said. Two that differ only in
/// their numbers are one. `helpers` are words of the warnings about a helper, in lower case.
pub fn collect<'a>(logs: impl IntoIterator<Item = (&'a str, Vec<String>)>, helpers: &[String]) -> (Vec<Warning>, Places) {
    let mut of: BTreeMap<String, Warning> = BTreeMap::new();
    let mut places = Places::default();
    for (job, lines) in logs {
        for text in lines.iter().filter_map(|l| said(l)) {
            if of_a_place(text) {
                places.count += 1;
                if places.jobs.last().is_none_or(|j| j != job) {
                    places.jobs.push(job.into());
                }
                continue;
            }
            let same = super::seen::without_numbers(text);
            let low = text.to_lowercase();
            let w = of.entry(same).or_insert_with(|| Warning {
                text: text.into(),
                times: 0,
                jobs: Vec::new(),
                helper: helpers.iter().any(|h| low.contains(h.as_str())),
            });
            w.times += 1;
            if w.jobs.last().is_none_or(|j| j != job) {
                w.jobs.push(job.into());
            }
        }
    }
    let mut out: Vec<Warning> = of.into_values().collect();
    out.sort_by(|a, b| (b.helper, b.times).cmp(&(a.helper, a.times)).then_with(|| a.text.cmp(&b.text)));
    (out, places)
}

/// The summary: `compiled` is the time the recorded compile steps of a job took, what a helper that is not live costs at most; of a job whose
/// record could not be read the reason. `looked` is the logs that were searched.
pub fn text(all: &[Warning], places: &Places, compiled: &BTreeMap<String, Result<u64, String>>, looked: &Looked) -> Vec<String> {
    let mut out = vec![match all.len() {
        0 => looked.none("`::warning` line"),
        n => format!(
            "{n} different {} in {}:",
            if n == 1 { "warning" } else { "warnings" },
            looked.those()
        ),
    }];
    for w in all.iter().take(MOST) {
        let times = if w.times > 1 {
            format!(" ({} times)", w.times)
        } else {
            String::new()
        };
        // conformance: dropped-error — `without` names each of these jobs with its reason
        let known: Vec<u64> = w.jobs.iter().filter_map(|j| compiled.get(j)?.clone().ok()).collect();
        let without = w.jobs.iter().filter_map(|j| match compiled.get(j) {
            Some(Ok(_)) => None,
            Some(Err(why)) => Some(format!("{j}: {why}")),
            None => Some(j.clone()),
        });
        let records = Looked::at(&known, "record of these jobs", "records of these jobs").without(without);
        let cost = match (w.helper, known.iter().sum()) {
            (false, _) => String::new(),
            (true, 0) => format!("; what it cost: {}", records.none("compile step")),
            (true, ms) => format!("; the compile steps of these jobs took {}{}", time(ms), records.missed()),
        };
        let mark = if w.helper { "HELPER NOT LIVE: " } else { "" };
        out.push(format!("  {mark}{}{times}, in {}{cost}", w.text, w.jobs.join(", ")));
    }
    if all.len() > MOST {
        out.push(format!("  and {} more", all.len() - MOST));
    }
    if places.count > 0 {
        out.push(format!(
            "  and {} findings of checks about places in the code, in {}",
            places.count,
            places.jobs.join(", ")
        ));
    }
    out
}

/// The same for a program.
pub fn json(all: &[Warning]) -> Value {
    all.iter()
        .map(|w| json!({"text": w.text, "times": w.times, "jobs": w.jobs, "helper": w.helper}))
        .collect()
}
