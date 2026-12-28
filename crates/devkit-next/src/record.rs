//! What was said already, so that nobody is woken for ever.

use crate::due::Due;
use crate::finding::Judged;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const FORMAT: u32 = 1;
/// How many findings are kept. More than ever stand still at once.
const MOST: usize = 500;
const DAY: i64 = 24 * 3_600;

/// What was seen and said. Times are seconds since the Unix epoch. Whoever keeps it writes [`Record::render`] whole or not at all.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Record {
    format: u32,
    /// By [`crate::Kind::key`].
    findings: BTreeMap<String, Note>,
    /// When somebody was woken for a finding, during the last day.
    wakes: Vec<i64>,
    /// The last check-in.
    checked_in: Option<i64>,
}

/// One finding.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Note {
    /// When it was seen first.
    pub(crate) first: i64,
    /// When it was said last.
    pub(crate) said: Option<i64>,
    /// How often.
    pub(crate) times: u32,
}

impl Record {
    /// Reads what [`Record::render`] wrote.
    ///
    /// # Errors
    /// It is damaged or of another format. Then nobody knows what was said; it is not an empty record.
    pub fn parse(text: &str) -> Result<Record, &'static str> {
        let read: Record = serde_json::from_str(text).map_err(|_| "the record is damaged")?;
        if read.format != FORMAT {
            return Err("the record has another format");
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

    /// The record after a look at `now`. A new finding is noted, and one that is gone is forgotten, so that it is new when it comes back.
    /// While anything is not known, nothing is forgotten. A time after now becomes now: the clock was set back.
    pub fn seen(mut self, judged: &Judged, now: i64) -> Record {
        let keys = |maybe: bool| {
            let found = judged.findings.iter();
            let maybe = judged.maybe.iter().filter(move |_| maybe);
            found.chain(maybe.map(|m| &m.finding)).map(|f| f.kind.key())
        };
        if judged.not_known.is_empty() {
            let still: Vec<String> = keys(true).collect();
            self.findings.retain(|key, _| still.contains(key));
        }
        for key in keys(false) {
            let new = Note {
                first: now,
                ..Note::default()
            };
            self.findings.entry(key).or_insert(new);
        }
        for note in self.findings.values_mut() {
            note.first = note.first.min(now);
            note.said = note.said.map(|at| at.min(now));
        }
        while self.findings.len() > MOST {
            let oldest = self.findings.iter().min_by_key(|(_, n)| n.first);
            let Some(key) = oldest.map(|(key, _)| key.clone()) else {
                break;
            };
            self.findings.remove(&key);
        }
        self.wakes.iter_mut().for_each(|at| *at = (*at).min(now));
        self.wakes.retain(|at| now - at < DAY);
        self.checked_in = self.checked_in.map(|at| at.min(now));
        self
    }

    /// The record after somebody was woken with `due`. It is written before the waking: a cut between the two loses one, and adds none.
    pub fn woke(mut self, due: &Due, now: i64) -> Record {
        for finding in &due.findings {
            let note = self.findings.entry(finding.kind.key()).or_insert(Note {
                first: now,
                ..Note::default()
            });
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

    pub(crate) fn note(&self, key: &str) -> Option<&Note> {
        self.findings.get(key)
    }

    /// How often somebody was woken during the day before the last look.
    pub(crate) fn wakes(&self) -> usize {
        self.wakes.len()
    }

    /// The last check-in.
    pub(crate) fn checked_in(&self) -> Option<i64> {
        self.checked_in
    }
}
