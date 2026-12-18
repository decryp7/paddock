// ci-runs-reader: ci triage: the command over the runs client, moved from ci_runs/mod.rs
use crate::ci_runs::client::Client;
use crate::ci_runs::triage::breaking;
use crate::ci_runs::{SERVER, members, time, token, triage};
use crate::cmd::{Flow, Io};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Exit, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 330;

/// For each failed test of a finished run: NEW, ALREADY FAILING ON MAIN (the last main run of the same workflow) or FLAKY (its
/// flake history). UNKNOWN when nothing proves either way. A NEW failure names its last green and first red run on the run's ref
/// and the commits and files between them (NOT MEASURED, exit 6, when they cannot be read). Read-only: it never quarantines or marks anything green (ER-12).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The finished CI run to triage (an id from the run's URL).
    run: u64,
    /// Compare with this run instead of the last finished main run of the same workflow.
    #[arg(long)]
    against: Option<u64>,
    /// The app whose flake history is read (default: the workflow's own app and the `app <name>` jobs of the run).
    #[arg(long)]
    app: Option<String>,
    /// The window of the flake history in days.
    #[arg(long, default_value_t = 14, value_parser = clap::value_parser!(u32).range(1..=366))]
    days: u32,
    /// Skip the flake history (faster: it reads the failed job logs of the window).
    #[arg(long)]
    no_history: bool,
    /// Also blame the members of a train built by hand: the first-parent merges between this base (for example `origin/main`) and
    /// the commit the run tested, each with the planner's answer for its own diff (ADR 0098). Read-only; run it in the
    /// integrator's checkout, which holds the train.
    #[arg(long, value_name = "BASE")]
    members: Option<String>,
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

/// `ci triage`: read-only; it quarantines nothing and marks nothing green (ER-12).
fn execute(a: &Args) -> Result<Report, CliError> {
    let token = token()?;
    let mut http = CurlHttp;
    let mut client = Client::new(&mut http, &a.server, &a.repo, &token);
    let req = triage::Request {
        run: a.run,
        against: a.against,
        app: a.app.clone(),
        days: a.days,
        history: !a.no_history,
        repo: a.repo.clone(),
        now_secs: time::now_secs(),
    };
    let report = triage::collect(&mut client, &req, &mut |l| crate::log_text::eline(l)).map_err(|e| {
        CliError::failure(format!("run {} could not be triaged: {e}", a.run))
            .with_hint("Check the network, that GITEA_TOKEN can read the repository, and that the run has finished.")
    })?;
    let (mut text, mut data, mut exit) = (report.text(), report.json(), report.exit());
    // User decision 753: each NEW failure names its last green and first red run and the commits between them. Read-only; an answer
    // that could not be read is NOT MEASURED (exit 6), never a guessed pair (ER-33).
    let root = crate::repo_root::repo_root(None).map_err(|e| e.message);
    let git = root.as_deref().ok().map(crate::git::Git::new);
    let between = |green: &str, red: &str| match (&git, &root) {
        (Some(g), _) => breaking::range(g, green, red),
        (None, Err(e)) => Err(format!("no checkout to read the commits from: {e}")),
        (None, Ok(_)) => Err("no checkout to read the commits from".to_string()),
    };
    let found = breaking::find(&mut client, &report, &between, &mut |l| crate::log_text::eline(l));
    if !found.is_empty() {
        text.push_str(&breaking::text(&found));
        data["breaking"] = breaking::json(&found);
        exit = breaking_exit(exit, breaking::all_measured(&found));
    }
    if let Some(base) = &a.members {
        // ADR 0098: blame the members of a hand-built train. Read-only; a member that cannot be read ends the blame (ER-33).
        let answer = (|| -> Result<(String, serde_json::Value), String> {
            let root = crate::repo_root::repo_root(None).map_err(|e| e.message)?;
            let git = crate::git::Git::new(&root);
            let failures = crate::queue::real::failures_of(&report, a.run, &mut http, &a.server, &a.repo, &token);
            let plan = |first: &str, merge: &str| crate::queue::real::run_planner(&root, first, merge);
            let members = members::read(&git, base, &report.head, &plan, members::needs_files(&failures))?;
            Ok(members::report(base, &report.head, &members, &failures))
        })();
        match answer {
            Ok((t, d)) => {
                text.push_str(&t);
                data["members"] = d;
            }
            Err(why) => {
                text.push_str(&format!(
                    "::error::the members of {base}..{} could not be blamed: {why}. Next step: run this in the checkout that holds the train, with its base fetched; the failures above stand.\n",
                    report.head.chars().take(9).collect::<String>()
                ));
                data["members"] = serde_json::json!({"error": why});
                exit = members_exit(exit, false);
            }
        }
    }
    // An answer with an UNKNOWN row or a gap is not a clean one: exit 5, so a script cannot read it as "nothing to worry about".
    Ok(Report::new(data, text).with_exit(exit))
}

/// The exit of `ci triage --members`: a blame that could not read the members (a plan, a merge) is NOT MEASURED (exit 6), whatever the
/// failures said; it never leaves the run's own answer standing as if it were the blame's.
fn members_exit(current: Exit, blame_read: bool) -> Exit {
    if blame_read { current } else { Exit::NotMeasured }
}

/// The exit of `ci triage` once the NEW failures were searched for their breaking commits: a search that could not be read is NOT
/// MEASURED (exit 6), whatever the failures said.
fn breaking_exit(current: Exit, all_measured: bool) -> Exit {
    members_exit(current, all_measured)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blame_that_could_not_read_the_members_is_not_measured_whatever_the_run_said() {
        assert_eq!(members_exit(Exit::Ok, false), Exit::NotMeasured);
        assert_eq!(members_exit(Exit::Findings, false), Exit::NotMeasured);
        assert_eq!(members_exit(Exit::Findings, true), Exit::Findings);
        assert_eq!(members_exit(Exit::Ok, true), Exit::Ok);
    }
}
