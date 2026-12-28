use crate::ci_runs::{SERVER, fix_items, token};
use crate::cmd::{Flow, Io};
use crate::http::Http;
use crate::land::records;
use crate::overview::page::{OVERVIEW_MARK, not_read, page};
use crate::overview::read::{CiServer, Files, Place, facts};
use crate::wait::CurlUntil;
use paddock_cli::{CliError, Report};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 149;

/// Writes one page for a phone, in one HTML file: what ran, which errors are still open, what waits and how long the CI of the landings
/// took.
///
/// It reads the server, the logs and landings of this machine and the roadmap, and changes none of them. What cannot be read
/// stands on the page as "not known" with the reason, and is printed here too.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The file to write, over an older overview only. Without it the page goes into the repository's git folder.
    #[arg(long, value_name = "FILE")]
    out: Option<PathBuf>,
    /// Read the server with git first; without it the page says how old git's view of the server is.
    #[arg(long)]
    fetch: bool,
    /// The repository.
    #[arg(long, default_value = crate::ci_server::REPO)]
    repo: String,
    /// The Gitea server.
    #[arg(long, default_value = SERVER)]
    server: String,
}

/// The page's own file in the repository's git folder, where no commit and no clean-up sees it.
const FILE: &str = "overview.html";

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(args))
}

fn execute(a: Args) -> Result<Report, CliError> {
    let repo = super::roadmap::repo()?;
    let file = match a.out {
        Some(file) => std::path::absolute(&file).map_err(|e| CliError::usage(format!("{} cannot be a file: {e}.", file.display())))?,
        None => repo.common_dir.join(FILE),
    };
    // Before the minute of reading; the writer asks again.
    super::roadmap::may_write(&file, OVERVIEW_MARK)?;
    if a.fetch {
        repo.git()
            .with_own_environment()
            // says-none: an option of git
            .text(&["fetch", "--quiet", "origin"])
            .map_err(|e| CliError::failure(e.to_string()).with_hint("Leave --fetch out to make the page from what git saw last."))?;
    }
    let files = Files {
        runs: super::runs::config().runs_dir(),
        landings: crate::git::state_dir(
            crate::kept_names::For::Reading("how the landings ended, from their folders"),
            &repo.primary,
        )
        .join("land"),
        ended: records::file_of(&repo.primary),
        flaky: fix_items::note_path(&repo.primary),
    };
    let begun = std::time::Instant::now();
    let connect = |most| Box::new(CurlUntil::after(most)) as Box<dyn Http>;
    let facts = facts(&Place::new(
        repo,
        files,
        CiServer {
            address: a.server,
            repo: a.repo,
            token: token().map_err(|e| e.to_string()),
            connect: &connect,
            elapsed: &|| begun.elapsed(),
        },
        crate::roadmap::now()?,
        std::env::vars_os(),
    ));
    let page = page(&facts);
    super::roadmap::write_page(&file, OVERVIEW_MARK, &page.html)?;
    let missing: Vec<String> = not_read(&facts).into_iter().map(|(what, why)| format!("{what}: {why}")).collect();
    let mut text = vec![format!("the overview is in {}", file.display())];
    text.extend(missing.iter().map(|m| format!("not known: {m}")));
    if page.not_known > 0 {
        text.push(format!(
            "values on it that are not known, each with its reason there: {}",
            page.not_known
        ));
    }
    Ok(Report::new(
        serde_json::json!({"overview": file, "notRead": missing, "notKnown": page.not_known}),
        text.join("\n"),
    ))
}
