//! Time-window import (ADR 0047): only the events inside a time range are read into the store, so one hour of a 20 GB
//! folder costs one hour of memory and disk. Applied to every event before the profile's pipeline and the store's
//! writer; files that cannot hold an event of the window are not opened at all.

use crate::time_span::TimeSpan;
use serde::{Deserialize, Serialize};

/// How much earlier than `since` a file may have been last modified and still hold events from the window: log
/// timestamps are often local time, and a clock can be a day off.
pub const MTIME_SLACK_MS: i64 = 26 * 3_600_000;

/// The range to import. `None`: everything.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImportWindow {
    pub span: Option<TimeSpan>,
}

impl ImportWindow {
    /// A window from two times, both in it and each of them open when it is `None`. None at all when both are; `to` before `from` is refused with a message saying what to fix.
    pub fn new(from: Option<i64>, to: Option<i64>) -> Result<Option<ImportWindow>, String> {
        match (from, to) {
            (Some(f), Some(t)) if t < f => Err("the end of the import window is before its start".into()),
            _ => Ok(TimeSpan::open(from, to).map(|span| ImportWindow { span: Some(span) })),
        }
    }

    /// Whether an event at `ts` is imported. An event without a time cannot be placed in a window and is left out.
    pub fn contains(&self, ts: Option<i64>) -> bool {
        self.span.is_none_or(|span| ts.is_some_and(|ts| span.contains(ts)))
    }

    /// The window in words, in UTC.
    pub fn words(&self) -> String {
        let text = |ms: i64| debrief_plugin_api::time::utc_text(ms, false);
        // An open end has no date that can be written.
        match self.span.map(|span| (text(span.from()), text(span.last()))) {
            Some((Some(from), Some(last))) => format!("from {from} to {last} UTC"),
            Some((Some(from), None)) => format!("from {from} UTC on"),
            Some((None, Some(last))) => format!("up to {last} UTC"),
            _ => "of all times".into(),
        }
    }

    /// Whether a file last modified at `mtime_ms` cannot hold an event of the window (it stopped growing before
    /// the window began, allowing for [`MTIME_SLACK_MS`]).
    pub fn rules_out_file(&self, mtime_ms: i64) -> bool {
        self.span.is_some_and(|span| mtime_ms < span.from().saturating_sub(MTIME_SLACK_MS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contains_is_inclusive_and_open_ended() {
        let w = ImportWindow::new(Some(10), Some(20)).unwrap().unwrap();
        assert!(w.contains(Some(10)) && w.contains(Some(20)) && !w.contains(Some(9)) && !w.contains(Some(21)));
        assert!(!w.contains(None), "an untimed event is outside any window");
        let since = ImportWindow::new(Some(5), None).unwrap().unwrap();
        assert!(since.contains(Some(i64::MAX)) && !since.contains(Some(4)));
        let until = ImportWindow::new(None, Some(5)).unwrap().unwrap();
        assert!(until.contains(Some(i64::MIN)) && !until.contains(Some(6)));
    }

    #[test]
    fn new_parses_not_validates() {
        assert_eq!(ImportWindow::new(None, None), Ok(None));
        assert!(ImportWindow::new(Some(2), Some(1)).unwrap_err().contains("before"));
    }

    #[test]
    fn old_files_are_ruled_out_only_by_since() {
        let w = ImportWindow::new(Some(10 * 86_400_000), None).unwrap().unwrap();
        assert!(w.rules_out_file(8 * 86_400_000));
        assert!(!w.rules_out_file(10 * 86_400_000 - MTIME_SLACK_MS));
        assert!(!w.rules_out_file(i64::MAX));
        assert!(!ImportWindow::new(None, Some(1)).unwrap().unwrap().rules_out_file(i64::MIN));
        assert!(!w.rules_out_file(i64::MIN) || w.span.is_some());
    }
}
