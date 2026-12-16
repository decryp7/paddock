// ci-runs-reader: ci reuse: the command over the runs client, moved from ci_runs/mod.rs
use crate::ci_runs::client::Client;
use crate::ci_runs::{append, green, reuse};
use crate::cmd::{Flow, Io};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 460;

/// Whether a push to main ends early because a full green run of the workflow, with no FLAKY test, already tested this exact
/// commit (`reuse=true|false` and `run=<id>` to GITHUB_OUTPUT; ER-49). Fails open: anything unreadable lets the run proceed.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The workflow file being decided (`ci.yml`, `debrief.yml`).
    #[arg(long)]
    workflow: String,
    /// The commit (default: GITHUB_SHA), the whole 40-hex id.
    #[arg(long)]
    sha: Option<String>,
    /// The asking run, left out of the runs read (default: GITHUB_RUN_ID).
    #[arg(long)]
    run_id: Option<u64>,
    /// The repository (default: GITHUB_REPOSITORY, then decryp7/paddock).
    #[arg(long)]
    repo: Option<String>,
    /// The Gitea server (default: GITHUB_SERVER_URL, then the family's).
    #[arg(long)]
    server: Option<String>,
    /// Main's tip before this push, the commit the push moved it from (default: the push event's `before`, from GITHUB_EVENT_PATH).
    #[arg(long)]
    before: Option<String>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(&args))
}

/// `ci reuse`: `reuse=true|false` and `run=<id>` to `GITHUB_OUTPUT` (standard output without it), one annotation, a summary line.
/// Exit 0 whatever the API says: it fails open to running the commit (ER-49 skips only on proof).
fn execute(a: &Args) -> Result<Report, CliError> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let sha = a.sha.clone().or_else(|| env("GITHUB_SHA")).unwrap_or_default();
    if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(CliError::usage(format!("the commit {sha:?} is not a full 40-hex id."))
            .with_hint("Pass --sha, or run it in a CI job (GITHUB_SHA)."));
    }
    let server = crate::ci_server::resolve(a.server.clone(), &env).map_err(CliError::failure)?;
    let repo = a
        .repo
        .clone()
        .or_else(|| env("GITHUB_REPOSITORY"))
        .unwrap_or_else(|| crate::ci_server::REPO.into());
    let current = a.run_id.or_else(|| env("GITHUB_RUN_ID").and_then(|v| v.parse().ok()));
    let token = env("PLAN_TOKEN").or_else(|| env("GITEA_TOKEN")).unwrap_or_default();
    let d = if token.is_empty() {
        reuse::Reuse::Run("no token to read the Actions runs (PLAN_TOKEN, GITEA_TOKEN)".into())
    } else {
        let mut http = CurlHttp;
        let mut client = Client::new(&mut http, &server, &repo, &token);
        let before = a.before.clone().or_else(|| green::push_before(&env));
        reuse::decide(&mut client, &a.workflow, &sha, current, before.as_deref())
    };
    let run = if let reuse::Reuse::Skip { run, .. } = &d {
        run.to_string()
    } else {
        String::new()
    };
    let answer = format!("reuse={}\nrun={run}", d.skip());
    let mut text = vec![d.annotation(&a.workflow, &sha)];
    match env("GITHUB_OUTPUT") {
        Some(path) => append(&path, &format!("{answer}\n"))?,
        None => text.push(answer),
    }
    if let Some(path) = env("GITHUB_STEP_SUMMARY") {
        append(&path, &d.summary(&a.workflow))?;
    }
    Ok(Report::new(serde_json::json!({ "reuse": d.skip(), "run": run }), text.join("\n")))
}
