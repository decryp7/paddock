// ci-runs-reader: `ci run-test`, the wait for the tests of its run
//! Waits for the tests of one run, and not for the run's page, which another job makes after them (roadmap 2002).
use super::{Reading, Request, RunReport, read, read_rehearsal, reading};
use crate::ci_runs::client::{Client, RunInfo};
use crate::ci_runs::dispatch::Target;
use crate::wait::{OnServer, Outcome, RunLook, Seen};
use paddock_cli::CliError;
use std::io::Write;
use std::time::Duration;

/// Reads the run as soon as its test job has ended. What can't be read yet is looked at again with the next look, and at the latest when the run
/// has ended.
pub(super) struct TestsOver {
    asked: u32,
    report: Option<RunReport>,
    /// Why the last look could read nothing, though the tests may be over.
    unread: Option<String>,
    so_far: crate::ci_runs::so_far::SoFar,
}

impl TestsOver {
    /// For a run that was asked for `asked` iterations.
    pub(super) fn new(asked: u32) -> TestsOver {
        TestsOver {
            asked,
            report: None,
            unread: None,
            so_far: crate::ci_runs::so_far::SoFar::default(),
        }
    }
}

impl RunLook for TestsOver {
    fn look(&mut self, on: OnServer<'_>, run: &serde_json::Value) -> Seen {
        let info = RunInfo::from_json(run);
        let mut client = Client::new(on.http, on.server, on.repo, on.token);
        let mut seen = Seen::default();
        match reading(&mut client, &info, self.asked) {
            Ok(Reading::Over(report)) => {
                self.report = Some(*report);
                seen.told = Some(format!("the tests of run {} are over", info.id));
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
    let again = format!("Wait on it with `./dev wait --ci-run {run} --to-end --max <duration>`");
    let mut over = TestsOver::new(req.stress);
    let probe = crate::wait::CiRunProbe::new(&mut *http, at.server, at.repo, run, at.token.to_string());
    let mut probe = if req.rehearsal { probe } else { probe.telling(&mut over) };
    match crate::wait::wait_for(&mut probe, clock, max, super::POLL, log) {
        Outcome::Done { .. } | Outcome::Failed { .. } | Outcome::Told { .. } => {}
        Outcome::TimedOut { last, .. } => {
            let why = over.unread.unwrap_or(last);
            return Err(
                CliError::failure(format!("the tests of run {run} could not be read within --max: {why}."))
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
    let read = if req.rehearsal { read_rehearsal } else { read };
    read(&mut Client::new(http, at.server, at.repo, at.token), run, req.stress).map_err(|e| {
        CliError::failure(format!("run {run} could not be read: {e}.")).with_hint("Check the network, then read the run on the server.")
    })
}
