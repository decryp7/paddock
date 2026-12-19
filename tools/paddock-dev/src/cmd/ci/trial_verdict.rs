// ci-runs-reader: ci trial-verdict: the command over the runs client, moved from ci_runs/mod.rs
use crate::ci_runs::client::Client;
use crate::ci_runs::{SERVER, token, trial_report, verdict};
use crate::cmd::{Flow, Io};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 390;

/// What the member's own trial run says (the run `./dev merge sync-member` dispatched with `ci dispatch --trial`): `green` (exit 0),
/// `red` (5), `running`, `no-run` or `not-measured` (6, never a pass). Read by `merge check`.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The workflow file whose runs are read.
    #[arg(long, default_value = "ci.yml")]
    workflow: String,
    /// The member's branch (the trial ref is `trial/<branch>`).
    #[arg(long)]
    branch: String,
    /// The member's head, the full 40-hex commit id: only a trial merge of exactly this head counts.
    #[arg(long)]
    member_sha: String,
    /// Apps (comma separated) whose legs the trial's declared scope must hold: a trial made with `--activate` for them (user decision 306).
    /// A green trial that has no leg of one of them is not measured.
    #[arg(long, value_name = "APPS", value_delimiter = ',')]
    needs_apps: Vec<String>,
    /// Read this run of the trial instead of the newest one (it must be a trial merge of `--member-sha`).
    #[arg(long, value_name = "RUN")]
    run: Option<u64>,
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

/// `ci trial-verdict`: what the member's own trial run (`ci dispatch --trial`) says, through the one reader ([`verdict::trial`]).
/// Exit 0 green, 5 red, 6 still running, no trial run of this head, or not measured (never a pass, ER-33). `--json` carries `state`:
/// `green`, `red`, `running`, `no-run` or `not-measured`, and `run` when there is one.
fn execute(a: &Args) -> Result<Report, CliError> {
    if a.member_sha.len() != 40 || !a.member_sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(
            CliError::usage(format!("--member-sha {:?} is not a full 40-hex commit id.", a.member_sha))
                .with_hint("Pass the whole sha (`git rev-parse HEAD`)."),
        );
    }
    let t = match token() {
        Err(_) => verdict::Trial::NotMeasured("GITEA_TOKEN is not set, so the runs cannot be read".into()),
        Ok(token) => {
            let mut http = CurlHttp;
            let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
            verdict::trial_run(&mut client, &a.workflow, &a.branch, &a.member_sha, &a.needs_apps, a.run)
        }
    };
    Ok(trial_report(&t, &a.branch))
}
