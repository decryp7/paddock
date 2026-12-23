// ci-runs-reader: the --installers flag reads the red run of installers.yml to write its fix record (decision 930 of 2026-12-23)
use crate::ci_runs::{SERVER, find_root, installers, nightly_hold, nightly_of};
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
    #[arg(long, conflicts_with = "installers")]
    run: Option<u64>,
    /// Record the fix of a red job of the demo installers (`installers.yml` on main) instead of a nightly's: the red run that counts now
    /// (decision 930 of 2026-12-23). The line stays red until the fix lands: only a landing that holds this commit passes.
    #[arg(long)]
    installers: bool,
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
    let (n, source) = if a.installers {
        (installers_red(a, &root)?, installers::SOURCE)
    } else {
        match nightly_of(a.run, &a.server, &a.repo) {
            Ok(n) => (n, "nightly"),
            Err(r) => return Ok(r),
        }
    };
    let state = crate::git::state_dir(&root);
    match nightly_hold::record_ack(&state, source, &n, &a.job, &ack) {
        Ok(()) => Ok(Report::new(
            serde_json::json!({"run": n.run, "job": a.job, "fix_branch": ack.branch, "commit": ack.commit}),
            format!(
                "recorded {} ({}) as the fix of {:?} of {source} run {} ({})",
                ack.branch.as_deref().unwrap_or("no branch"),
                ack.commit.as_deref().map_or("no commit", |c| c.get(..10).unwrap_or(c)),
                a.job,
                n.run,
                nightly_hold::ack_path(&state, source).display()
            ),
        )),
        Err(why) => {
            Ok(Report::new(serde_json::json!({"run": n.run, "recorded": false}), format!("not recorded: {why}")).with_exit(Exit::Findings))
        }
    }
}

/// The red run of the installers that counts now ([`installers::current_red`]); an error that says so when none is red or the runs cannot be read.
fn installers_red(a: &Args, root: &std::path::Path) -> Result<nightly_hold::Nightly, CliError> {
    let token = crate::ci_runs::token()?;
    let mut http = crate::wait::CurlHttp;
    let mut client = crate::ci_runs::client::Client::new(&mut http, &a.server, &a.repo, &token);
    match installers::current_red(&mut client, root) {
        Ok(Some(n)) => Ok(n),
        Ok(None) => Err(CliError::failure(
            "no installer job is red on main now (nothing counts against the base), so there is nothing to record a fix for.",
        )
        .with_hint("`./dev land` prints the installers' state at every landing.")),
        Err(why) => Err(CliError::failure(format!("the runs of installers.yml cannot be read: {why}."))
            .with_hint("Run `git fetch origin` and try again.")),
    }
}
