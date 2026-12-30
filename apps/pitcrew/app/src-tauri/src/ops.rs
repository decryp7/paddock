//! The commands for workflow insights, container engine hygiene, the Actions cache and the hand-off to Debrief. Each
//! is a thin edge: parse the webview's arguments, ask the service (or read the Gitea API with the owner's read token,
//! cached and bounded), off the UI thread.

use crate::commands::{ask, blocking, name, stored_token, unexpected, ReadToken, SharedClient};
use crate::dto::{CommandError, StatusReply};
use crate::events::Latest;
use crate::gitea;
use crate::handoff::{self, DebriefStatus, Handoff};
use crate::service_client::ServiceClient;
use pitcrew_core::hygiene::{CacheLimits, EngineReport, PrunePreview, PruneResult, PruneSelection};
use pitcrew_core::insights::{self, Insights};
use pitcrew_core::protocol::{CacheInfo, CachePlan, Request, Response, RunnerSnapshot};
use pitcrew_core::time::Timestamp;
use serde::Serialize;
use std::path::Path;
use std::sync::Arc;
use tauri::{AppHandle, Manager, Runtime, State};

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

/// `fleet_insights`: the jobs of every runner over the last `days`, joined with what the Gitea API says (cached,
/// bounded lookups), aggregated by the core.
#[tauri::command]
pub async fn fleet_insights<R: Runtime>(
    app: AppHandle<R>,
    client: State<'_, SharedClient>,
    days: u32,
    utc_offset_minutes: i32,
) -> Result<InsightsReply, CommandError> {
    let c = client.inner().clone();
    let cache = app
        .path()
        .app_data_dir()
        .map(|d| d.join("job-outcomes.json"))
        .map_err(|e| CommandError::internal(e.to_string()))?;
    let known = app.state::<Arc<Latest>>().status().map(|s| s.runners).unwrap_or_default();
    blocking(move || insights_of(c.as_ref(), &stored_token, &cache, &known, days, utc_offset_minutes)).await
}

/// `engine_report`.
#[tauri::command]
pub async fn engine_report(client: State<'_, SharedClient>) -> Result<EngineReport, CommandError> {
    let c = client.inner().clone();
    blocking(move || match ask(c.as_ref(), Request::EngineReport)? {
        Response::EngineReport { report } => Ok(report),
        other => Err(unexpected(other)),
    })
    .await
}

/// `engine_prune_preview`: a dry run.
#[tauri::command]
pub async fn engine_prune_preview(client: State<'_, SharedClient>, selection: PruneSelection) -> Result<PrunePreview, CommandError> {
    selection.validate().map_err(CommandError::bad)?;
    let c = client.inner().clone();
    blocking(move || match ask(c.as_ref(), Request::EnginePrunePreview { selection })? {
        Response::EnginePreview { preview } => Ok(preview),
        other => Err(unexpected(other)),
    })
    .await
}

/// `engine_prune`: removes what the selection names (the UI asks for confirmation after the preview).
#[tauri::command]
pub async fn engine_prune(client: State<'_, SharedClient>, selection: PruneSelection) -> Result<PruneResult, CommandError> {
    selection.validate().map_err(CommandError::bad)?;
    let c = client.inner().clone();
    blocking(move || match ask(c.as_ref(), Request::EnginePrune { selection })? {
        Response::EnginePruned { result } => Ok(result),
        other => Err(unexpected(other)),
    })
    .await
}

/// `cache_report`.
#[tauri::command]
pub async fn cache_report(client: State<'_, SharedClient>, runner: String) -> Result<CacheInfo, CommandError> {
    let req = Request::CacheReport { runner: name(&runner)? };
    let c = client.inner().clone();
    blocking(move || match ask(c.as_ref(), req)? {
        Response::CacheReport { cache } => Ok(cache),
        other => Err(unexpected(other)),
    })
    .await
}

/// `cache_preview`: a dry run of trimming the cache.
#[tauri::command]
pub async fn cache_preview(client: State<'_, SharedClient>, runner: String, limits: CacheLimits) -> Result<CachePlan, CommandError> {
    limits.validate().map_err(CommandError::bad)?;
    let req = Request::CachePreview {
        runner: name(&runner)?,
        limits,
    };
    let c = client.inner().clone();
    blocking(move || match ask(c.as_ref(), req)? {
        Response::CachePreview { plan } => Ok(plan),
        other => Err(unexpected(other)),
    })
    .await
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

/// `cache_clean`: trims the cache.
#[tauri::command]
pub async fn cache_clean(client: State<'_, SharedClient>, runner: String, limits: CacheLimits) -> Result<CacheCleanedReply, CommandError> {
    limits.validate().map_err(CommandError::bad)?;
    let req = Request::CacheClean {
        runner: name(&runner)?,
        limits,
    };
    let c = client.inner().clone();
    blocking(move || match ask(c.as_ref(), req)? {
        Response::CacheCleaned { plan, failures } => Ok(CacheCleanedReply { plan, failures }),
        other => Err(unexpected(other)),
    })
    .await
}

/// `debrief_status`.
#[tauri::command]
pub async fn debrief_status() -> Result<DebriefStatus, CommandError> {
    blocking(|| Ok(handoff::status())).await
}

/// `open_in_debrief`: the runner's log (or one job's part of it, when `started_at` and `finished_at` are given) goes to
/// Debrief.
#[tauri::command]
pub async fn open_in_debrief<R: Runtime>(
    app: AppHandle<R>,
    runner: String,
    label: String,
    started_at: Option<u64>,
    finished_at: Option<u64>,
) -> Result<Handoff, CommandError> {
    let latest = app.state::<Arc<Latest>>().status();
    let out = data_dir(&app)?.join("debrief-handoff");
    blocking(move || {
        let part = LogPart {
            runner,
            label,
            started_at,
            finished_at,
        };
        let path = std::env::var("PATH").ok();
        let env = |k: &str| std::env::var(k).ok();
        let found = handoff::find(path.as_deref(), &env);
        let program = handoff::lookup(found.as_deref(), path.as_deref(), &env);
        hand_to_debrief(latest.as_ref(), &part, &out, program, &handoff::start)
    })
    .await
}

fn data_dir<R: Runtime>(app: &AppHandle<R>) -> Result<std::path::PathBuf, CommandError> {
    app.path().app_data_dir().map_err(|e| CommandError::internal(e.to_string()))
}

/// `channels_get`: the notification channels (none by default).
#[tauri::command]
pub async fn channels_get<R: Runtime>(app: AppHandle<R>) -> Result<notify_channels::Settings, CommandError> {
    let dir = data_dir(&app)?;
    blocking(move || Ok(crate::channels::load(&dir))).await
}

/// `channels_save`: validates and saves the channels. Secrets are set separately and never travel in the settings.
#[tauri::command]
pub async fn channels_save<R: Runtime>(app: AppHandle<R>, settings: notify_channels::Settings) -> Result<(), CommandError> {
    let dir = data_dir(&app)?;
    blocking(move || crate::channels::save(&dir, &settings).map_err(CommandError::bad)).await
}

/// `channel_secret_set`: stores a channel's secret in the OS keychain.
#[tauri::command]
pub async fn channel_secret_set(key: String, value: String) -> Result<(), CommandError> {
    blocking(move || crate::channels::set_secret(&key, &value).map_err(CommandError::bad)).await
}

/// `channel_secret_clear`.
#[tauri::command]
pub async fn channel_secret_clear(key: String) -> Result<(), CommandError> {
    blocking(move || crate::channels::clear_secret(&key).map_err(CommandError::bad)).await
}

/// `channel_secret_present`: whether a secret is stored (never its value).
#[tauri::command]
pub async fn channel_secret_present(key: String) -> Result<bool, CommandError> {
    blocking(move || Ok(crate::channels::has_secret(&key))).await
}

/// `channel_test`: sends a test message through one saved channel, whatever its event list says, and reports how it went.
#[tauri::command]
pub async fn channel_test<R: Runtime>(app: AppHandle<R>, id: String) -> Result<String, CommandError> {
    let dir = data_dir(&app)?;
    blocking(move || crate::channels::test(&dir, &id, &crate::channels::Keychain)).await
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
    }
}
