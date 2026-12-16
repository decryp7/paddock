// ci-runs-reader: ci cache-audit: the command over the runs client, moved from ci_runs/mod.rs
use crate::ci_runs::client::Client;
use crate::ci_runs::{SERVER, cache_audit, token};
use crate::cmd::{Flow, Io};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Exit, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 410;

/// The cache keys of the last runs that no job ever saved, read from the `cache-report:` lines of the job logs (ADR 0115).
/// Report-only (exit 0) unless `--fail-on-never-saved` (5); no report line in the window exits 6, check broken.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The workflow file whose runs are read.
    #[arg(long, default_value = "ci.yml")]
    workflow: String,
    /// How many finished runs to read (the newest first); each run's jobs are read one log at a time.
    #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..=20))]
    runs: u32,
    /// A key counts as never saved from this many misses with no hit and no confirmed save.
    #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..=1000))]
    min_misses: u32,
    /// Exit 5 when a key was never saved (default: exit 0, report-only, ER-41). A window that shows no `cache-report:` line exits 6.
    #[arg(long)]
    fail_on_never_saved: bool,
    /// The repository.
    #[arg(long, default_value = crate::ci_server::REPO)]
    repo: String,
    /// The Gitea server.
    #[arg(long, default_value = SERVER)]
    server: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(&args))
}

/// `ci cache-audit`: the cache keys of the last runs that were never saved (ADR 0115). Report-only unless `--fail-on-never-saved`.
fn execute(a: &Args) -> Result<Report, CliError> {
    let token = token()?;
    let mut http = CurlHttp;
    let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
    let w = cache_audit::read(&mut client, &a.workflow, a.runs as usize).map_err(|e| {
        CliError::failure(format!("the runs of {} could not be read: {e}", a.workflow))
            .with_hint("Check GITEA_TOKEN and the server, then run it again.")
    })?;
    let verdict = cache_audit::judge(&w, a.min_misses as usize);
    let mut text = format!(
        "{} run(s), {} job log(s) read, {} cache report(s)",
        w.runs.len(),
        w.logs_read,
        w.seen.len()
    );
    for u in &w.unreadable {
        text.push_str(&format!("\n::warning::ci cache-audit: {u} (not read, so not counted)"));
    }
    let (kind, exit) = match &verdict {
        cache_audit::Verdict::Clean => ("clean", Exit::Ok),
        cache_audit::Verdict::Broken(why) => {
            text.push_str(&format!(
                "\n::error::ci cache-audit: check broken: {why}. Next step: run one job's log through `grep cache-report:`."
            ));
            ("broken", Exit::NotMeasured)
        }
        cache_audit::Verdict::NeverSaved(lines) => {
            for l in lines {
                text.push_str(&format!(
                    "\n::{}::ci cache-audit: {l}. Next step: read that cache's restore and save steps in a job log (cache server, key, post step).",
                    if a.fail_on_never_saved { "error" } else { "warning" }
                ));
            }
            ("never_saved", if a.fail_on_never_saved { Exit::Findings } else { Exit::Ok })
        }
    };
    let data = serde_json::json!({"verdict": kind, "runs": w.runs, "logs_read": w.logs_read, "reports": w.seen.len(), "unreadable": w.unreadable.len()});
    Ok(Report::new(data, text).with_exit(exit))
}
