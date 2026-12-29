// ci-runs-reader: draws the page of one run for a person; no pass/fail on a commit
use crate::ci_runs::artifact_upload::ThisRun;
use crate::ci_runs::{SERVER, client::Client, token};
use crate::cmd::{Flow, Io};
use crate::runs::page::{self, summary};
use crate::runs::{read, report_file};
use crate::shown::{Shown, safe};
use crate::wait::CurlUntil;
use paddock_cli::{CliError, Exit, Report};
use paddock_run::mask::Secrets;
use std::path::{Path, PathBuf};
use std::time::Duration;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 426;

/// The page of a run and its file for programs.
const PAGE: &str = "run-page.html";
/// For so many days the two files are kept. It is Gitea's own default for what a run sends (`ARTIFACT_RETENTION_DAYS` under `[actions]` in
/// app.ini, unset on our server), written here because the upload has to name a day. A larger number would change nothing: the server keeps
/// no file longer than its setting.
const DAYS: u32 = 90;
/// All the reading together takes at most this long. The job that makes the page ends after 10 minutes, and by then the page has to be sent,
/// with what was read and the names of the rest.
const READING: Duration = Duration::from_secs(3 * 60);

/// Makes the page of one CI run, and beside it the same as a file for programs.
///
/// As the last job of a run it sends both to that run and writes
/// one line with the link into the job's summary. With `--to <folder>` it writes them there and sends nothing; that works on any machine and for
/// every run that the server still has. A page that can't be made never says anything about the run: how the run ended stands on the server.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The CI run.
    #[arg(long, value_name = "RUN")]
    run: u64,
    /// Write the two files into this folder instead of sending them.
    #[arg(long, value_name = "FOLDER")]
    to: Option<PathBuf>,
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

/// What was made of a run.
struct Made {
    said: Shown,
    page: String,
    file: String,
}

fn execute(a: &Args) -> Result<Report, CliError> {
    let secrets = Secrets::of_process();
    let made = make(a, secrets.clone());
    let said = made.as_ref().ok().map(|m| m.said.clone());
    let link = format!(
        "{}/{}/actions/runs/{}/artifacts/{PAGE}",
        a.server.trim_end_matches('/'),
        a.repo,
        a.run
    );
    let kept = made.and_then(|m| match &a.to {
        Some(folder) => write(folder, &m),
        None => send(&m).map(|()| link),
    });
    let kept = kept.map_err(|why| safe(&secrets, &why));
    let by_hand = format!("./dev ci run-page --run {} --to <folder>", a.run);
    if a.to.is_none()
        && let Some(path) = crate::process_env::var("GITHUB_STEP_SUMMARY").filter(|p| !p.is_empty())
    {
        crate::ci_runs::append(&path, &summary::line(said.as_ref(), &kept, &by_hand))?;
    }
    match kept {
        Ok(place) => {
            let said = said.unwrap_or_default();
            Ok(Report::new(
                serde_json::json!({"run": a.run, "said": said.as_str(), "page": place}),
                format!("{said}\n{place}"),
            ))
        }
        Err(why) => Err(CliError::new(
            Exit::NotMeasured,
            format!(
                "::error::ci run-page: run {}: no page: {why}. Next step: `{by_hand}` makes it on any machine.",
                a.run
            ),
        )),
    }
}

fn make(a: &Args, secrets: Secrets) -> Result<Made, String> {
    let token = token().map_err(|e| e.to_string())?;
    let root = crate::ci_runs::root_here().ok_or("not inside a checkout of the repository")?;
    let settings = crate::run_settings::Settings::read(&root)?;
    let mut http = CurlUntil::after(READING);
    let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
    let place = read::Place {
        server: &a.server,
        repo: &a.repo,
        settings: &settings,
        secrets,
        now: crate::ci_runs::time::now_secs() * 1_000_000,
    };
    let report = read::report(&mut client, place, a.run)?;
    Ok(Made {
        said: page::sentence(&report),
        page: page::page(&report, page::Clock::UTC),
        file: report_file::write(&report),
    })
}

/// The file for programs goes first: whoever finds the page finds that, too.
fn send(made: &Made) -> Result<(), String> {
    let run = ThisRun::of(&crate::process_env::vars().collect()).map_err(|e| e.to_string())?;
    for (name, kind, text) in [(report_file::NAME, "application/json", &made.file), (PAGE, "text/html", &made.page)] {
        run.send(name, kind, text.as_bytes(), DAYS).map_err(|e| format!("{name}: {e}"))?;
    }
    Ok(())
}

/// Where the page lies then.
fn write(folder: &Path, made: &Made) -> Result<String, String> {
    std::fs::create_dir_all(folder).map_err(|e| format!("cannot make {}: {e}", folder.display()))?;
    for (name, text) in [(report_file::NAME, &made.file), (PAGE, &made.page)] {
        let path = folder.join(name);
        std::fs::write(&path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    Ok(folder.join(PAGE).display().to_string())
}
