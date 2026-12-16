// ci-runs-reader: ci gate-run: the rows of a remote gate job, with the in-job yield watcher
use crate::ci_runs::client::Client;
use crate::ci_runs::gate_job::{self, RowSpec, Runner, Running};
use crate::ci_runs::remote_rows;
use crate::cmd::{Flow, Io};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Exit, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 550;

/// The body of `gate-rows.yml`: runs each row's `ci test-cache run` (the command the local `tests <ws>` row builds) one after another,
/// asks every `--poll` seconds whether a train, landing or nightly run goes first and, when one does, stops the running row through its
/// own handle and ends it and the rest `not measured`. Prints one verdict line per row ([`gate_job::verdict_line`]) for the driver to
/// read from the job's log. Exit 0 only when every row passed.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The rows, a JSON list of `{id, workspace, filter}` ([`gate_job::parse_rows`]).
    #[arg(long)]
    rows: String,
    /// Seconds between asks whether a run goes first (default: `docs/gate-rows.toml`, `yield_poll_s`).
    #[arg(long)]
    poll: Option<u32>,
    /// Report every row `not measured: yielded to <this>` without running anything (the workflow's yield step said a run goes first).
    #[arg(long, value_name = "WHY")]
    yielded: Option<String>,
    /// This job's own run id (default: GITHUB_RUN_ID).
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

/// A row's command, a child of this job held by its handle.
struct Child(std::process::Child);

impl Running for Child {
    fn poll(&mut self) -> Option<Option<i32>> {
        self.0.try_wait().ok().flatten().map(|s| s.code())
    }
    fn stop(&mut self) {
        if let Some(id) = paddock_proc::ProcessId::of(self.0.id()) {
            let _ = paddock_proc::terminate(id, std::time::Duration::from_secs(20));
        }
        let _ = self.0.wait();
    }
}

struct Real<'a> {
    client: Client<'a>,
    own: u64,
}

impl Runner for Real<'_> {
    fn yield_now(&mut self) -> Result<Option<String>, String> {
        let runs = gate_job::unfinished(&mut self.client)?;
        Ok(gate_job::yield_to(&runs, self.own).map(|r| format!("run {} ({}, {})", r.id, r.workflow(), r.event)))
    }
    fn start(&mut self, row: &RowSpec) -> Result<Box<dyn Running>, String> {
        let exe = crate::tool_cache::self_exe().map_err(|e| e.to_string())?;
        let mut cmd = std::process::Command::new(exe);
        cmd.args(["ci", "test-cache", "run", "--workspace", &row.workspace]);
        if !row.filter.trim().is_empty() {
            cmd.args(["--filter", &row.filter]);
        }
        cmd.spawn()
            .map(|c| Box::new(Child(c)) as Box<dyn Running>)
            .map_err(|e| e.to_string())
    }
    fn tick(&mut self) {
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

fn execute(a: &Args) -> Result<Report, CliError> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let rows = gate_job::parse_rows(&a.rows).map_err(|e| CliError::usage(e).with_hint("Run `./dev ci gate-run --help`."))?;
    if let Some(why) = &a.yielded {
        let lines: Vec<String> = rows
            .iter()
            .map(|r| gate_job::verdict_line(&r.id, &remote_rows::Verdict::NotMeasured(format!("yielded to {why}"))))
            .collect();
        return Ok(Report::new(
            serde_json::json!({"rows": rows.len(), "yielded": true}),
            lines.join("\n"),
        ));
    }
    let poll = match a.poll {
        Some(p) => p,
        None => {
            let root = std::env::current_dir()
                .ok()
                .and_then(|d| crate::ci_runs::find_root(&d))
                .unwrap_or_default();
            crate::ci_runs::gate_config::GateConfig::read(&root)
                .map(|c| u32::try_from(c.yield_poll_s).unwrap_or(30))
                .map_err(|e| CliError::failure(e).with_hint("Pass --poll <seconds>, or run it inside a checkout."))?
        }
    };
    let own = a.run_id.or_else(|| env("GITHUB_RUN_ID").and_then(|v| v.parse().ok())).unwrap_or(0);
    let server = crate::ci_server::resolve(a.server.clone(), &env).map_err(CliError::failure)?;
    let repo = a
        .repo
        .clone()
        .or_else(|| env("GITHUB_REPOSITORY"))
        .unwrap_or_else(|| crate::ci_server::REPO.into());
    let token = env("PLAN_TOKEN").or_else(|| env("GITEA_TOKEN")).unwrap_or_default();
    let mut http = CurlHttp;
    let mut real = Real {
        client: Client::new(&mut http, &server, &repo, &token),
        own,
    };
    let verdicts = gate_job::run_rows(&rows, &mut real, poll.max(1));
    let mut lines = Vec::new();
    for (id, v) in &verdicts {
        lines.push(gate_job::verdict_line(id, v));
    }
    let all = verdicts.iter().all(|(_, v)| matches!(v, remote_rows::Verdict::Passed));
    let none_failed = verdicts.iter().all(|(_, v)| !matches!(v, remote_rows::Verdict::Failed(_)));
    let exit = if all {
        Exit::Ok
    } else if none_failed {
        Exit::NotMeasured
    } else {
        Exit::Findings
    };
    Ok(Report::new(serde_json::json!({"rows": verdicts.len()}), lines.join("\n")).with_exit(exit))
}
