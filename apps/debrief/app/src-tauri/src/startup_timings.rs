//! Start-up timings (Paddock rule 16): when the process started, setup finished, the main window was created and drew its first
//! picture, when its work was loaded and when the person could work. Logged once per start as one structured "Startup timings" line.
//!
//! The marks are milliseconds since the process start (the first line of `main`). Only the first time of a mark counts.
//!
//! [`Timeline`] is pure (times are passed in); [`StartupTimings`] is the service around it.

use crate::app::App;
use serde::Serialize;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// A point of the start, in the order it normally happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Mark {
    ProcessStart,
    /// The services are made.
    SetupDone,
    WindowCreated,
    /// The main window drew its first picture.
    FirstPaint,
    /// What the main window opens at the start is loaded.
    WorkspaceLoaded,
    /// It is drawn: the person can work.
    FirstInteractive,
}

impl Mark {
    pub const ALL: [Mark; 6] = [
        Mark::ProcessStart,
        Mark::SetupDone,
        Mark::WindowCreated,
        Mark::FirstPaint,
        Mark::WorkspaceLoaded,
        Mark::FirstInteractive,
    ];

    fn name(self) -> &'static str {
        match self {
            Mark::ProcessStart => "processStart",
            Mark::SetupDone => "setupDone",
            Mark::WindowCreated => "windowCreated",
            Mark::FirstPaint => "firstPaint",
            Mark::WorkspaceLoaded => "workspaceLoaded",
            Mark::FirstInteractive => "firstInteractive",
        }
    }
}

/// One mark of the reply: its name and milliseconds since the process start.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkAt {
    pub mark: Mark,
    pub ms: u64,
}

/// One step of `setup` and how long it took.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepTook {
    pub step: &'static str,
    pub ms: u64,
}

/// The `startup_timings` reply.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupReport {
    /// The marks reached so far, in [`Mark`] order.
    pub marks: Vec<MarkAt>,
    /// `setup`'s steps in the order they ran.
    pub steps: Vec<StepTook>,
    /// Every mark was reached.
    pub complete: bool,
}

/// The marks and steps of one start (pure: every time is passed in, as ms since the process start).
#[derive(Debug, Default, Clone)]
pub struct Timeline {
    marks: Vec<(Mark, u64)>,
    steps: Vec<(&'static str, u64)>,
    /// The end of the last step (ms).
    step_from: u64,
    logged: bool,
}

impl Timeline {
    /// Records `mark` at `ms` unless it was recorded already (the first start counts). Returns whether it was new.
    pub fn mark(&mut self, mark: Mark, ms: u64) -> bool {
        if self.at(mark).is_some() {
            return false;
        }
        self.marks.push((mark, ms));
        true
    }

    pub fn at(&self, mark: Mark) -> Option<u64> {
        self.marks.iter().find(|(m, _)| *m == mark).map(|(_, ms)| *ms)
    }

    /// Starts timing steps at `ms` (the process start by default).
    #[cfg(test)]
    pub fn steps_from(&mut self, ms: u64) {
        self.step_from = ms;
    }

    /// Ends step `name` at `ms` (it ran since the previous step ended).
    pub fn step(&mut self, name: &'static str, ms: u64) {
        self.steps.push((name, ms.saturating_sub(self.step_from)));
        self.step_from = ms;
    }

    pub fn complete(&self) -> bool {
        Mark::ALL.iter().all(|m| self.at(*m).is_some())
    }

    /// True once, when the timeline became complete: the moment to log it.
    pub fn take_log(&mut self) -> bool {
        if self.logged || !self.complete() {
            return false;
        }
        self.logged = true;
        true
    }

    pub fn report(&self) -> StartupReport {
        let marks = Mark::ALL
            .iter()
            .filter_map(|m| self.at(*m).map(|ms| MarkAt { mark: *m, ms }))
            .collect();
        let steps = self.steps.iter().map(|(step, ms)| StepTook { step, ms: *ms }).collect();
        StartupReport {
            marks,
            steps,
            complete: self.complete(),
        }
    }

    /// The steps as `name=ms` pairs, slowest first (the log line's `Steps` field).
    pub fn steps_text(&self) -> String {
        let mut steps = self.steps.clone();
        steps.sort_by_key(|s| std::cmp::Reverse(s.1));
        steps.iter().map(|(n, ms)| format!("{n}={ms}")).collect::<Vec<_>>().join(" ")
    }
}

/// When the process started: set by the first line of `run`, else when first asked (tests).
static PROCESS_START: OnceLock<Instant> = OnceLock::new();

/// Remembers the process start. Call first thing in `run`.
pub fn process_started() {
    let _ = PROCESS_START.get_or_init(Instant::now);
}

fn process_start() -> Instant {
    *PROCESS_START.get_or_init(Instant::now)
}

/// The start's timeline.
pub struct StartupTimings {
    t0: Instant,
    timeline: Mutex<Timeline>,
}

impl Default for StartupTimings {
    fn default() -> Self {
        let mut timeline = Timeline::default();
        timeline.mark(Mark::ProcessStart, 0);
        StartupTimings {
            t0: process_start(),
            timeline: Mutex::new(timeline),
        }
    }
}

impl StartupTimings {
    /// Milliseconds since the process start.
    pub fn now_ms(&self) -> u64 {
        u64::try_from(self.t0.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn with<T>(&self, f: impl FnOnce(&mut Timeline) -> T) -> T {
        f(&mut crate::sync::lock(&self.timeline))
    }

    /// Records `mark` now.
    pub fn mark(&self, mark: Mark) {
        let ms = self.now_ms();
        if self.with(|t| t.mark(mark, ms) && t.take_log()) {
            self.log();
        }
    }

    /// Ends `setup` step `name` now.
    pub fn step(&self, name: &'static str) {
        let ms = self.now_ms();
        self.with(|t| t.step(name, ms));
    }

    pub fn report(&self) -> StartupReport {
        self.with(|t| t.report())
    }

    /// The one "Startup timings" line.
    fn log(&self) {
        let (t, steps) = self.with(|t| (t.clone(), t.steps_text()));
        let at = |m: Mark| t.at(m).unwrap_or_default();
        log::info!(
            SetupDoneMs = at(Mark::SetupDone),
            WindowCreatedMs = at(Mark::WindowCreated),
            FirstPaintMs = at(Mark::FirstPaint),
            WorkspaceLoadedMs = at(Mark::WorkspaceLoaded),
            FirstInteractiveMs = at(Mark::FirstInteractive),
            Steps = steps.as_str();
            "Startup timings: {}",
            Mark::ALL.iter().skip(1).map(|m| format!("{} {} ms", m.name(), at(*m))).collect::<Vec<_>>().join(", ")
        );
    }
}

/// Records `mark` now.
pub fn mark(app: &App, mark: Mark) {
    let t = app.state::<StartupTimings>();
    t.mark(mark);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full() -> Timeline {
        let mut t = Timeline::default();
        for (i, m) in Mark::ALL.iter().enumerate() {
            t.mark(*m, i as u64 * 100);
        }
        t
    }

    #[test]
    fn the_first_time_of_a_mark_counts() {
        let mut t = Timeline::default();
        assert!(t.mark(Mark::FirstPaint, 300));
        assert!(!t.mark(Mark::FirstPaint, 900));
        assert_eq!(t.at(Mark::FirstPaint), Some(300));
    }

    #[test]
    fn the_timeline_is_logged_once_when_complete() {
        let mut t = Timeline::default();
        for m in &Mark::ALL[..5] {
            t.mark(*m, 1);
            assert!(!t.take_log(), "logged before {m:?} was the last mark");
        }
        t.mark(Mark::FirstInteractive, 2);
        assert!(t.take_log());
        assert!(!t.take_log());
    }

    #[test]
    fn the_report_lists_marks_in_order_and_steps_as_they_ran() {
        let mut t = Timeline::default();
        t.mark(Mark::FirstPaint, 500);
        t.mark(Mark::ProcessStart, 0);
        t.steps_from(10);
        t.step("logging", 25);
        t.step("ai", 80);
        let r = t.report();
        assert_eq!(
            r.marks.iter().map(|m| m.mark).collect::<Vec<_>>(),
            vec![Mark::ProcessStart, Mark::FirstPaint]
        );
        assert_eq!(r.steps, vec![StepTook { step: "logging", ms: 15 }, StepTook { step: "ai", ms: 55 }]);
        assert!(!r.complete);
        assert_eq!(t.steps_text(), "ai=55 logging=15");
        assert!(full().report().complete);
    }

    #[test]
    fn the_report_names_marks_and_steps() {
        let mut t = Timeline::default();
        t.mark(Mark::FirstInteractive, 7);
        t.steps_from(0);
        t.step("menu", 3);
        let v = serde_json::to_value(t.report()).unwrap();
        assert_eq!(
            v,
            serde_json::json!({ "marks": [{ "mark": "firstInteractive", "ms": 7 }], "steps": [{ "step": "menu", "ms": 3 }], "complete": false })
        );
    }
}
