//! What was said already, so that nobody is woken for ever.

use crate::due::Due;
use crate::finding::{Finding, Judged, What};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const FORMAT: u64 = 1;
/// How many findings are kept. More than ever stand still at once.
const MOST: usize = 500;
const HOUR: i64 = 3_600;
const DAY: i64 = 24 * HOUR;
/// How long a finding must be gone before it is a new one when it comes back. A shorter gap is somebody who looked at it, or two landings
/// that follow each other.
const GONE: i64 = 2 * HOUR;

/// What was seen and said. Times are seconds since the Unix epoch. Only [`crate::due`] makes a new one, and whoever keeps it writes
/// [`Record::render`] whole or not at all.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Record {
    format: u64,
    /// By [`crate::Kind::key`].
    findings: BTreeMap<String, Note>,
    /// When somebody was woken for a finding, during the last day.
    wakes: Vec<i64>,
    /// The last check-in, or the first look.
    checked_in: Option<i64>,
}

/// One finding.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Note {
    /// The entry it is about.
    entry: Option<u32>,
    /// Since when it has stood without a gap; `None`: it is gone now.
    pub(crate) begun: Option<i64>,
    /// When it was seen last.
    seen: i64,
    /// When it was said last.
    pub(crate) said: Option<i64>,
    /// How often.
    pub(crate) times: u32,
}

impl Record {
    /// Reads what [`Record::render`] wrote.
    ///
    /// # Errors
    /// It is damaged or of another version. Then nobody knows what was said; it is not an empty record.
    pub fn parse(text: &str) -> Result<Record, &'static str> {
        const DAMAGED: &str = "the record is damaged";
        let read: serde_json::Value = serde_json::from_str(text).map_err(|_| DAMAGED)?;
        match read["format"].as_u64() {
            Some(FORMAT) => {}
            Some(_) => return Err("another version of the devkit wrote the record"),
            None => return Err(DAMAGED),
        }
        let read: Record = serde_json::from_value(read).map_err(|_| DAMAGED)?;
        let notes = read.findings.values();
        let of_notes = notes.flat_map(|n| [Some(n.seen), n.begun, n.said]);
        let mut times = of_notes.chain([read.checked_in]).flatten();
        if times.any(|at| at < 0) || read.wakes.iter().any(|at| *at < 0) {
            return Err(DAMAGED);
        }
        Ok(read)
    }

    /// The record as text.
    ///
    /// # Errors
    /// It can't become text. Then nothing may be said, because nobody could know of it later.
    pub fn render(&self) -> Result<String, String> {
        let whole = Record {
            format: FORMAT,
            ..self.clone()
        };
        serde_json::to_string(&whole).map_err(|e| e.to_string())
    }

    /// The record after a look at `now`. A time after now becomes now: the clock was set back.
    pub(crate) fn seen(mut self, judged: &Judged, now: i64) -> Record {
        for note in self.findings.values_mut() {
            note.seen = note.seen.min(now);
            note.begun = note.begun.map(|at| at.min(now));
            note.said = note.said.map(|at| at.min(now));
        }
        self.wakes.iter_mut().for_each(|at| *at = (*at).min(now));
        self.wakes.retain(|at| now - at < DAY);
        // Counted from the first look: each end of a turn starts a new watcher, whose own beginning is always new.
        self.checked_in = Some(self.checked_in.unwrap_or(now).min(now));

        let mut here = Vec::new();
        for finding in &judged.findings {
            let key = finding.kind.key();
            let note = self.findings.entry(key.clone()).or_default();
            note.entry = finding.kind.entry();
            note.begun.get_or_insert(now);
            here.push(key);
        }
        // What may stand still is not gone.
        here.extend(judged.maybe.iter().map(|m| m.finding.kind.key()));
        self.findings.retain(|key, note| {
            if here.contains(key) {
                note.seen = now;
                return true;
            }
            let hidden = hidden(judged, note.entry);
            if !hidden {
                note.begun = None;
            }
            now - note.seen < if hidden { DAY } else { GONE }
        });
        while self.findings.len() > MOST {
            let oldest = self.findings.iter().min_by_key(|(_, n)| n.seen);
            let Some(key) = oldest.map(|(key, _)| key.clone()) else {
                break;
            };
            self.findings.remove(&key);
        }
        self
    }

    /// The record after somebody was woken with `due`.
    pub(crate) fn woke(mut self, due: &Due, now: i64) -> Record {
        for finding in &due.findings {
            let note = self.findings.entry(finding.kind.key()).or_default();
            note.said = Some(now);
            note.times += 1;
        }
        if !due.findings.is_empty() {
            self.wakes.push(now);
        }
        if due.check_in {
            self.checked_in = Some(now);
        }
        self
    }

    pub(crate) fn note(&self, finding: &Finding) -> Option<&Note> {
        self.findings.get(&finding.kind.key())
    }

    /// How often somebody was woken during the day before the last look.
    pub(crate) fn wakes(&self) -> usize {
        self.wakes.len()
    }

    /// The last check-in, or the first look.
    pub(crate) fn checked_in(&self) -> Option<i64> {
        self.checked_in
    }
}

/// Whether a finding about `entry` (`None`: about no single one) could be there without being said, because a fact that it needs is not
/// known. What is not known about another entry hides nothing.
fn hidden(judged: &Judged, entry: Option<u32>) -> bool {
    judged.not_known.iter().any(|n| {
        let mine = entry.is_some_and(|e| n.entries.contains(&e));
        match n.what {
            What::Roadmap | What::Landing | What::Nightly => true,
            What::Runs => mine,
            // A free place is said only when it is known that nothing can land.
            What::Clearance | What::Stopped => mine || entry.is_none(),
        }
    })
}
