//! The page of `./dev overview`, pure: from the facts alone to one HTML file.

use super::facts::{Landing, LandingEnd, Run, RunState};

/// The first line of every overview, by which a file is known to be one.
pub const OVERVIEW_MARK: &str = "<!doctype html><!-- dev overview -->";
/// The most CI runs that ended and are shown.
pub const RUNS: usize = 10;
/// The most landings that are shown with their end.
pub const LANDINGS: usize = 5;
/// The most landings that are shown with the time of their CI run.
pub const BARS: usize = 20;

/// The runs of the list "CI runs": the newest ones that are over. Each is shown with its length.
pub fn shown_runs(runs: &[Run]) -> impl Iterator<Item = &Run> {
    runs.iter().filter(|r| r.state != RunState::Going).take(RUNS)
}

/// The landings of the bars: the newest ones that landed.
pub fn bars(landings: &[Landing]) -> impl Iterator<Item = &Landing> {
    landings.iter().filter(|l| l.end == LandingEnd::Landed).take(BARS)
}
