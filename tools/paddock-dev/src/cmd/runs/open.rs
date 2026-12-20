// ci-runs-reader: draws one run's times as a timeline through the one Gitea reader; it gives no pass/fail verdict on a commit
use crate::ci_runs::{SERVER, client::Client, token};
use crate::cmd::{Flow, Io};
use crate::runs::{adapt_ci, model::human, trace};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Exit, Report};
use std::path::{Path, PathBuf};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;

/// Draws one CI run as a timeline: when it was created, how long it waited, each job and step, and the landing that waited on it, as
/// a trace file for the Perfetto viewer. Reads the server and, when the landing's event file is still kept, that file; changes nothing
/// and opens and uploads nothing. A phase the data does not cover is drawn as "not measured" with its length.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The CI run to draw (the id `./dev ci dispatch` printed, `run <id>`).
    #[arg(long = "ci", value_name = "RUN")]
    run: u64,
    /// The trace file to write.
    #[arg(long, value_name = "FILE")]
    out: PathBuf,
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

/// The folder of the landing runs' kept files, when this folder is inside a repository.
fn land_dir() -> Option<PathBuf> {
    let root = crate::ci_runs::find_root(&std::env::current_dir().ok()?)?;
    Some(crate::git::state_dir(&root).join("land"))
}

fn execute(a: &Args) -> Result<Report, CliError> {
    let token = token()?;
    let mut http = CurlHttp;
    let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
    let land = land_dir();
    let timeline = adapt_ci::collect(&mut client, a.run, land.as_deref(), now_micros()).map_err(|e| {
        CliError::new(
            Exit::NotMeasured,
            format!(
                "::error::runs open: run {}: {}. Next step: check the run id and that GITEA_TOKEN can read the repository.",
                a.run,
                scrub(&e, &token)
            ),
        )
    })?;
    write_trace(&a.out, &trace::to_trace_json(&timeline))?;
    let gaps = timeline.not_measured();
    let mut lines = vec![format!(
        "run {}: {} spans in {} groups written to {}; {} not measured{}",
        a.run,
        timeline.spans.len(),
        timeline
            .spans
            .iter()
            .map(|s| s.group.as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        a.out.display(),
        gaps.len(),
        if gaps.is_empty() { String::new() } else { " (below)".to_string() }
    )];
    for s in &gaps {
        lines.push(format!(
            "  not measured: {} / {} ({}): {}",
            s.group,
            s.name,
            human(s.duration()),
            match &s.measure {
                crate::runs::model::Measure::NotMeasured(r) => r.as_str(),
                crate::runs::model::Measure::Measured => "",
            }
        ));
    }
    lines.push("The file holds job, step, branch and runner names, times and outcomes; no token, argument or file content.".to_string());
    lines.push(trace::how_to_open(&a.out.display().to_string()));
    Ok(Report::new(
        serde_json::json!({"run": a.run, "file": a.out.display().to_string(), "spans": timeline.spans.len(), "notMeasured": gaps.len()}),
        lines.join("\n"),
    ))
}

/// The time of the reading, in microseconds since the epoch: what a job that is still queued waits up to.
fn now_micros() -> i64 {
    crate::ci_runs::time::now_secs() * 1_000_000
}

/// The error text with the token cut out: the token never reaches an error text (decision 834).
fn scrub(text: &str, token: &str) -> String {
    if token.is_empty() {
        text.to_string()
    } else {
        text.replace(token, "[token]")
    }
}

fn write_trace(path: &Path, text: &str) -> Result<(), CliError> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| CliError::failure(format!("::error::runs open: cannot make {}: {e}.", dir.display())))?;
    }
    std::fs::write(path, text).map_err(|e| CliError::failure(format!("::error::runs open: cannot write {}: {e}.", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_is_cut_out_of_an_error_text() {
        assert_eq!(
            scrub("GET https://h/x?token=SECRET failed", "SECRET"),
            "GET https://h/x?token=[token] failed"
        );
        assert_eq!(scrub("nothing", ""), "nothing");
    }
}
