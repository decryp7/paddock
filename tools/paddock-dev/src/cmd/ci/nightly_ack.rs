use crate::ci_runs::{SERVER, find_root, nightly_hold, nightly_of};
use crate::cmd::{Flow, Io};
use paddock_cli::{CliError, Exit, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 530;

/// Records the fix branch of a red job of the newest scheduled nightly on main (or `--run`), in the repository's state folder: a red
/// nightly holds trains' landings until each red job has one or a later nightly is green (user decision 359). The branch must be
/// pushed. Exit 0 recorded, 5 refused (not a red job), 6 the nightly could not be read.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The red job, as the nightly run names it (quote it: `"crate (windows-latest)"`).
    job: String,
    /// The pushed branch that fixes it (`refs/remotes/origin/<branch>` must exist: run `git fetch origin` after pushing).
    #[arg(long)]
    fix_branch: String,
    /// The nightly run (default: the newest finished scheduled nightly on main).
    #[arg(long)]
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

/// `ci nightly-ack`: records the fix branch of a red nightly job in the repository's state folder (user decision 359), so the nightly no
/// longer holds a landing for that job.
fn execute(a: &Args) -> Result<Report, CliError> {
    let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("The current folder cannot be read: {e}.")))?;
    let root = find_root(&cwd).unwrap_or(cwd);
    let remote = format!("refs/remotes/origin/{}", a.fix_branch);
    if crate::git::Git::new(&root)
        .text(&["rev-parse", "--verify", "--quiet", &remote])
        .is_err()
    {
        return Err(
            CliError::failure(format!("the fix branch {} has no pushed copy ({remote} is missing).", a.fix_branch))
                .with_hint("Push the branch, run `git fetch origin`, then record it again."),
        );
    }
    let n = match nightly_of(a.run, &a.server, &a.repo) {
        Ok(n) => n,
        Err(r) => return Ok(r),
    };
    let state = crate::git::state_dir(&root);
    match nightly_hold::record_ack(&state, &n, &a.job, &a.fix_branch) {
        Ok(()) => Ok(Report::new(
            serde_json::json!({"run": n.run, "job": a.job, "fix_branch": a.fix_branch}),
            format!(
                "recorded {} as the fix branch of {:?} of nightly run {} ({})",
                a.fix_branch,
                a.job,
                n.run,
                nightly_hold::ack_path(&state, n.run).display()
            ),
        )),
        Err(why) => {
            Ok(Report::new(serde_json::json!({"run": n.run, "recorded": false}), format!("not recorded: {why}")).with_exit(Exit::Findings))
        }
    }
}
