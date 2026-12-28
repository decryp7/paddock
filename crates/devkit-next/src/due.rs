//! What somebody is woken for, and the brakes.

use crate::finding::{Finding, Judged, Kind};
use crate::record::Record;

const MINUTE: i64 = 60;
/// How often one finding is said: when it is new and once more.
const TIMES: u32 = 2;
/// How long after the first time it is said again.
const AGAIN: i64 = 120 * MINUTE;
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
    let time = paddock_env::parse_duration(text).ok()?;
    let secs = i64::try_from(time.as_secs()).ok()?;
    (least..=720 * MINUTE).contains(&secs).then_some(secs)
}

/// How long something stands still before somebody is woken for it.
fn patience(kind: &Kind) -> i64 {
    match kind {
        Kind::Free { .. } | Kind::Cleared { .. } | Kind::Stopped { .. } | Kind::Changed { .. } => {
            5 * MINUTE
        }
        Kind::Idle { .. } => 10 * MINUTE,
        Kind::Nightly { .. } | Kind::Red { .. } => 15 * MINUTE,
    }
}

/// What is due at `now` for a watcher that began at `began`. Only a finding wakes somebody, never what may stand still or isn't known.
///
/// `record` is `None` when it can't be read or written: then nobody knows what was said already, so there is only the check-in, counted
/// from the watcher's own beginning.
pub fn due(judged: &Judged, record: Option<&Record>, every: CheckIn, began: i64, now: i64) -> Due {
    // Whoever calls this has mostly done it already. It changes nothing the second time, and no time after now is left.
    let record = record.map(|r| r.clone().seen(judged, now));
    let findings = match &record {
        Some(record) if record.wakes() < A_DAY => {
            let due = |f: &&Finding| waited(f, record, now) && may_say(f, record, now);
            judged.findings.iter().filter(due).cloned().collect()
        }
        _ => Vec::new(),
    };
    let check_in = match every {
        CheckIn::Off => false,
        CheckIn::Every(secs) => {
            let last = record.and_then(|r| r.checked_in()).unwrap_or(began);
            now - last >= secs
        }
    };
    Due { findings, check_in }
}

/// Whether it has stood still for long enough: since the time that the roadmap or the run gives, else since it was seen first. A time
/// after now is no time.
fn waited(finding: &Finding, record: &Record, now: i64) -> bool {
    let seen = record.note(&finding.kind.key()).map_or(now, |n| n.first);
    let since = finding.since.filter(|at| *at <= now).unwrap_or(seen);
    now - since >= patience(&finding.kind)
}

/// Whether it may be said once more.
fn may_say(finding: &Finding, record: &Record, now: i64) -> bool {
    let Some(note) = record.note(&finding.kind.key()) else {
        return true;
    };
    let rested = note.said.is_none_or(|at| now - at >= AGAIN);
    note.times < TIMES && rested
}
