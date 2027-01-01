// ci-runs-reader: `ci run-test`, the wait for the tests of its run
//! Waits for the tests of one run, and not for the run's page, which another job makes after them (roadmap 2002).
use super::clippy::ClippyReport;
use super::{Reading, Request, RunReport, proven, reading};
use crate::ci_runs::client::{Client, RunInfo};
use crate::ci_runs::dispatch::Target;
use crate::wait::{OnServer, Outcome, RunLook, Seen};
use paddock_cli::CliError;
use std::io::Write;
use std::time::Duration;

/// Reads a run that the server has just told of.
pub(super) type Ask<'a, R> = &'a dyn Fn(&mut Client<'_>, &RunInfo) -> Result<Reading<R>, String>;

/// Waits for a run and reads it ([`tests_of`], [`clippy_of`]).
pub(super) type Follow<R> = fn(
    &mut dyn crate::http::Http,
    &mut dyn crate::wait::Clock,
    Duration,
    &Target<'_>,
    u64,
    &Request,
    &mut dyn Write,
) -> Result<R, CliError>;

/// Reads the run as soon as its test job has ended. What can't be read yet is looked at again with the next look, and at the latest when the run
/// has ended.
pub(super) struct JobOver<'a, R> {
    /// What the job does, for the texts: "the tests".
    what: &'static str,
    ask: Ask<'a, R>,
    report: Option<R>,
    /// Why the last look could read nothing, though the job may be over.
    unread: Option<String>,
    so_far: crate::ci_runs::so_far::SoFar,
}

impl<'a, R> JobOver<'a, R> {
    /// For a run that `ask` reads.
    pub(super) fn new(what: &'static str, ask: Ask<'a, R>) -> JobOver<'a, R> {
        JobOver {
            what,
            ask,
            report: None,
            unread: None,
            so_far: crate::ci_runs::so_far::SoFar::default(),
        }
    }
}

impl<R> RunLook for JobOver<'_, R> {
    fn look(&mut self, on: OnServer<'_>, run: &serde_json::Value) -> Seen {
        let info = RunInfo::from_json(run);
        let mut client = Client::new(on.http, on.server, on.repo, on.token);
        let mut seen = Seen::default();
        match (self.ask)(&mut client, &info) {
            Ok(Reading::Over(report)) => {
                self.report = Some(*report);
                seen.told = Some(format!("{} of run {} are over", self.what, info.id));
            }
            Ok(Reading::Going(_)) => {
                self.unread = None;
                // conformance: dropped-error — the next look asks for this list again, and its own reading says why when it can't
                if let Ok(Some(jobs)) = client.all_jobs(info.id) {
                    seen.notes.extend(self.so_far.look(&mut client, &jobs));
                }
            }
            Err(why) => {
                // Said again only when it is another reason.
                if self.unread.as_ref() != Some(&why) {
                    seen.notes.push(format!("{why}; it is looked at again"));
                }
                self.unread = Some(why);
            }
        }
        seen
    }
}

/// Waits until the tests of `run` are over, at most until `max` on `clock`, and reads them. A rehearsal waits for its whole run.
///
/// # Errors
/// They were not over in time, or the run could not be watched or read.
pub fn tests_of(
    http: &mut dyn crate::http::Http,
    clock: &mut dyn crate::wait::Clock,
    max: Duration,
    at: &Target<'_>,
    run: u64,
    req: &Request,
    log: &mut dyn Write,
) -> Result<RunReport, CliError> {
    let ask = |client: &mut Client<'_>, info: &RunInfo| {
        let read = reading(client, info, req.stress)?;
        Ok(match read {
            Reading::Over(report) if req.rehearsal => Reading::Over(Box::new(proven(*report))),
            other => other,
        })
    };
    follow(http, clock, max, at, run, ("the tests", !req.rehearsal), &ask, log)
}

/// Waits until Clippy has ended in `run`, as [`tests_of`] waits for tests, and reads what it said.
///
/// # Errors
/// It had not ended in time, or the run could not be watched or read.
pub fn clippy_of(
    http: &mut dyn crate::http::Http,
    clock: &mut dyn crate::wait::Clock,
    max: Duration,
    at: &Target<'_>,
    run: u64,
    req: &Request,
    log: &mut dyn Write,
) -> Result<ClippyReport, CliError> {
    let ask = |client: &mut Client<'_>, info: &RunInfo| super::clippy::reading(client, info, &req.workspace);
    follow(http, clock, max, at, run, ("the findings", true), &ask, log)
}

/// Waits for `run` and reads it with `ask`: as soon as its job is over, or (`false` beside the name of what it does) when the whole run is.
#[allow(clippy::too_many_arguments)]
fn follow<R>(
    http: &mut dyn crate::http::Http,
    clock: &mut dyn crate::wait::Clock,
    max: Duration,
    at: &Target<'_>,
    run: u64,
    (what, job_is_enough): (&'static str, bool),
    ask: Ask<'_, R>,
    log: &mut dyn Write,
) -> Result<R, CliError> {
    let again = format!("Wait on it with `./dev wait --ci-run {run} --to-end --max <duration>`");
    let mut over = JobOver::new(what, ask);
    let probe = crate::wait::CiRunProbe::new(&mut *http, at.server, at.repo, run, at.token.to_string());
    let mut probe = if job_is_enough { probe.telling(&mut over) } else { probe };
    match crate::wait::wait_for(&mut probe, clock, max, super::POLL, log) {
        Outcome::Done { .. } | Outcome::Failed { .. } | Outcome::Told { .. } => {}
        Outcome::TimedOut { last, .. } => {
            let why = over.unread.unwrap_or(last);
            return Err(
                CliError::failure(format!("{what} of run {run} could not be read within --max: {why}."))
                    .with_hint(format!("{again}, then read it on the server.")),
            );
        }
        Outcome::Broken { error, .. } => {
            return Err(CliError::failure(format!("run {run} could not be watched: {error}.")).with_hint(format!("{again}.")));
        }
    }
    if let Some(report) = over.report {
        return Ok(report);
    }
    let mut client = Client::new(http, at.server, at.repo, at.token);
    let info = client
        .run(run)
        .and_then(|i| i.ok_or_else(|| format!("the server has no run {run}")));
    info.and_then(|info| ask(&mut client, &info)).map(Reading::known).map_err(|e| {
        CliError::failure(format!("run {run} could not be read: {e}.")).with_hint("Check the network, then read the run on the server.")
    })
}
