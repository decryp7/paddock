use super::scrub;
use crate::ci_runs::{SERVER, client::Client, token};
use crate::cmd::{Flow, Io};
use crate::runs::landing_events;
use crate::runs::log::{self, Follow, Landing, Stopped};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Exit, Report};
use std::time::{Duration, Instant};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 30;

/// How long one `--follow` waits between two looks at the server: a look reads the whole log of every running job.
const LOOK: Duration = Duration::from_secs(10);

/// Shows what a CI run printed: every line of its jobs in the order of time (UTC), with the landing's own steps and its commands on this
/// machine between them. For a landing's id (`land-...`) it shows the landing alone, also one that never came to a CI run. `--errors` says
/// only why a run is red and which tests could not look, `--program` which programs its steps started and what they used, `--warnings` what it
/// warned of, `--follow` the new lines of a run that still goes.
/// Reads the server and the kept landing event files, changes nothing. The clocks of the machines can be some seconds apart, so the order of
/// two jobs' lines is only that good.
#[derive(clap::Args)]
#[command(group(clap::ArgGroup::new("view").args(["errors", "program", "warnings", "follow"])))]
pub(crate) struct Args {
    /// The CI run, or a landing's id.
    #[arg(value_name = "RUN", value_parser = which)]
    run: Which,
    /// Only this job: its name, or a part of it that fits several. Repeatable.
    #[arg(long, value_name = "NAME")]
    job: Vec<String>,
    /// Why the run is red: each failed job's step, its error, its failed tests, how the machines were then and the recorded steps that did not end
    /// well. Also of a green run: the tests that could not look.
    #[arg(long)]
    errors: bool,
    /// The programs each recorded step started: how many, how long, what they used.
    #[arg(long)]
    program: bool,
    /// Every warning the run printed, once, a compile cache that was not live first.
    #[arg(long)]
    warnings: bool,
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

/// What is asked for.
#[derive(Clone)]
enum Which {
    Ci(u64),
    /// Its id: one folder's name.
    Landing(String),
}

fn which(s: &str) -> Result<Which, String> {
    if let Ok(n) = s.parse() {
        return Ok(Which::Ci(n));
    }
    let id = s
        .strip_prefix("land-")
        .is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit() || b == b'-'));
    id.then(|| Which::Landing(s.into()))
        .ok_or_else(|| "neither a CI run's number nor a landing's id (land-...)".into())
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    Flow::Report(match &args.run {
        Which::Ci(run) => execute(&args, *run, io),
        Which::Landing(id) => landing(&args, id),
    })
}

/// The folder of this machine's run logs.
pub(super) fn local_runs() -> std::path::PathBuf {
    config().runs_dir()
}

/// The settings of `run` on this machine.
pub(in crate::cmd) fn config() -> paddock_run::config::Config {
    let env = crate::process_env::vars().collect();
    let cwd = crate::run_step::cwd();
    paddock_run::boot::config(&crate::run_step::around(&cwd, &env)).0
}

/// The folder of the logs for whoever has the repository already and starts no step.
pub(in crate::cmd) fn runs_dir_of(repo: &crate::worktree::git::Repo) -> std::path::PathBuf {
    let read = crate::kept_names::For::Reading("the logs of the commands that run");
    // conformance: dropped-error — `run` itself then keeps its logs in the user's own folder, which is what this gives
    let dev_targets = crate::places::dev_targets_in(read, repo, &|k| crate::process_env::var(k)).ok();
    let around = crate::run_step::folders(dev_targets.as_deref());
    paddock_run::boot::config(&around).0.runs_dir()
}

fn landing(a: &Args, id: &str) -> Result<Report, CliError> {
    if a.errors || a.program || a.warnings || a.follow || !a.job.is_empty() {
        return Err(
            CliError::usage("--errors, --program, --warnings, --follow and --job are for a CI run.")
                .with_hint("`./dev runs log <landing>` names its CI runs."),
        );
    }
    let events = super::open::land_dir()
        .ok_or("not inside a checkout of the repository".to_string())
        .and_then(|d| {
            let file = d.join(id).join("events.clef");
            std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))
        })
        .map_err(|e| {
            CliError::new(
                Exit::NotMeasured,
                format!("::error::runs log: landing {id}: {e}. Next step: check the id; a landing's files are kept for 14 days."),
            )
        })?;
    let runs = local_runs();
    let lines = log::landing(&Landing {
        events: &events,
        runs: &runs,
    });
    Ok(Report::new(serde_json::json!({"landing": id, "lines": lines}), lines.join("\n")))
}

fn execute(a: &Args, run: u64, io: &mut Io<'_>) -> Result<Report, CliError> {
    let token = token()?;
    let mut http = CurlHttp;
    let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
    let not_measured = |e: String| {
        CliError::new(
            Exit::NotMeasured,
            format!(
                "::error::runs log: run {}: {}. Next step: check the run id and the job's name, and that GITEA_TOKEN can read the repository.",
                run,
                scrub(&e, &token)
            ),
        )
    };
    if a.follow {
        return follow(a, run, &mut client, io, &token);
    }
    if a.errors {
        let (value, text) = log::errors(&mut client, run, &a.job).map_err(not_measured)?;
        return Ok(Report::new(value, text));
    }
    if a.program {
        let (value, text) = log::programs_of(&mut client, run, &a.job).map_err(not_measured)?;
        return Ok(Report::new(value, text));
    }
    if a.warnings {
        let settings = crate::ci_runs::root_here()
            .ok_or("not inside a checkout of the repository".to_string())
            .and_then(|root| crate::run_settings::Settings::read(&root))
            .map_err(not_measured)?;
        let (value, text) = log::warnings_of(&mut client, run, &a.job, &settings.helpers).map_err(not_measured)?;
        return Ok(Report::new(value, text));
    }
    let events = super::open::land_dir().map_or(Ok(None), |d| landing_events::find(&d, run));
    let events = crate::log_text::or_warn(
        events,
        "runs log: whether a landing waited for this run is not known, so its steps are not shown",
    )
    .flatten();
    let runs = local_runs();
    let around = events.as_ref().map(|(_, t)| Landing { events: t, runs: &runs });
    let lines = log::lines(&mut client, run, &a.job, around.as_ref()).map_err(not_measured)?;
    Ok(Report::new(serde_json::json!({"run": run, "lines": lines}), lines.join("\n")))
}

fn follow(a: &Args, run: u64, client: &mut Client<'_>, io: &mut Io<'_>, token: &str) -> Result<Report, CliError> {
    // clock: matter — the longest time that a person gave
    let until = Instant::now() + a.max;
    let mut pause = || {
        let left = until.saturating_duration_since(Instant::now());
        std::thread::sleep(LOOK.min(left));
        !left.is_zero()
    };
    // With --json the one object comes at the end, and the lines go where messages go.
    let out = if io.json { &mut *io.err } else { &mut *io.out };
    let mut say = |l: &str| crate::log_text::write_line(out, &scrub(l, token)).is_ok();
    let how = match log::follow(client, Follow::new(run, &a.job), &mut pause, &mut say) {
        Stopped::Over => "is over",
        // says-none: it says what this command does
        Stopped::Reader => "is no longer followed",
        Stopped::Time => {
            return Err(CliError::new(
                Exit::NotMeasured,
                format!(
                    "::error::runs log: run {} still goes after --max. Next step: run the command again.",
                    run
                ),
            ));
        }
    };
    Ok(Report::new(
        serde_json::json!({"run": run, "followed": how}),
        format!("run {} {how}", run),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_is_a_number_or_a_landings_id_and_never_a_path() {
        assert!(matches!(which("11811"), Ok(Which::Ci(11811))));
        assert!(matches!(which("land-20261223102424-39310"), Ok(Which::Landing(_))));
        for bad in ["", "land-", "land-../../x", "land-1/..", "main"] {
            assert!(which(bad).is_err(), "{bad}");
        }
    }
}
