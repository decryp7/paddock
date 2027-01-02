//! Two things the executor and its row cap need: how often a running step is looked at, and the one line that says how a step went.
//!
//! What ends a step that stopped making progress is the hang detector of `run` ([`super::budget::hang_limit`]), and behind it the
//! gate's row cap ([`crate::run_step::ROW_CAP`]).

use std::time::Duration;

/// How often the row cap looks at a running step. A second is nothing next to the cap.
pub const WATCH_POLL: Duration = Duration::from_secs(1);

/// One step's phases with their durations, one line (ER-27): waiting for a free machine, running, and how it ended; the guard that ended it
/// is named when one did.
pub fn phase_line(id: &str, queued: Option<f64>, ran: f64, how: &str, guard: Option<&str>) -> String {
    let queued = queued.map_or(String::new(), |q| format!("queued {q:.1} s, "));
    let guard = guard.map_or(String::new(), |g| format!("; ended by guard: {g}"));
    format!("pre-push: {id}: {queued}ran {ran:.1} s; ended: {how}{guard}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phase_line_has_the_durations_and_names_the_guard() {
        assert_eq!(
            phase_line("doctest crates", Some(12.34), 45.6, "exit 0", None),
            "pre-push: doctest crates: queued 12.3 s, ran 45.6 s; ended: exit 0"
        );
        let line = phase_line("clippy crates", None, 3.0, "timed out after 5 s of running", Some("row cap"));
        assert!(line.contains("ran 3.0 s") && line.ends_with("ended by guard: row cap"), "{line}");
    }
}
