//! What was said already, so that nobody is woken for ever.

use crate::due::{AGAIN, Due};
use crate::finding::{Finding, Judged};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const FORMAT: u64 = 1;
const DAY: i64 = 24 * 3_600;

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

/// One finding that stands there, or that was said a short while ago.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Note {
    /// Since when it has stood without a gap; `None`: it is gone now.
    pub(crate) begun: Option<i64>,
    /// When it was said last.
    pub(crate) said: Option<i64>,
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
        let of_notes = notes.flat_map(|n| [n.begun, n.said]);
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
    ///
    /// It keeps what stands there and what was said so short a while ago that it may not be said again. So nothing has to happen before a
    /// finding can be said, and the record can't grow.
    pub(crate) fn seen(mut self, judged: &Judged, now: i64) -> Record {
        for note in self.findings.values_mut() {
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
            note.begun.get_or_insert(now);
            here.push(key);
        }
        // What may stand still is not gone.
        here.extend(judged.maybe.iter().map(|m| m.finding.kind.key()));
        self.findings.retain(|key, note| {
            if here.contains(key) {
                return true;
            }
            note.begun = None;
            note.said.is_some_and(|at| now - at < AGAIN)
        });
        self
    }

    /// The record after somebody was woken with `due`.
    pub(crate) fn woke(mut self, due: &Due, now: i64) -> Record {
        for finding in &due.findings {
            let note = self.findings.entry(finding.kind.key()).or_default();
            note.said = Some(now);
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
