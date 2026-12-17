// ci-runs-reader: ci gate-yield: does a train, a landing or the nightly go before this gate job
use crate::ci_runs::client::Client;
use crate::ci_runs::gate_job;
use crate::cmd::{Flow, Io};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Exit, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 540;

/// Whether a run that goes before a remote gate job is unfinished (user decision 481a): a train's or a rule 54 throwaway's run, a landing
/// on `main` or a scheduled run. Exit 0: go. Exit 5: yield (the run is named; the job ends its rows `not measured`). Exit 6: the runs
/// cannot be read (not measured: the caller goes on, since one gate job at a time already leaves slots free).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// This job's own run id (default: GITHUB_RUN_ID); never a reason to yield.
    #[arg(long)]
    run_id: Option<u64>,
    /// The repository (default: GITHUB_REPOSITORY, then decryp7/paddock).
    #[arg(long)]
    repo: Option<String>,
    /// The Gitea server (default: GITHUB_SERVER_URL, then the family's).
    #[arg(long)]
    server: Option<String>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(&args))
}

fn execute(a: &Args) -> Result<Report, CliError> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let own = a.run_id.or_else(|| env("GITHUB_RUN_ID").and_then(|v| v.parse().ok())).unwrap_or(0);
    let server = crate::ci_server::resolve(a.server.clone(), &env).map_err(CliError::failure)?;
    let repo = a
        .repo
        .clone()
        .or_else(|| env("GITHUB_REPOSITORY"))
        .unwrap_or_else(|| crate::ci_server::REPO.into());
    let token = env("PLAN_TOKEN").or_else(|| env("GITEA_TOKEN")).unwrap_or_default();
    let mut http = CurlHttp;
    let mut client = Client::new(&mut http, &server, &repo, &token);
    match gate_job::unfinished(&mut client) {
        Err(e) => Ok(Report::new(
            serde_json::json!({"yield": null, "why": e}),
            format!("::warning::gate-yield: the runs cannot be read ({e}); not measured"),
        )
        .with_exit(Exit::NotMeasured)),
        Ok(runs) => match gate_job::yield_to(&runs, own) {
            Some(r) => Ok(Report::new(
                serde_json::json!({"yield": true, "run": r.id, "workflow": r.workflow()}),
                format!("gate-yield: yield: run {} ({}, {}) goes first", r.id, r.workflow(), r.event),
            )
            .with_exit(Exit::Findings)),
            None => Ok(Report::new(
                serde_json::json!({"yield": false}),
                "gate-yield: go: no run goes first".to_string(),
            )),
        },
    }
}
