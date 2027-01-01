use crate::ci_runs::{SERVER, cancel, token};
use crate::cmd::{Flow, Io};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Exit, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 360;

/// Cancels one CI run by the id `./dev ci dispatch` printed, through that run's own cancel URL (never "the newest run", ER-51). A
/// cancelled run is never a pass; it stays red if one of its jobs had shown a real red. Exit 0 sent or already finished, 6 not measured.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The run to cancel: the id `./dev ci dispatch` printed (`run <id>`). Never "the newest run".
    run: u64,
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

/// `ci cancel`: stops run `--run` through its own cancel URL ([`cancel::cancel_run`]). Exit 0 sent or already finished, 6 when it could
/// not be read or sent (never a silent pass: the run may still be running).
fn execute(a: &Args) -> Result<Report, CliError> {
    let token = token()?;
    let mut http = CurlHttp;
    match cancel::cancel_run(&mut http, &a.server, &a.repo, &token, a.run) {
        Ok(done) => Ok(Report::new(
            serde_json::json!({ "run": a.run, "sent": matches!(done, cancel::Cancelled::Sent { .. }) }),
            done.line(),
        )),
        Err(e) => Err(CliError::new(
            Exit::NotMeasured,
            format!(
                "::error::ci cancel: run {}: {e}. Next step: read the run on the server and cancel it by hand if it still runs.",
                a.run
            ),
        )),
    }
}
