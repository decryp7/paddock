// ci-runs-reader: ci schedule-skip: the command over the runs client, moved from ci_runs/mod.rs
use crate::ci_runs::client::Client;
use crate::ci_runs::{append, schedule_skip, time};
use crate::cmd::{Flow, Io};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Report};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 430;

/// Whether a scheduled run ends early because a train's dispatch run is queued or running (skip=true|false to
/// GITHUB_OUTPUT). Fails open: an unreadable API lets the run proceed, with a warning.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The event of the run (default: GITHUB_EVENT_NAME); only `schedule` is ever skipped.
    #[arg(long)]
    event: Option<String>,
    /// The repository (default: GITHUB_REPOSITORY, then decryp7/paddock).
    #[arg(long)]
    repo: Option<String>,
    /// The Gitea server (default: GITHUB_SERVER_URL, then the family's).
    #[arg(long)]
    server: Option<String>,
    /// The workflow file being decided (`nightly.yml`): its own scheduled runs bound the skip.
    #[arg(long)]
    workflow: String,
    /// Never skip when the workflow's last measured scheduled run is older than this (36 h: one nightly at most; a weekly
    /// workflow passes a week and a day). Whatever the limit, a workflow is never skipped twice in a row.
    #[arg(long, default_value_t = 36.0)]
    max_gap_hours: f64,
    /// The app whose own workflow this is (`debrief` for debrief.yml): a scheduled run ends early while the app is not in
    /// docs/ci-active-apps.toml's `active`. The nightly names none: it runs every app.
    #[arg(long)]
    app: Option<String>,
    /// Decide for any event, as for a schedule, with no bound by the workflow's history: a run that is not scheduled and yields to trains
    /// (mutants.yml, after a landing) and records what it skipped itself.
    #[arg(long)]
    any_event: bool,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(&args))
}

/// `ci schedule-skip`: `skip=true|false` to `GITHUB_OUTPUT` (standard output without it), the annotation on standard output,
/// the reason in the job summary. Exit 0 whatever the API says (a scheduled test run fails open).
fn execute(a: &Args) -> Result<Report, CliError> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let event = a.event.clone().or_else(|| env("GITHUB_EVENT_NAME")).unwrap_or_default();
    let server = crate::ci_server::resolve(a.server.clone(), &env).map_err(CliError::failure)?;
    let repo = a
        .repo
        .clone()
        .or_else(|| env("GITHUB_REPOSITORY"))
        .unwrap_or_else(|| crate::ci_server::REPO.into());
    let token = env("PLAN_TOKEN").or_else(|| env("GITEA_TOKEN")).unwrap_or_default();
    let now_ms = time::now_secs() as f64 * 1000.0;
    let mut http = CurlHttp;
    let mut client = Client::new(&mut http, &server, &repo, &token);
    // The checkout's own set (the run's commit): the job's workspace, else the current folder.
    let root = env("GITHUB_WORKSPACE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let set = crate::active_apps::ActiveApps::load(&root);
    if let (Some(app), Err(e)) = (a.app.as_deref(), &set)
        && event == "schedule"
    {
        println!("::warning::schedule skip: whether {app} is active cannot be read ({e}); this scheduled run proceeds (fail open)");
    }
    let d = match schedule_skip::inactive(&event, a.app.as_deref(), set) {
        Some(d) => d,
        None if a.any_event => schedule_skip::decide_yield(&mut client, now_ms),
        None => schedule_skip::decide_scheduled(&mut client, &event, &a.workflow, now_ms, a.max_gap_hours),
    };
    let answer = format!("skip={}", d.skip());
    let mut text: Vec<String> = match &d {
        schedule_skip::Decision::Skip { trains, .. } if a.any_event => vec![schedule_skip::yield_notice(trains)],
        _ => d.annotation().into_iter().collect(),
    };
    match env("GITHUB_OUTPUT") {
        Some(path) => append(&path, &format!("{answer}\n"))?,
        None => text.push(answer),
    }
    if let Some(path) = env("GITHUB_STEP_SUMMARY") {
        append(&path, &d.summary())?;
    }
    Ok(Report::new(
        serde_json::json!({ "skip": d.skip(), "summary": d.summary() }),
        text.join("\n"),
    ))
}
