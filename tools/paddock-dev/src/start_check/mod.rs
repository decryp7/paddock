//! `./dev start-check`: a job starts only on a healthy machine (user decisions 688 and 689; ER-21, ER-22, ER-33).
//!
//! Between 2026-11 and 2026-12 the same few faults of the Linux runner failed whole runs: a job container that shared its host's network
//! (run 10728), an Actions cache service that did not answer (runs 10722, 10725), a store that took no writes (runs 9381, 9388). Each
//! showed up deep inside some job, as a red that looked like a code failure until a person read the log. This command asks the machine
//! first, once per run in the plan job and once per job for what differs for it, and ends with one typed infrastructure verdict that the
//! CI verdict reader recognises ([`crate::ci_runs::infra::START_CHECK_FAILED_LINE`]), so only the affected jobs are rerun.
//!
//! One command for every OS, in CI and on a person's machine. What a job needs is **declared** by the job: `--needs <id>,...`. What each
//! need checks is declared in the register (`docs/prerequisites.toml`, entries with `scope = "start"`): its id, what it is, the next step
//! and one **kind** of a fixed set ([`registry::Kind`]): the store answers, a small upload and download round trip, the Actions cache
//! answers, the job has a network of its own, or a program at its version (the register's existing command check). Addresses and keys are
//! never in the register: they come from the settings and the job's environment, through their owners ([`world`]).
//!
//! Output: one line per need, then, when a need failed, one `::error::infra: start check failed: ...` line with the first cause and its
//! next step (the typed verdict). A need whose precondition is not there (no key in this step, a tag run that never reads the store, a
//! machine that is not a Linux container) is `NOT MEASURED`, never a pass (ER-33). Nothing is retried: a look that fails is the finding.

pub mod world;

use crate::prerequisites::registry::{Check, Kind, OnFailure, Registry, Scope};
use std::time::{Duration, Instant};

/// The line every failed start check ends with, after `::error::`: [`crate::ci_runs::infra`] classifies a job whose log has it as an
/// infrastructure fault.
pub const VERDICT: &str = "infra: start check failed";

/// What one need found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// The machine has it.
    Ok,
    /// It does not apply to this job (a container network on a host runner): said so, never a pass.
    NotApplicable(String),
    /// It cannot be told here (the precondition is missing); never a pass.
    NotMeasured(String),
    /// The machine does not have it, with the cause.
    Failed(String),
}

/// What a need is asked of: one method per fixed kind. The real machine is [`world::Real`]; the tests give a fake.
pub trait World {
    /// [`Kind::ServerAnswers`]: the CI server the job reports to.
    fn server_answers(&self) -> Seen;
    /// [`Kind::RoundTrip`]: the results service the job uploads through, asked with the job's own token.
    fn round_trip(&self) -> Seen;
    /// [`Kind::StoreAnswers`]: the compile-cache store.
    fn store_answers(&self) -> Seen;
    /// [`Kind::StoreRoundTrip`]: a small object put, read back and deleted in the compile-cache store.
    fn store_round_trip(&self) -> Seen;
    /// [`Kind::ActionsCache`].
    fn actions_cache(&self) -> Seen;
    /// [`Kind::OwnNetwork`].
    fn own_network(&self) -> Seen;
    /// A program at its version: `argv` run, its output must contain `expect`.
    fn program(&self, argv: &[String], expect: &str) -> Seen;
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

/// The `start` entries `ids` name, each once, in register order. An id that is unknown or is not a start entry is an error that names
/// the known ones (a typo is never a silent skip, ER-33).
fn wanted<'a>(reg: &'a Registry, ids: &[String]) -> Result<Vec<&'a crate::prerequisites::registry::Prerequisite>, String> {
    let known: Vec<&str> = reg
        .entries
        .iter()
        .filter(|e| e.scope == Scope::Start)
        .map(|e| e.id.as_str())
        .collect();
    if let Some(bad) = ids.iter().find(|i| !known.contains(&i.as_str())) {
        return Err(format!("`{bad}` is not a start check (known: {})", known.join(", ")));
    }
    Ok(reg.entries.iter().filter(|e| ids.contains(&e.id)).collect())
}

/// Asks `world` for each need of `ids`, in register order, once each, and hands every result to `each` as soon as it is known (the caller
/// prints it at once: a log whose end is lost still has it).
pub fn run_with(reg: &Registry, ids: &[String], world: &dyn World, each: &mut dyn FnMut(&Line)) -> Result<Vec<Line>, String> {
    let mut lines = Vec::new();
    for e in wanted(reg, ids)? {
        let started = Instant::now();
        let seen = match &e.check {
            Check::Start(Kind::ServerAnswers) => world.server_answers(),
            Check::Start(Kind::RoundTrip) => world.round_trip(),
            Check::Start(Kind::StoreAnswers) => world.store_answers(),
            Check::Start(Kind::StoreRoundTrip) => world.store_round_trip(),
            Check::Start(Kind::ActionsCache) => world.actions_cache(),
            Check::Start(Kind::OwnNetwork) => world.own_network(),
            Check::Command { argv, expect } => world.program(argv, expect),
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

/// [`run_with`] with nothing to do per line.
pub fn run(reg: &Registry, ids: &[String], world: &dyn World) -> Result<Vec<Line>, String> {
    run_with(reg, ids, world, &mut |_| {})
}

/// The text of one need's result. The first failure that stops the job also gets the one typed verdict line, with its cause and next step;
/// `verdict_given` says one was already printed. A failure that only warns is a counted warning.
pub fn render_line(reg: &Registry, l: &Line, verdict_given: bool) -> Vec<String> {
    let secs = l.took.as_secs_f64();
    match &l.seen {
        Seen::Ok => vec![format!("start-check: {} ok ({secs:.1} s)", l.id)],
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

/// The exit status: a failed need that stops is a failure, anything not measured is NOT MEASURED, otherwise Ok (a warning-only failure is
/// counted and printed, and the job goes on).
pub fn exit_of(lines: &[Line]) -> paddock_cli::Exit {
    if lines.iter().any(Line::stops) {
        paddock_cli::Exit::Failure
    } else if lines.iter().any(|l| matches!(l.seen, Seen::NotMeasured(_))) {
        paddock_cli::Exit::NotMeasured
    } else {
        paddock_cli::Exit::Ok
    }
}

/// Where the findings of the job are kept for its result record (`ci job-record write` reads this file from the same folder).
pub const FINDINGS_FILE: &str = "start-check.jsonl";

/// `./dev start-check --needs ...` in the checkout at `root`: each line to `out` the moment it is known (or one JSON object at the end when
/// `json`), what could not be run to `err`, and the exit code. Every need that is not ok is also appended to `findings` (a file in the job
/// record's folder) so the record counts it even when the log is cut. The register is read like `worktree ready` reads it.
pub fn command(
    root: &std::path::Path,
    needs: &[String],
    world: &dyn World,
    json: bool,
    findings: Option<&std::path::Path>,
    out: &mut dyn std::io::Write,
    err: &mut dyn std::io::Write,
) -> i32 {
    let reg = match crate::prerequisites::registry::load(root) {
        Ok(Some(r)) => r,
        Ok(None) => {
            let _ = writeln!(
                err,
                "::error::start-check: {} declares no register, so no need can be checked. Next step: run it inside the repository.",
                root.display()
            );
            return 1;
        }
        Err(e) => {
            let _ = writeln!(err, "::error::start-check: {e}");
            return 1;
        }
    };
    let mut verdict_given = false;
    let mut record: Vec<String> = Vec::new();
    let mut each = |l: &Line| {
        let text = render_line(&reg, l, verdict_given);
        if l.stops() {
            verdict_given = true;
        }
        if !json {
            for t in &text {
                let _ = writeln!(out, "{t}");
            }
            let _ = out.flush();
        }
        if !matches!(l.seen, Seen::Ok | Seen::NotApplicable(_)) {
            record.push(finding_json(l).to_string());
        }
    };
    let lines = match run_with(&reg, needs, world, &mut each) {
        Ok(l) => l,
        Err(e) => {
            let _ = writeln!(
                err,
                "::error::start-check: {e}. Next step: name a start entry of docs/prerequisites.toml in `--needs`."
            );
            return 1;
        }
    };
    if let (Some(path), false) = (findings, record.is_empty()) {
        use std::io::Write as _;
        let wrote = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::OpenOptions::new().append(true).create(true).open(path))
            .and_then(|mut f| f.write_all(format!("{}\n", record.join("\n")).as_bytes()));
        if let Err(e) = wrote {
            let _ = writeln!(
                err,
                "::warning::start-check: the findings could not be kept for the job record ({}: {e})",
                path.display()
            );
        }
    }
    if json {
        let verdict = lines
            .iter()
            .find(|l| l.stops())
            .map(|l| render_line(&reg, l, false).last().cloned().unwrap_or_default());
        let data = serde_json::json!({
            "needs": lines.iter().map(finding_json_all).collect::<Vec<_>>(),
            "verdict": verdict,
        });
        let _ = writeln!(out, "{data}");
    }
    exit_of(&lines) as i32
}

fn outcome_of(l: &Line) -> &'static str {
    match (&l.seen, l.on_failure) {
        (Seen::Ok, _) => "ok",
        (Seen::NotApplicable(_), _) => "not applicable",
        (Seen::NotMeasured(_), _) => "not measured",
        (Seen::Failed(_), OnFailure::Warn) => "failed (warn)",
        (Seen::Failed(_), OnFailure::Stop) => "failed",
    }
}

fn finding_json_all(l: &Line) -> serde_json::Value {
    let why = match &l.seen {
        Seen::NotApplicable(w) | Seen::NotMeasured(w) | Seen::Failed(w) => w.as_str(),
        Seen::Ok => "",
    };
    serde_json::json!({"id": l.id, "outcome": outcome_of(l), "why": why, "seconds": l.took.as_secs_f64()})
}

/// One line of the findings file: the same object, for a need that is not ok.
fn finding_json(l: &Line) -> serde_json::Value {
    finding_json_all(l)
}

#[cfg(test)]
mod tests;
