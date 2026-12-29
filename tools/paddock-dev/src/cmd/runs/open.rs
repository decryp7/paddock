use super::scrub;
use crate::ci_runs::{SERVER, client::Client, token};
use crate::cmd::{Flow, Io, roadmap};
use crate::run_settings::Settings;
use crate::runs::{adapt_ci, here, landing_events, model::human, page, read, trace, watch};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Exit, Report};
use paddock_run::mask::Secrets;
use std::path::{Path, PathBuf};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;

/// Makes the page of one CI run: how it ended, why it failed, what decided its length, and everything that ran, with the steps of the landing
/// that waited for it on this machine. Prints where the file is.
///
/// Reads the server and, when it is still kept, the landing's event file; changes neither. What could not be read stands on the page as
/// "not known" with its reason. With `--ci <run> --out <file>` it writes the older form instead, a trace file for the Perfetto viewer.
#[derive(clap::Args)]
#[command(group(clap::ArgGroup::new("which").required(true).args(["run", "trace"])))]
pub(crate) struct Args {
    /// The CI run whose page is made.
    #[arg(value_name = "RUN")]
    run: Option<u64>,
    /// Write a trace file of this run instead of the page.
    #[arg(long = "ci", value_name = "RUN", requires = "out")]
    trace: Option<u64>,
    /// The file to write. Without it the page goes over the last one, in the repository's git folder.
    #[arg(long, value_name = "FILE")]
    out: Option<PathBuf>,
    /// The repository.
    #[arg(long, default_value = crate::ci_server::REPO)]
    repo: String,
    /// The Gitea server.
    #[arg(long, default_value = SERVER)]
    server: String,
}

/// The page's own file in the repository's git folder, where no commit and no clean-up sees it. Each page goes over the one before.
const FILE: &str = "run-page.html";

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(match (args.run, args.trace, &args.out) {
        (Some(run), ..) => write_page(&args, run),
        (None, Some(run), Some(out)) => write_trace_of(&args, run, out),
        // The command line lets neither through.
        (None, ..) => Err(CliError::usage("name the run: ./dev runs open <run>.")),
    })
}

fn write_page(a: &Args, run: u64) -> Result<Report, CliError> {
    let repo = roadmap::repo()?;
    let file = match &a.out {
        Some(file) => std::path::absolute(file).map_err(|e| CliError::usage(format!("{} cannot be a file: {e}.", file.display())))?,
        None => repo.common_dir.join(FILE),
    };
    // Before the server is read; the writer asks again.
    roadmap::may_write(&file, page::MARK)?;
    let token = token()?;
    let secrets = Secrets::of_process();
    let root = crate::ci_runs::root_here().ok_or_else(|| CliError::usage("runs open runs inside a checkout: it reads its settings."))?;
    let settings = Settings::read(&root).map_err(|e| CliError::failure(format!("::error::runs open: {e}.")))?;
    let mut http = CurlHttp;
    let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
    let place = read::Place {
        server: &a.server,
        repo: &a.repo,
        settings: &settings,
        secrets,
        now: now_micros(),
    };
    let folder = crate::git::state_dir(
        crate::kept_names::For::Reading("the steps of the landing that waited for a run"),
        &repo.primary,
    );
    let report = read_with_landing(&mut client, place, run, &folder.join("land")).map_err(|e| not_read(run, &e, &token))?;
    // The page is read on this machine.
    roadmap::write_page(&file, page::MARK, &page_in(&jiff::tz::TimeZone::system(), &report))?;
    let said = page::sentence(&report);
    Ok(Report::new(
        serde_json::json!({"run": run, "said": said.as_str(), "page": file}),
        format!("{said}\nthe page is in {}", file.display()),
    ))
}

/// The page with the times as the clocks of `zone` stood when the run began; without a beginning, as they stand now.
fn page_in(zone: &jiff::tz::TimeZone, report: &crate::runs::report::Report) -> String {
    // conformance: dropped-error — the page itself says why the run's beginning is not known; here any moment of the run gives the clock
    let at = report.run.created.clone().unwrap_or(report.run.as_of);
    page::page(report, page::Clock::at(zone, at))
}

/// The report of `run`, with the landing that waited for it and whose events lie in `folder`.
fn read_with_landing(
    client: &mut Client<'_>,
    place: read::Place<'_>,
    run: u64,
    folder: &Path,
) -> Result<crate::runs::report::Report, String> {
    let secrets = place.secrets.clone();
    let mut report = read::report(client, place, run)?;
    let found = landing_events::find(folder, run);
    let found = found
        .as_ref()
        .map(|f| f.as_ref().map(|(_, text)| text.as_str()))
        .map_err(Clone::clone);
    let now = watch::landing(folder).map(|l| l.map(|l| l.id));
    report.here = here::of(found, now, run, &secrets);
    Ok(report)
}

fn not_read(run: u64, why: &str, token: &str) -> CliError {
    CliError::new(
        Exit::NotMeasured,
        format!(
            "::error::runs open: run {run}: {}. Next step: check the run id and that GITEA_TOKEN can read the repository.",
            scrub(why, token)
        ),
    )
}

/// The folder of the landing runs' kept files, when this folder is inside a repository.
pub(super) fn land_dir() -> Option<PathBuf> {
    let root = crate::ci_runs::root_here()?;
    Some(crate::git::state_dir(crate::kept_names::For::Reading("finds the landing that waited for a run"), &root).join("land"))
}

fn write_trace_of(a: &Args, run: u64, out: &Path) -> Result<Report, CliError> {
    let token = token()?;
    let mut http = CurlHttp;
    let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
    let land = land_dir();
    let timeline = adapt_ci::collect(&mut client, run, land.as_deref(), now_micros()).map_err(|e| not_read(run, &e, &token))?;
    write_trace(out, &trace::to_trace_json(&timeline))?;
    let gaps = timeline.not_measured();
    let mut lines = vec![format!(
        "run {}: {} spans in {} groups written to {}; {} not measured{}",
        run,
        timeline.spans.len(),
        timeline
            .spans
            .iter()
            .map(|s| s.group.as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        out.display(),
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
    // says-none: what the writer of the file puts into it
    lines.push("The file holds job, step, branch and runner names, times and outcomes; no token, argument or file content.".to_string());
    lines.push(trace::how_to_open(&out.display().to_string()));
    Ok(Report::new(
        serde_json::json!({"run": run, "file": out.display().to_string(), "spans": timeline.spans.len(), "notMeasured": gaps.len()}),
        lines.join("\n"),
    ))
}

/// The time of the reading, in microseconds since the epoch: what a job that is still queued waits up to.
fn now_micros() -> i64 {
    crate::ci_runs::time::now_secs() * 1_000_000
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
    fn the_page_has_the_landing_that_waited_for_the_run() {
        use crate::land::{
            Step,
            events::{Events, Outcome},
        };
        use crate::runs::{
            read_tests,
            report::{Here, LandingEnd},
        };
        let dir = tempfile::tempdir().unwrap();
        let read = || {
            let mut server = read_tests::server(read_tests::PASSED, |_| {});
            read_tests::with_place(|place| {
                let mut client = Client::new(&mut server, place.server, place.repo, "t");
                read_with_landing(&mut client, place, read_tests::PASSED, dir.path())
            })
        };
        assert_eq!(read().here, Here::NoLanding);
        let file = dir.path().join("land-a/events.clef");
        let mut ev = Events::new("land-a".into(), Box::new(|| 1_798_550_000_000_000), Some(file), Box::new(|_| {}));
        ev.run("a", read_tests::PASSED, "waits");
        let push = ev.start(Step::PushMain, "a", "");
        ev.end(push, Outcome::Ok, "");
        ev.branch_over("a", "landed");
        let Here::Landing { end, steps, .. } = read().here else {
            panic!("no landing")
        };
        assert_eq!((end, steps.len()), (LandingEnd::Landed(1_798_550_000_000_000), 1));
    }

    #[test]
    fn the_page_shows_the_clock_of_the_zone_that_it_is_read_in() {
        use crate::runs::read_tests;
        let mut server = read_tests::server(read_tests::PASSED, |_| {});
        let report = read_tests::with_place(|place| {
            let mut client = Client::new(&mut server, place.server, place.repo, "t");
            read::report(&mut client, place, read_tests::PASSED)
        });
        let zone = jiff::tz::TimeZone::fixed(jiff::tz::offset(8));
        let (there, utc) = (page_in(&zone, &report), page_in(&jiff::tz::TimeZone::UTC, &report));
        assert!(
            there.contains("UTC+8") && !utc.contains("UTC+8"),
            "the page does not name its clock"
        );
        assert_ne!(there.replace("UTC+8", "UTC"), utc, "the times are the same in both zones");
    }

    #[test]
    fn the_token_is_cut_out_of_an_error_text() {
        assert_eq!(
            scrub("GET https://h/x?token=SECRET failed", "SECRET"),
            "GET https://h/x?token=[token] failed"
        );
        assert_eq!(scrub("nothing", ""), "nothing");
    }
}
