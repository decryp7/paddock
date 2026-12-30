// ci-runs-reader: makes the board of the roadmap for a person, with no pass/fail on a commit
use crate::ci_runs::artifact_upload::ThisRun;
use crate::ci_runs::board::{PAGE, PrivateRun, Texts, send, shelf};
use crate::ci_runs::main_state::{Judged, address, main_state};
use crate::ci_runs::{SERVER, client::Client, token};
use crate::cmd::{Flow, Io};
use crate::roadmap::{self as own, CiSight, Machine};
use crate::wait::CurlUntil;
use crate::worktree::git::Repo;
use devkit_roadmap::{Links, Repository};
use paddock_cli::{CliError, Report};
use paddock_run::mask::Secrets;
use std::path::PathBuf;
use std::time::Duration;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 427;

/// For so many days the page is kept: Gitea's own default for what a run sends (see `run_page.rs`).
const DAYS: u32 = 90;
/// The reading of all runs together takes at most this long; what was not read by then is "not known" on the page.
const READING: Duration = Duration::from_secs(3 * 60);
/// The question whether the repository is private takes at most this long.
const ASKING: Duration = Duration::from_secs(60);
/// The workflow whose run lands a commit of the project.
const LANDS: &str = "ci.yml";

/// Makes the board of the roadmap in a CI job and sends it to the job's own run.
///
/// It runs in a checkout of the project. It sends nothing when an entry holds what looks like a secret, or when the server
/// does not say that the repository of the run is private. With `--to <file>` it writes the page there and sends nothing.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The folder of the roadmap: a checkout of its repository, with all its commits.
    #[arg(long, value_name = "FOLDER")]
    roadmap: PathBuf,
    /// The repository of the roadmap.
    #[arg(long, value_name = "OWNER/NAME")]
    repo: String,
    /// The project whose work the entries are.
    #[arg(long, value_name = "OWNER/NAME", default_value = crate::ci_server::REPO)]
    project: String,
    /// More repositories whose main branch stands on the first lines (comma separated).
    #[arg(long, value_name = "OWNER/NAME", value_delimiter = ',')]
    also: Vec<String>,
    /// Write the page into this file instead of sending it.
    #[arg(long, value_name = "FILE")]
    to: Option<PathBuf>,
    /// The Gitea server.
    #[arg(long, default_value = SERVER)]
    server: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    // The reason can hold a value out of an entry, or what a server said, and the log of the job shows it.
    let hidden = |why: CliError| {
        let secrets = Secrets::of_process();
        CliError {
            message: secrets.hide(&why.message),
            hint: secrets.hide(&why.hint),
            ..why
        }
    };
    Flow::Report(execute(&args).map_err(hidden))
}

/// Where the page goes.
enum Goes<'a> {
    /// Into a file on this machine.
    Into(&'a std::path::Path),
    /// To the run of this job.
    To(PrivateRun),
}

fn execute(a: &Args) -> Result<Report, CliError> {
    let env = crate::process_env::vars().collect();
    let root = crate::ci_runs::root_here().ok_or_else(|| CliError::failure("no board: this is no checkout of the project."))?;
    let project = Repo::discover(&root).map_err(|e| CliError::failure(format!("no board: {e}")))?;
    let token = token()?;
    // Asked before an entry is read: the log of a public repository shows no word of one, not even in an error.
    let goes = match &a.to {
        Some(file) => Goes::Into(file),
        None => Goes::To(PrivateRun::asked(
            &mut Client::new(&mut CurlUntil::after(ASKING), &a.server, &a.repo, &token),
            own_run()?,
        )?),
    };
    let own_run = match &goes {
        Goes::Into(_) => None,
        Goes::To(run) => Some(run.id()),
    };
    let texts = Texts::read(&own::store(&a.roadmap)?)?.cleared(&root, &env)?;

    let mut http = CurlUntil::after(READING);
    let by_workflows = |repo: &String| {
        (
            repo.clone(),
            Judged::ByWorkflows {
                own: own_run.filter(|_| *repo == a.repo),
            },
        )
    };
    let lands = Judged::AsLandings {
        workflow: LANDS,
        root: &root,
    };
    let all = [(a.project.clone(), lands), by_workflows(&a.repo)]
        .into_iter()
        .chain(a.also.iter().map(by_workflows));
    let repositories = all.map(|(repo, by)| Repository {
        // per-item: each repository has its own list of runs.
        main: main_state(
            &mut Client::new(&mut http, &a.server, &repo, &token),
            &address(&a.server, &repo),
            by,
        ),
        name: repo,
    });
    let repositories = repositories.collect();
    let links = Links {
        runs: Ok(format!("{}/actions/runs/", address(&a.server, &a.project))),
        roadmap: shelf(&a.server, &a.repo, &a.roadmap),
        project: shelf(&a.server, &a.project, &root),
    };
    let sight = CiSight::new(Machine::new(project, crate::land::real::merges_cleared));
    let board = texts.board(&sight, &own::now()?, &Secrets::of_process(), links, repositories);

    let place = match goes {
        Goes::Into(file) => {
            let page = board.to_send().map_err(own::refused)?;
            crate::cmd::roadmap::write_page(file, devkit_roadmap::BOARD_MARK, &own::typed(page))?;
            file.display().to_string()
        }
        Goes::To(run) => {
            let run = run.id();
            let to = ThisRun::of(&env).map_err(|e| CliError::failure(format!("no board: {e}.")))?;
            let mut http = CurlUntil::after(ASKING);
            let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
            send(&board, &mut client, run, &mut |page| {
                to.send(PAGE, "text/html", page, DAYS).map_err(|e| e.to_string())
            })?;
            // The file's own address: in the preview of the server no jump moves the page.
            let link = format!("{}/actions/runs/{run}/artifacts/{PAGE}", address(&a.server, &a.repo));
            if let Some(path) = crate::process_env::var("GITHUB_STEP_SUMMARY").filter(|p| !p.is_empty()) {
                crate::ci_runs::append(&path, &format!("[Open the board]({link})\n"))?;
            }
            link
        }
    };
    Ok(Report::new(serde_json::json!({"board": place}), format!("the board is in {place}")))
}

/// The run of this job.
fn own_run() -> Result<u64, CliError> {
    let id = crate::process_env::var("GITHUB_RUN_ID").and_then(|id| id.trim().parse().ok());
    id.ok_or_else(|| {
        CliError::failure("no board: GITHUB_RUN_ID names no run, and only a step of a CI job has one to send the page to.")
            .with_hint("Outside CI name a file with `--to <file>`.")
    })
}
