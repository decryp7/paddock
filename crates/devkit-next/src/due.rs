//! What somebody is woken for, and the brakes.

use crate::finding::{Finding, Judged, Kind};
use crate::record::Record;

const MINUTE: i64 = 60;
/// How long after a finding was said it is said again, as long as it stands there.
pub(crate) const AGAIN: i64 = 120 * MINUTE;
/// How many times a day somebody is woken for findings. Check-ins are counted apart: their own time is their brake.
const A_DAY: usize = 20;

/// What is due now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Due {
    /// The findings to say.
    pub findings: Vec<Finding>,
    /// Whether the time for a check-in has come.
    pub check_in: bool,
}

impl Due {
    /// Whether there is nothing to wake somebody for.
    pub fn is_empty(&self) -> bool {
        self.findings.is_empty() && !self.check_in
    }
}

/// How often somebody is woken without a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckIn {
    /// After so many seconds.
    Every(i64),
    /// Never.
    Off,
}

impl Default for CheckIn {
    fn default() -> CheckIn {
        CheckIn::Every(30 * MINUTE)
    }
}

impl CheckIn {
    /// Reads the setting: `off`, or a time from 5 minutes to 12 hours such as `45m` or `1h30m`.
    ///
    /// # Errors
    /// What is allowed.
    pub fn parse(text: &str) -> Result<CheckIn, &'static str> {
        if text.trim() == "off" {
            return Ok(CheckIn::Off);
        }
        time(text, 5 * MINUTE)
            .map(CheckIn::Every)
            .ok_or("it can be a time from 5m to 12h, such as 45m, or off")
    }
}

/// A time from `least` seconds to 12 hours; `None`: it is no time or another one.
pub(crate) fn time(text: &str, least: i64) -> Option<i64> {
    // conformance: dropped-error — it repeats the text of the setting; the callers say what is allowed instead
    let time = paddock_env::parse_duration(text).ok()?;
    let secs = i64::try_from(time.as_secs()).ok()?;
    (least..=720 * MINUTE).contains(&secs).then_some(secs)
}

/// How long something stands still, seen by the watcher, before somebody is woken for it. What needs hands was silent for longer already.
fn patience(kind: &Kind) -> i64 {
    match kind {
        Kind::Nightly { .. } => 15 * MINUTE,
        _ => 5 * MINUTE,
    }
}

/// What is due at `now` for a watcher that began at `began`, and the record in which it stands as said. Only a finding wakes somebody, never
/// what may stand still or isn't known.
///
/// Write the record at every look, and before the waking: a cut between the two then loses one waking and adds none. Whoever may not wake
/// now, because a question is open, throws both away and asks again later.
///
/// Without a record nobody knows what was said already, so there is only the check-in, counted from the watcher's own beginning. A project
/// that has none yet begins with [`Record::default`]; one that can't be read or written is `None`.
pub fn due(
    judged: &Judged,
    record: Option<Record>,
    every: CheckIn,
    began: i64,
    now: i64,
) -> (Due, Option<Record>) {
    let record = record.map(|r| r.seen(judged, now));
    let findings = match &record {
        // Whoever is woken for one finding hears of everything that stands long enough. Else each would take wakings of its own, and a few
        // that stand all day would use up the day for the others.
        Some(record) if record.wakes() < A_DAY => {
            let waited = |f: &&Finding| waited(f, record, now);
            let all: Vec<Finding> = judged.findings.iter().filter(waited).cloned().collect();
            let due = all.iter().any(|f| may_say(f, record, now));
            if due { all } else { Vec::new() }
        }
        _ => Vec::new(),
    };
    let check_in = match every {
        CheckIn::Off => false,
        CheckIn::Every(secs) => {
            let last = record.as_ref().and_then(Record::checked_in);
            now - last.unwrap_or(began) >= secs
        }
    };
    let due = Due { findings, check_in };
    let record = record.map(|r| r.woke(&due, now));
    (due, record)
}

/// Whether it has stood still for long enough. Its own time doesn't count: a run is red for hours while somebody repairs it, and cleared work
/// waits behind other landings.
fn waited(finding: &Finding, record: &Record, now: i64) -> bool {
    let begun = record.note(finding).and_then(|n| n.begun);
    begun.is_some_and(|at| now - at >= patience(&finding.kind))
}

/// Whether it may be said once more.
fn may_say(finding: &Finding, record: &Record, now: i64) -> bool {
    let said = record.note(finding).and_then(|n| n.said);
    said.is_none_or(|at| now - at >= AGAIN)
}
