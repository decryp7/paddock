use super::scrub;
use crate::ci_runs::{SERVER, client::Client, token};
use crate::cmd::{Flow, Io};
use crate::runs::landing_events;
use crate::runs::log::{self, Follow, Stopped};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Exit, Report};
use std::time::{Duration, Instant};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 30;

/// How long one `--follow` waits between two looks at the server: a look reads the whole log of every running job.
const LOOK: Duration = Duration::from_secs(10);

/// Shows what a CI run printed: every line of its jobs in the order of time (UTC), with the landing's own steps between them. `--errors` says
/// only why it is red, `--program` which programs its steps started and what they used, `--follow` the new lines of a run that still goes.
/// Reads the server and the kept landing event files, changes nothing. The clocks of the machines can be some seconds apart, so the order of
/// two jobs' lines is only that good.
#[derive(clap::Args)]
#[command(group(clap::ArgGroup::new("view").args(["errors", "program", "follow"])))]
pub(crate) struct Args {
    /// The CI run.
    #[arg(value_name = "RUN")]
    run: u64,
    /// Only this job: its name, or a part of it that fits several. Repeatable.
    #[arg(long, value_name = "NAME")]
    job: Vec<String>,
    /// Why the run is red: each failed job's step, its error, its failed tests and the recorded steps that did not end well.
    #[arg(long)]
    errors: bool,
    /// The programs each recorded step started: how many, how long, what they used.
    #[arg(long)]
    program: bool,
    /// Shows new lines until the run ends.
    #[arg(long)]
    follow: bool,
    /// The longest to follow.
    #[arg(long, value_name = "DURATION", value_parser = crate::wait::parse_duration, default_value = "3h", requires = "follow")]
    max: Duration,
    /// The repository.
    #[arg(long, default_value = crate::ci_server::REPO)]
    repo: String,
    /// The Gitea server.
    #[arg(long, default_value = SERVER)]
    server: String,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(&args, io))
}

fn execute(a: &Args, io: &mut Io<'_>) -> Result<Report, CliError> {
    let token = token()?;
    let mut http = CurlHttp;
    let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
    let not_measured = |e: String| {
        CliError::new(
            Exit::NotMeasured,
            format!(
                "::error::runs log: run {}: {}. Next step: check the run id and the job's name, and that GITEA_TOKEN can read the repository.",
                a.run,
                scrub(&e, &token)
            ),
        )
    };
    if a.follow {
        return follow(a, &mut client, io, &token);
    }
    if a.errors {
        let (value, text) = log::errors(&mut client, a.run, &a.job).map_err(not_measured)?;
        return Ok(Report::new(value, text));
    }
    if a.program {
        let (value, text) = log::programs_of(&mut client, a.run, &a.job).map_err(not_measured)?;
        return Ok(Report::new(value, text));
    }
    let events = super::open::land_dir().and_then(|d| landing_events::find(&d, a.run));
    let lines = log::lines(&mut client, a.run, &a.job, events.as_ref().map(|(_, t)| t.as_str())).map_err(not_measured)?;
    Ok(Report::new(serde_json::json!({"run": a.run, "lines": lines}), lines.join("\n")))
}

fn follow(a: &Args, client: &mut Client<'_>, io: &mut Io<'_>, token: &str) -> Result<Report, CliError> {
    let until = Instant::now() + a.max;
    let mut pause = || {
        let left = until.saturating_duration_since(Instant::now());
        std::thread::sleep(LOOK.min(left));
        !left.is_zero()
    };
    // With --json the one object comes at the end, and the lines go where messages go.
    let out = if io.json { &mut *io.err } else { &mut *io.out };
    let mut say = |l: &str| crate::log_text::write_line(out, &scrub(l, token)).is_ok();
    let how = match log::follow(client, Follow::new(a.run, &a.job), &mut pause, &mut say) {
        Stopped::Over => "is over",
        Stopped::Reader => "is no longer followed",
        Stopped::Time => {
            return Err(CliError::new(
                Exit::NotMeasured,
                format!(
                    "::error::runs log: run {} still goes after --max. Next step: run the command again.",
                    a.run
                ),
            ));
        }
    };
    Ok(Report::new(
        serde_json::json!({"run": a.run, "followed": how}),
        format!("run {} {how}", a.run),
    ))
}
