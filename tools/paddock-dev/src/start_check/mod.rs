//! `./dev start-check`: a job asks its machine before it spends time on it (user decisions 688 and 689; ER-21, ER-22, ER-33).
//!
//! One command for every OS, in CI and on a person's machine. What a job needs is **declared** by the job: `--needs <id>,...`. What each
//! need checks is declared in the register (`docs/prerequisites.toml`, entries with `scope = "start"`): its id, what it is, the next step,
//! what a failure does (`on_failure`: `stop` ends the job, `warn` is a counted warning) and one **kind** of a fixed set
//! ([`registry::Kind`]). Addresses and keys are never in the register: they come from the job's environment.
//!
//! Output: one line per need, printed the moment it is known; a failure that stops the job also prints one typed verdict line,
//! `::error::infra: start check failed: <need>: <cause>. Next step: ...`, which [`crate::ci_runs::infra`] reads, so only the affected jobs
//! are rerun. Nothing is retried. A need that cannot be told here (no variable, not a container) is a warning and does not stop the job: it
//! is never a pass and never a failure (ER-33).
//!
//! What it cannot see: the runner's own connection (the log and the job's result: runs 10725 and 10726) and a fault in the middle of a
//! run (run 10722). One look at the start proves only what it looked at.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod world;

use crate::prerequisites::registry::{Check, Kind, OnFailure, Registry, Scope};
use std::time::{Duration, Instant};

/// The line every failed start check ends with, after `::error::`: [`crate::ci_runs::infra`] classifies a job whose log has it as an
/// infrastructure fault.
pub const VERDICT: &str = "infra: start check failed";

/// What one need found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// The machine has it; what was seen, for the log (a first real sample for the tests).
    Ok(String),
    /// It does not apply to this job (a container network on a host runner): said so, never a pass.
    NotApplicable(String),
    /// It cannot be told here (the precondition is missing); never a pass.
    NotMeasured(String),
    /// The machine does not have it, with the cause.
    Failed(String),
}

/// What a need is asked of: one method per fixed kind. The real machine is [`world::Real`]; the tests give a fake.
pub trait World {
    /// [`Kind::ResultsService`].
    fn results_service(&self) -> Seen;
    /// [`Kind::OwnNetwork`].
    fn own_network(&self) -> Seen;
}

/// One need's result.
#[derive(Debug, Clone)]
pub struct Line {
    /// The need's id.
    pub id: String,
    /// What it found.
    pub seen: Seen,
    /// How long the look took (ER-27).
    pub took: Duration,
    /// What a failure does.
    pub on_failure: OnFailure,
}

impl Line {
    /// A failure that stops the job with the typed verdict.
    pub fn stops(&self) -> bool {
        matches!(self.seen, Seen::Failed(_)) && self.on_failure == OnFailure::Stop
    }
}

/// Asks `world` for each need of `ids`, in register order, once each, and hands every result to `each` as soon as it is known (the caller
/// prints it at once: a log whose end is lost still has it). An id that is not a start entry is an error that names the known ones.
pub fn run_with(reg: &Registry, ids: &[String], world: &dyn World, each: &mut dyn FnMut(&Line)) -> Result<Vec<Line>, String> {
    let known: Vec<&str> = reg
        .entries
        .iter()
        .filter(|e| e.scope == Scope::Start)
        .map(|e| e.id.as_str())
        .collect();
    if let Some(bad) = ids.iter().find(|i| !known.contains(&i.as_str())) {
        return Err(format!("`{bad}` is not a start check (known: {})", known.join(", ")));
    }
    let mut lines = Vec::new();
    for e in reg.entries.iter().filter(|e| ids.contains(&e.id)) {
        let started = Instant::now();
        let seen = match &e.check {
            Check::Start(Kind::ResultsService) => world.results_service(),
            Check::Start(Kind::OwnNetwork) => world.own_network(),
            _ => Seen::NotMeasured("the register gives this entry no start check".to_string()),
        };
        let line = Line {
            id: e.id.clone(),
            seen,
            took: started.elapsed(),
            on_failure: e.on_failure,
        };
        each(&line);
        lines.push(line);
    }
    Ok(lines)
}

/// The text of one need's result. The first failure that stops the job also gets the one typed verdict line, with its cause and next step;
/// `verdict_given` says one was already printed. A failure that only warns is a counted warning.
pub fn render_line(reg: &Registry, l: &Line, verdict_given: bool) -> Vec<String> {
    let secs = l.took.as_secs_f64();
    match &l.seen {
        Seen::Ok(seen) => vec![format!("start-check: {} ok ({secs:.1} s): {seen}", l.id)],
        Seen::NotApplicable(why) => vec![format!("start-check: {} not applicable: {why}", l.id)],
        Seen::NotMeasured(why) => vec![format!("::warning::start-check: {} NOT MEASURED: {why}", l.id)],
        Seen::Failed(cause) if l.on_failure == OnFailure::Warn => {
            vec![format!(
                "::warning::start-check: {} FAILED ({secs:.1} s, counted, the job goes on): {cause}",
                l.id
            )]
        }
        Seen::Failed(cause) => {
            let mut out = vec![format!("start-check: {} FAILED ({secs:.1} s): {cause}", l.id)];
            if !verdict_given {
                let next = reg.get(&l.id).map(|e| e.setup.as_str()).unwrap_or_default();
                out.push(format!("::error::{VERDICT}: {}: {cause}. Next step: {next}", l.id));
            }
            out
        }
    }
}

/// `./dev start-check --needs ...` in the checkout at `root`: each line to `out` the moment it is known, what could not be run to `err`,
/// and the exit code: 1 when a need that stops the job failed, else 0 (what could not be told is a warning above).
pub fn command(
    root: &std::path::Path,
    needs: &[String],
    world: &dyn World,
    out: &mut dyn std::io::Write,
    err: &mut dyn std::io::Write,
) -> i32 {
    let reg = match crate::prerequisites::registry::load(root) {
        Ok(Some(r)) => r,
        Ok(None) => {
            paddock_cli::note(
                err,
                &format!(
                    "::error::start-check: {} declares no register. Next step: run it inside the repository.",
                    root.display()
                ),
            );
            return 1;
        }
        Err(e) => {
            paddock_cli::note(err, &format!("::error::start-check: {e}"));
            return 1;
        }
    };
    let mut verdict_given = false;
    let mut each = |l: &Line| {
        for t in render_line(&reg, l, verdict_given) {
            paddock_cli::note(out, &t);
        }
        verdict_given |= l.stops();
    };
    match run_with(&reg, needs, world, &mut each) {
        Ok(lines) => i32::from(lines.iter().any(Line::stops)),
        Err(e) => {
            paddock_cli::note(
                err,
                &format!("::error::start-check: {e}. Next step: name a start entry of docs/prerequisites.toml in `--needs`."),
            );
            1
        }
    }
}

#[cfg(test)]
mod tests;
