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
    /// The pushed branch that fixes it (`refs/remotes/origin/<branch>` must exist: run `git fetch origin` after pushing). Its commit is
    /// what is recorded; the hold is lifted for the job until that commit is on main, and counts the job fixed then.
    #[arg(long, required_unless_present = "commit")]
    fix_branch: Option<String>,
    /// The fix's commit, for a fix that already landed and whose branch is gone (or to pin a branch's commit): the hold counts the job
    /// fixed once this commit is an ancestor of `origin/main`.
    #[arg(long)]
    commit: Option<String>,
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

/// `ci nightly-ack`: records the fix (its commit, and its branch when it has one) of a red nightly job in the repository's state folder (user decision 359), so the nightly no
/// longer holds a landing for that job.
fn execute(a: &Args) -> Result<Report, CliError> {
    let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("The current folder cannot be read: {e}.")))?;
    let root = find_root(&cwd).unwrap_or(cwd);
    let ack = match nightly_hold::resolve_ack(&root, a.fix_branch.as_deref(), a.commit.as_deref()) {
        Ok(ack) => ack,
        Err(why) => return Err(CliError::failure(why).with_hint("Fix the argument and record it again.")),
    };
    let n = match nightly_of(a.run, &a.server, &a.repo) {
        Ok(n) => n,
        Err(r) => return Ok(r),
    };
    let state = crate::git::state_dir(&root);
    match nightly_hold::record_ack(&state, "nightly", &n, &a.job, &ack) {
        Ok(()) => Ok(Report::new(
            serde_json::json!({"run": n.run, "job": a.job, "fix_branch": ack.branch, "commit": ack.commit}),
            format!(
                "recorded {} ({}) as the fix of {:?} of nightly run {} ({})",
                ack.branch.as_deref().unwrap_or("no branch"),
                ack.commit.as_deref().map_or("no commit", |c| c.get(..10).unwrap_or(c)),
                a.job,
                n.run,
                nightly_hold::ack_path(&state, "nightly").display()
            ),
        )),
        Err(why) => {
            Ok(Report::new(serde_json::json!({"run": n.run, "recorded": false}), format!("not recorded: {why}")).with_exit(Exit::Findings))
        }
    }
}
