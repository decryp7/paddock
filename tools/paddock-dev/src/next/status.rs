//! What `./dev next` says about the watch itself.

use devkit_next::{CheckIn, Fact, Idle, Pause, Place, Process, Quiet, Watching, prompt, watching};
use devkit_roadmap::length;

/// What was read about it.
#[derive(Debug, Clone)]
pub struct Watched {
    /// The session that asks; `None`: a person in a terminal.
    pub own: Option<Process>,
    /// Who is watched, or why nobody knows.
    pub place: Result<Option<Place>, String>,
    /// Whether that session runs.
    pub session: Fact<bool>,
    /// Whether its watcher runs.
    pub watcher: Fact<bool>,
    /// The time between two check-ins.
    pub every: CheckIn,
    /// When the last one was.
    pub checked_in: Option<i64>,
    /// When the session was woken last.
    pub woken: Option<i64>,
    /// When nobody is woken.
    pub quiet: Option<Quiet>,
    /// Damaged files that were put aside.
    pub aside: Vec<String>,
    /// The last line of the log, and of what the hook said on its error output.
    pub last: Vec<String>,
}

const HERE: &str = "`./dev next --here` in the session that leads the work";

/// The lines, first what holds now. `clock` writes a time of the day.
pub fn lines(w: &Watched, now: i64, clock: &dyn Fn(i64) -> String) -> Vec<String> {
    let place = match &w.place {
        Err(why) => return vec![format!("WATCHER  not known: {why}")],
        Ok(place) => place.as_ref(),
    };
    let state = watching(place, w.session.clone(), w.watcher.clone(), w.woken);
    let (runs, place) = match (&state, place) {
        (Watching::Runs, Some(place)) => ("runs".to_string(), place),
        (Watching::NotKnown(why), Some(place)) => (format!("not known: {why}"), place),
        (Watching::Idle(why), Some(place)) => (idle(*why, clock), place),
        // says-none: the system says that this process is gone.
        (Watching::Gone, _) => return vec![format!("WATCHER  watches nobody: the session it watched is gone. Next: {HERE}")],
        // says-none: the file with the place was read.
        (_, _) => return vec![format!("WATCHER  watches nobody. Next: {HERE}")],
    };
    let who = match w.own {
        Some(own) if own == place.process => "this session".to_string(),
        _ => format!("the session in process {}", place.process.pid),
    };
    let next = if state == Watching::Runs {
        ""
    } else {
        ". The next normal end of a turn starts it"
    };
    let mut lines = vec![format!("WATCHER  {runs}, for {who} since {}{next}", clock(place.since))];
    // While it runs too: it may have been unable to look or to wake for hours.
    lines.extend(w.last.iter().map(|l| format!("  last said: {l}")));
    lines.push(match w.every {
        CheckIn::Every(secs) => {
            let last = w
                .checked_in
                .map_or(String::new(), |at| format!(", counted from {}", clock(at.min(now))));
            format!("  check-in every {}{last} (git config devkit.checkin)", length(secs))
        }
        // says-none: what the setting does, not what was found.
        CheckIn::Off => {
            "  the check-in is off (git config devkit.checkin), so nobody asks for what no program sees: an idle helper, a finished \
                         part without a reviewer"
                .to_string()
        }
    });
    if let Some(quiet) = w.quiet {
        // says-none: what the setting does, not what was found.
        lines.push(format!("  nobody is woken from {quiet} (git config devkit.quiet)"));
    }
    match (place.jobs, prompt(place.jobs)) {
        (_, Some(missing)) => lines.push(format!("  {missing}")),
        (jobs, None) => lines.push(format!(
            "  the session's own scheduled prompts, which wake it too: {}",
            jobs.unwrap_or(0)
        )),
    }
    lines.extend(
        w.aside
            .iter()
            .map(|path| format!("  a damaged file was put aside: {path}. Look at it, then remove it")),
    );
    lines
}

/// Why no watcher runs.
fn idle(why: Idle, clock: &dyn Fn(i64) -> String) -> String {
    match why {
        Idle::Paused(Pause::Stopped, at) => format!("paused since {}, because a turn was stopped", clock(at)),
        Idle::Paused(Pause::Limit, at) => format!("paused since {}, because the plan's limit is used up", clock(at)),
        Idle::Failed(at) => format!("doesn't run since {}, because a turn failed or was ended by a program", clock(at)),
        // says-none: the record holds the waking, and the place the end of every turn.
        Idle::Woken(at) => format!("doesn't run: it woke the session at {}, and no turn has ended since", clock(at)),
        Idle::Ended => "doesn't run".to_string(),
    }
}

#[cfg(test)]
#[path = "status_tests.rs"]
mod tests;
