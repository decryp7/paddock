use crate::ci_runs::{SERVER, client::Client, token};
use crate::cmd::{Flow, Io};
use crate::run_settings::Settings;
use crate::runs::{why, why_text};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Exit, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;

/// Says why a landing took as long as it did: its pieces, the chain of jobs that set the CI run's length, who held the slot the last job
/// waited for, and what the test cache or a stop at the first red job would have saved. Reads the server and the kept landing event files,
/// changes nothing. What cannot be read is "not measured", never 0.
#[derive(clap::Args)]
#[command(group(clap::ArgGroup::new("which").required(true).args(["run", "last"])))]
pub(crate) struct Args {
    /// The CI run to explain.
    #[arg(value_name = "RUN")]
    run: Option<u64>,
    /// Instead of one run: what each change would have saved in the newest N landings, and over all of them.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..=200))]
    last: Option<u64>,
    /// Leave this job (its id in the workflow file) out of every saving and its baseline, as if it did not exist. Repeatable.
    #[arg(long, value_name = "JOB")]
    without: Vec<String>,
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

fn execute(a: &Args) -> Result<Report, CliError> {
    let token = token()?;
    let root = std::env::current_dir()
        .ok()
        .and_then(|d| crate::ci_runs::find_root(&d))
        .ok_or_else(|| CliError::usage("runs why runs inside the repository: it reads its settings and its landing files."))?;
    let settings = Settings::read(&root).map_err(|e| CliError::failure(format!("::error::runs why: {e}.")))?;
    let files =
        why::landing_files(&crate::git::state_dir(crate::kept_names::For::Reading("the times of the landings"), &root).join("land"));
    let mut http = CurlHttp;
    let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
    let not_measured = |e: String| {
        CliError::new(
            Exit::NotMeasured,
            format!(
                "::error::runs why: {}. Next step: check the run id and that GITEA_TOKEN can read the repository.",
                super::scrub(&e, &token)
            ),
        )
    };
    if let Some(run) = a.run {
        let w = why::why(&mut client, &settings, &files, run, &a.without).map_err(not_measured)?;
        return Ok(Report::new(why_text::why_json(&w), why_text::why_text(&w)));
    }
    let n = usize::try_from(a.last.unwrap_or(1)).unwrap_or(1);
    let l = why::last(&mut client, &settings, &files, n, &a.without).map_err(not_measured)?;
    Ok(Report::new(why_text::last_json(&l), why_text::last_text(&l)))
}
