// ci-runs-reader: ci trace: the command over the runs client, moved from ci_runs/mod.rs
use crate::ci_runs::client::Client;
use crate::ci_runs::{SERVER, token, trace};
use crate::cmd::{Flow, Io};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Exit, Report};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 335;

/// Fetches the Playwright trace and error context of a test's failed tries from a run's results artifacts (`<app>-<leg>-results-<n>`, the
/// ui job's `e2e-webkit-results`) into `--out`, with the `npx playwright show-trace` line for each (user decision 389). Read-only; the token is
/// never printed. Exit 0 files written, 6 not measured (no trace artifact, none holds the test, the server unreadable).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The CI run whose failed tries are wanted (an id from the run's URL).
    run: u64,
    /// The test's title (or enough of it to be one folder name's part): Playwright names a test's folder from its title.
    test: String,
    /// The folder to write under (`<out>/<run>/<artifact>/<test folder>/trace.zip`): a folder you own; nothing else is written.
    #[arg(long, value_name = "FOLDER")]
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

/// `ci trace`: writes the Playwright trace and error context of the test's failed tries from run `<run>` ([`trace::fetch`]), one `npx
/// playwright show-trace <file>` line each. Read-only on the server; the token is never printed. Exit 0 files written, 6 not measured (no
/// trace artifact, none holds the test, the server could not be read): never an empty pass.
fn execute(a: &Args) -> Result<Report, CliError> {
    let token = token()?;
    let mut http = CurlHttp;
    let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
    let not_measured = |why: String| {
        CliError::new(
            Exit::NotMeasured,
            format!(
                "::error::ci trace: run {}: {why}. Next step: read the run's artifacts on the server, or run the test again on a leg that keeps its trace.",
                a.run
            ),
        )
    };
    match trace::fetch(&mut client, a.run, &a.test, &a.out).map_err(not_measured)? {
        trace::Outcome::Fetched { wrote, refused } => {
            let mut lines: Vec<String> = wrote
                .iter()
                .map(|w| match w.entry.ends_with("trace.zip") {
                    true => format!("{}: npx playwright show-trace {}", w.artifact, w.path.display()),
                    false => format!("{}: {}", w.artifact, w.path.display()),
                })
                .collect();
            lines.extend(refused.iter().map(|r| format!("::warning::ci trace: {r}")));
            Ok(Report::new(
                serde_json::json!({ "run": a.run, "files": wrote.iter().map(|w| w.path.display().to_string()).collect::<Vec<_>>(), "refused": refused }),
                lines.join("\n"),
            ))
        }
        trace::Outcome::NoMatch { known, refused } => {
            let mut why = format!("no trace folder of a test titled like {:?}; the folders there are:", a.test);
            for k in known.iter().take(20) {
                why.push_str(&format!("\n  {k}"));
            }
            if known.len() > 20 {
                why.push_str(&format!("\n  ... and {} more", known.len() - 20));
            }
            for r in &refused {
                why.push_str(&format!("\n  not taken: {r}"));
            }
            Err(not_measured(why))
        }
        trace::Outcome::NoArtifact(why) => Err(not_measured(why)),
    }
}
