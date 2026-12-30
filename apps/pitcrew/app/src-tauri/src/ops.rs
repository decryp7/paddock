//! Workflow insights and the hand-off of a log to Debrief: work that asks the service, or the Gitea API with the owner's read token (kept and
//! bounded). A window calls it off its own thread.
//!
//! Pruning the container engine and the Actions cache needs nothing here: the service checks a selection and its limits itself.

use crate::commands::{ask, name, ReadToken};
use crate::dto::{CommandError, StatusReply};
use crate::gitea;
use crate::handoff::{self, Handoff};
use crate::service_client::ServiceClient;
use pitcrew_core::insights::{self, Insights};
use pitcrew_core::protocol::{CachePlan, Request, Response, RunnerSnapshot};
use pitcrew_core::time::Timestamp;
use serde::Serialize;
use std::path::Path;

/// Most days of history an insights request covers.
pub const MAX_INSIGHT_DAYS: u32 = 90;

/// `InsightsReply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InsightsReply {
    /// The numbers and the advice.
    pub insights: Insights,
    /// Whether a Gitea read token is set for at least one runner's server.
    pub has_api_token: bool,
    /// Finished jobs whose outcome the server has not been asked about yet (each refresh asks for more).
    pub pending_outcomes: u32,
}

/// The jobs of every runner in `known` over the last `days` (1 to [`MAX_INSIGHT_DAYS`]), joined with what the Gitea API says (kept in
/// `cache`, bounded lookups) and aggregated by the core. A runner whose history the service does not give is left out.
pub fn insights_of(
    client: &dyn ServiceClient,
    token: ReadToken<'_>,
    cache: &Path,
    known: &[RunnerSnapshot],
    days: u32,
    utc_offset_minutes: i32,
) -> Result<InsightsReply, CommandError> {
    let days = days.clamp(1, MAX_INSIGHT_DAYS);
    let mut jobs = vec![];
    let mut has_token = false;
    let mut pending = 0u32;
    let mut now = Timestamp(0);
    for r in known {
        let Response::History { summary, .. } = ask(
            client,
            Request::History {
                runner: r.name.clone(),
                days,
                utc_offset_minutes,
            },
        )?
        else {
            continue;
        };
        now = now.max(summary.to);
        let token = r.server_url.as_deref().and_then(token);
        has_token |= token.is_some();
        let details = gitea::outcomes(cache, &summary.recent_jobs, token.as_deref());
        pending += u32::try_from(
            summary
                .recent_jobs
                .iter()
                .filter(|j| token.is_some() && j.info.job_id.is_some_and(|id| !details.contains_key(&id)))
                .count(),
        )
        .unwrap_or(u32::MAX);
        jobs.extend(insights::from_finished(r.name.as_str(), &summary.recent_jobs, &details));
    }
    Ok(InsightsReply {
        insights: insights::compute(&jobs, now, days, utc_offset_minutes),
        has_api_token: has_token,
        pending_outcomes: pending,
    })
}

/// Which part of a runner's log goes to Debrief: all of it, or one job's part when both of its times are given.
#[derive(Debug, Clone, Default)]
pub struct LogPart {
    /// The runner.
    pub runner: String,
    /// The part's name, for the file.
    pub label: String,
    /// The job's start, in milliseconds.
    pub started_at: Option<u64>,
    /// The job's end.
    pub finished_at: Option<u64>,
}

/// Writes `part` of the log of a runner in `latest` into `out_dir` and starts Debrief's `program` with it (`start` runs it).
pub fn hand_to_debrief(
    latest: Option<&StatusReply>,
    part: &LogPart,
    out_dir: &Path,
    program: handoff::Lookup<'_>,
    start: &dyn Fn(&Path, &Path) -> Result<(), String>,
) -> Result<Handoff, CommandError> {
    let runner = &part.runner;
    let n = name(runner)?;
    let dir = latest
        .and_then(|s| s.runners.iter().find(|r| r.name == n))
        .map(|r| &r.dir)
        .ok_or_else(|| CommandError::bad(format!("unknown runner {runner}")))?;
    let window = match (part.started_at, part.finished_at) {
        (Some(a), Some(b)) if b >= a => Some((Timestamp(a), Timestamp(b))),
        (None, None) => None,
        _ => return Err(CommandError::bad("a job needs both its start and its end")),
    };
    let log = Path::new(dir).join("logs").join(pitcrew_core::layout::LOG_FILE);
    handoff::hand_off(&log, n.as_str(), &part.label, window, out_dir, program, start).map_err(CommandError::internal)
}

/// `CacheCleaned` for the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheCleanedReply {
    /// What was deleted (or tried).
    pub plan: CachePlan,
    /// Entries that could not be deleted, with the reason.
    pub failures: Vec<(String, String)>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::CommandErrorCode;
    use crate::test_data::{history, runner, status_of, Fake};

    #[test]
    fn insights_cover_every_runner_within_bounds_and_count_what_is_still_unknown() {
        let dir = paddock_testkit::canonical_tempdir();
        let client = Fake::new(|r| {
            Ok(match r {
                Request::History { runner, .. } if runner.as_str() == "odd" => Response::Ok,
                _ => history(Timestamp(1_800_000_000_000)),
            })
        });
        let mut with_token = runner("a");
        with_token.server_url = Some("https://git.example.com".into());
        let known = [with_token, runner("odd"), runner("b")];
        let token = |_: &str| Some("t".to_string());
        // The fake's job names no server, so nothing is asked over the network.
        let r = insights_of(&client, &token, &dir.join("c.json"), &known, 5000, 0).unwrap();
        assert!(r.has_api_token);
        assert_eq!(r.pending_outcomes, 1, "only the runner with a token can still learn something");
        let days = |r: &Request| match r {
            Request::History { days, .. } => *days,
            _ => 0,
        };
        assert_eq!(client.sent.lock().unwrap().iter().map(days).collect::<Vec<_>>(), [90, 90, 90]);
        insights_of(&client, &token, &dir.join("c.json"), &known[..1], 0, 0).unwrap();
        assert_eq!(days(client.sent.lock().unwrap().last().unwrap()), 1);
        assert!(insights_of(&Fake::unavailable(), &token, &dir.join("c.json"), &known, 7, 0).is_err());
        let none = insights_of(&client, &|_| None, &dir.join("c.json"), &known, 7, 0).unwrap();
        assert_eq!((none.has_api_token, none.pending_outcomes), (false, 0));
    }

    #[test]
    fn a_part_of_a_log_needs_a_known_runner_and_both_times_in_order() {
        let dir = paddock_testkit::canonical_tempdir();
        let mut a = runner("a");
        a.dir = dir.path().display().to_string();
        std::fs::create_dir(dir.join("logs")).unwrap();
        std::fs::write(dir.join("logs").join(pitcrew_core::layout::LOG_FILE), "line\n").unwrap();
        let latest = status_of(vec![a]);
        let hand = |runner: &str, started_at, finished_at| {
            let part = LogPart {
                runner: runner.into(),
                label: "all".into(),
                started_at,
                finished_at,
            };
            let start = |_: &Path, _: &Path| panic!("nothing is started");
            hand_to_debrief(Some(&latest), &part, &dir.join("out"), handoff::Lookup::Missing, &start)
        };
        assert_eq!(hand("b", None, None).unwrap_err().message, "unknown runner b");
        for (from, to) in [(Some(2), Some(1)), (Some(1), None), (None, Some(1))] {
            let e = hand("a", from, to).unwrap_err();
            assert_eq!(
                (e.code, e.message.as_str()),
                (CommandErrorCode::BadRequest, "a job needs both its start and its end")
            );
        }
        assert!(!dir.join("out").exists(), "a refusal writes nothing");
        assert!(matches!(hand("a", None, None).unwrap(), Handoff::NotInstalled { .. }));
        assert!(matches!(hand("a", Some(1), Some(1)).unwrap(), Handoff::NoLines { .. }));

        let part = LogPart {
            runner: "a".into(),
            label: "all".into(),
            ..LogPart::default()
        };
        let started = std::cell::RefCell::new(vec![]);
        let start = |program: &Path, file: &Path| {
            started
                .borrow_mut()
                .push((program.to_path_buf(), std::fs::read_to_string(file).unwrap()));
            Ok(())
        };
        let debrief = Path::new("debrief");
        let found = handoff::Lookup::Found(debrief);
        let opened = hand_to_debrief(Some(&latest), &part, &dir.join("out"), found, &start).unwrap();
        assert!(matches!(opened, Handoff::Opened { .. }));
        assert_eq!(*started.borrow(), [(debrief.to_path_buf(), "line\n".to_string())]);
        let refused = |_: &Path, _: &Path| Err("it could not be started".to_string());
        let found = handoff::Lookup::Found(debrief);
        let e = hand_to_debrief(Some(&latest), &part, &dir.join("out"), found, &refused).unwrap_err();
        assert_eq!(e.message, "it could not be started");
    }
}
