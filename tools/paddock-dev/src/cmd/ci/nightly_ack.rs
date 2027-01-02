use crate::ci_runs::{SERVER, find_root, nightly_hold, nightly_of};
use crate::cmd::{Flow, Io};
use paddock_cli::{CliError, Exit, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 530;

/// Records the fix branch of a red job of the newest scheduled nightly on main (or `--run`), in the repository's state folder: a red
/// nightly holds landings until each red job has one or a later nightly is green (user decision 359); an app's job holds only that app's. The branch must be
/// pushed. Exit 0 recorded, 5 refused (not a red job), 6 the nightly could not be read.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The red job, as the nightly run names it (quote it: `"crate (windows-latest)"`). Not given with `--unmeasured`.
    #[arg(required_unless_present = "unmeasured")]
    job: Option<String>,
    /// A night that cannot be judged (its run cannot be read, it ran before the rule, its records are unreadable) stops every landing with
    /// no other way out: this records WHY, for the run named by `--run` and for that run only (decision 932 of 2026-12-23). The record is
    /// logged here and read by the hold; a later night is judged again.
    #[arg(long, value_name = "WHY", conflicts_with_all = ["fix_branch", "commit"])]
    unmeasured: Option<String>,
    /// The pushed branch that fixes it (`refs/remotes/origin/<branch>` must exist: run `git fetch origin` after pushing). Its commit is
    /// what is recorded; the hold is lifted for the job until that commit is on main, and counts the job fixed then.
    #[arg(long, required_unless_present_any = ["commit", "unmeasured"])]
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
    if let Some(why) = &a.unmeasured {
        let Some(run) = a.run else {
            return Err(
                CliError::failure("--unmeasured needs --run <id>: the one night it is for.".to_string())
                    .with_hint("Name the run the landing's hold printed."),
            );
        };
        let state = crate::git::state_dir(crate::kept_names::For::Kept(crate::kept_names::Kept::PrePushState), &root);
        return match nightly_hold::record_unmeasured(&state, run, why) {
            Ok(()) => Ok(Report::new(
                serde_json::json!({"run": run, "unmeasured": why}),
                format!(
                    "recorded: nightly run {run} may go though it cannot be judged ({}), for that run only: {why}",
                    nightly_hold::unmeasured_path(&state).display()
                ),
            )),
            Err(e) => Err(CliError::failure(e).with_hint("Say why in one line and record it again.")),
        };
    }
    let job = a.job.clone().unwrap_or_default();
    let ack = match nightly_hold::resolve_ack(&root, a.fix_branch.as_deref(), a.commit.as_deref()) {
        Ok(ack) => ack,
        Err(why) => return Err(CliError::failure(why).with_hint("Fix the argument and record it again.")),
    };
    let n = match nightly_of(a.run, &a.server, &a.repo) {
        Ok(n) => n,
        Err(r) => return Ok(r),
    };
    let state = crate::git::state_dir(crate::kept_names::For::Kept(crate::kept_names::Kept::PrePushState), &root);
    match nightly_hold::record_ack(&state, "nightly", &n, &job, &ack) {
        Ok(()) => Ok(Report::new(
            serde_json::json!({"run": n.run, "job": job, "fix_branch": ack.branch, "commit": ack.commit}),
            format!(
                "recorded {} ({}) as the fix of {:?} of nightly run {} ({})",
                ack.branch.as_deref().unwrap_or("no branch"),
                ack.commit.as_deref().map_or("no commit", |c| c.get(..10).unwrap_or(c)),
                job,
                n.run,
                nightly_hold::ack_path(&state, "nightly").display()
            ),
        )),
        Err(why) => {
            Ok(Report::new(serde_json::json!({"run": n.run, "recorded": false}), format!("not recorded: {why}")).with_exit(Exit::Findings))
        }
    }
}
