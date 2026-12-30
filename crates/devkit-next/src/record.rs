//! What was said already, so that nobody is woken for ever.

use crate::due::{AGAIN, Due};
use crate::finding::{Finding, Judged, hidden};
use crate::kept::{self, Unread};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What was seen and said. Times are seconds since the Unix epoch. Only [`crate::due`] makes a new one, and whoever keeps it writes
/// [`Record::render`] whole or not at all.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Record {
    /// By [`crate::Kind::key`].
    findings: BTreeMap<String, Note>,
    /// When somebody was woken last, for whatever reason.
    woken: Option<i64>,
    /// The last check-in, or the first look.
    checked_in: Option<i64>,
    /// When somebody looked at everything last. Each end of a turn begins a new watcher, and none looks again so soon.
    looked: Option<i64>,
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
    pub fn parse(text: &str) -> Result<Record, Unread> {
        let read: Record = kept::read(text)?;
        let notes = read.findings.values();
        let of_notes = notes.flat_map(|n| [n.begun, n.said]);
        let mut times = of_notes
            .chain([read.checked_in, read.woken, read.looked])
            .flatten();
        if times.any(|at| at < 0) {
            return Err(Unread::Damaged);
        }
        Ok(read)
    }

    /// The record as text.
    ///
    /// # Errors
    /// It can't become text. Then nothing may be said, because nobody could know of it later.
    pub fn render(&self) -> Result<String, String> {
        kept::write(self)
    }

    /// The record after somebody was woken at `now` only so that the watch goes on. It counts for the pause, and nothing was said.
    #[must_use]
    pub fn renewed(self, now: i64) -> Record {
        Record {
            woken: Some(now),
            ..self
        }
    }

    /// When the last check-in was, or the first look; `None`: there was no look yet.
    pub fn checked_in(&self) -> Option<i64> {
        self.checked_in
    }

    /// When somebody looked at everything last; `None`: there was no look yet.
    pub fn looked(&self) -> Option<i64> {
        self.looked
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
        // One after now would hold everything back; the clock was wrong then, or is now.
        self.woken = self.woken.filter(|at| *at <= now);
        // Counted from the first look: each end of a turn starts a new watcher, whose own beginning is always new.
        self.checked_in = Some(self.checked_in.unwrap_or(now).min(now));

        self.looked = Some(now);

        let mut here = Vec::new();
        for finding in &judged.findings {
            let key = finding.kind.key();
            let note = self.findings.entry(key.clone()).or_default();
            note.begun.get_or_insert(now);
            here.push(key);
        }
        // What may stand still is not gone, and neither is what a look could not see. Such a look begins no new wait, else a server that
        // answers only now and then would silence a finding for ever.
        here.extend(judged.maybe.iter().map(|m| m.finding.kind.key()));
        self.findings.retain(|key, note| {
            if here.contains(key) || hidden(key, judged) {
                return true;
            }
            note.begun = None;
            note.said.is_some_and(|at| now - at < AGAIN)
        });
        self
    }

    /// The record after somebody was woken with `due` at `now`. Write it before the waking.
    #[must_use]
    pub fn woke(mut self, due: &Due, now: i64) -> Record {
        for finding in &due.findings {
            let note = self.findings.entry(finding.kind.key()).or_default();
            note.said = Some(now);
        }
        if !due.is_empty() {
            self.woken = Some(now);
        }
        if due.check_in {
            self.checked_in = Some(now);
        }
        self
    }

    pub(crate) fn note(&self, finding: &Finding) -> Option<&Note> {
        self.findings.get(&finding.kind.key())
    }

    /// When somebody was woken last.
    pub fn woken(&self) -> Option<i64> {
        self.woken
    }
}
