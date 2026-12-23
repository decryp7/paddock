// ci-runs-reader: the commands over the client: triage, schedule-skip, verdict
//! The `ci` commands over the Gitea Actions API (read-only):
//!
//! - `ci triage <run>`: NEW, ALREADY FAILING ON MAIN or FLAKY for each failed test of a run ([`triage`]); its flake history is
//!   [`flakes`] (the tests nextest and Playwright marked flaky, vitest's failed specs, and tests that failed and then passed on
//!   a rerun of the same commit; the log readers are [`logfind`]). A run whose logs cannot be read is "not measured", never
//!   "no flakes" (ER-33).
//! - `ci verdict --workflow <file> --sha <sha>`: is there a full green run of the workflow on the commit ([`verdict`]; exit 0, 5
//!   red or partial only, 6 not measured). The one reader of the runs for a pass/fail answer; the tag workflow asks it.
//! - `ci schedule-skip`: whether a scheduled run ends early because a train is in CI ([`schedule_skip`]; the job token in
//!   `PLAN_TOKEN` or `GITEA_TOKEN`, and it never fails the run).
//!
//! The API client ([`client`]) reuses the planner's [`Http`](crate::http::Http) and [`GiteaRuns`](crate::plan_since::GiteaRuns).
//! The token is read from `GITEA_TOKEN`, travels in a header only and is printed nowhere.

pub mod artifact;
pub mod cache_audit;
pub mod cancel;
pub mod client;
pub mod dispatch;
pub mod dispatch_guards;
pub mod dispatch_queue;
pub mod fix_items;
pub mod flakes;
pub mod gate_config;
pub mod gate_job;
pub mod green;
pub mod infra;
pub mod job_record;
pub mod landing;
pub mod logfind;
pub mod members;
pub mod nightly_hold;
pub mod record;
pub mod remote_driver;
pub mod remote_driver_real;
pub mod remote_log;
pub mod remote_rows;
pub mod remote_split;
#[cfg(test)]
mod replay;
pub mod report_only;
pub mod reservation;
pub mod results;
pub mod results_adapt;
pub mod results_find;
pub mod reuse;
pub mod role;
pub mod rule54;
pub mod run_test;
pub mod schedule_skip;
pub mod slow_record;
pub mod step_log;
mod tested;
#[cfg(test)]
pub(crate) mod testutil;
pub mod time;
pub mod trace;
pub mod triage;
pub mod trial;
pub mod verdict;

use crate::wait::CurlHttp;
use client::Client;
use paddock_cli::{CliError, Exit, Report};
use std::path::PathBuf;

/// The family's Gitea server.
pub const SERVER: &str = crate::ci_server::REAL;

/// The one URL a rerun posts to (ER-51: this run's own handle on the configured server, never "the newest run"): the job `job` alone
/// (Gitea's per-job rerun, which also reruns the jobs that need it and starts the next attempt; user decision 388), or every failed job
/// of the run.
pub fn rerun_url(server: &str, repo: &str, run: u64, job: Option<u64>) -> String {
    let base = format!("{}/api/v1/repos/{repo}/actions/runs/{run}", server.trim_end_matches('/'));
    match job {
        Some(job) => format!("{base}/jobs/{job}/rerun"),
        None => format!("{base}/rerun-failed-jobs"),
    }
}

/// The report for a trial state (the words are the ones `merge check` prints).
pub fn trial_report(t: &verdict::Trial, branch: &str) -> Report {
    use verdict::Trial;
    let (state, run, text, exit) = match t {
        Trial::Green { run } => ("green", Some(*run), format!("trial of {branch}: run {run} is green"), Exit::Ok),
        Trial::Red { run, reason } => (
            "red",
            Some(*run),
            format!("trial of {branch}: run {run} is red: {reason}"),
            Exit::Findings,
        ),
        Trial::Running { run } => (
            "running",
            Some(*run),
            format!("trial of {branch}: run {run} is still running (not a pass)"),
            Exit::NotMeasured,
        ),
        Trial::NoRun => (
            "no-run",
            None,
            format!("trial of {branch}: no trial run of this head (run `./dev merge sync-member <train>` after merging the train)"),
            Exit::NotMeasured,
        ),
        Trial::NotMeasured(why) => (
            "not-measured",
            None,
            format!("trial of {branch}: not measured: {why}"),
            Exit::NotMeasured,
        ),
        Trial::OwnLeg {
            apps,
            workflow,
            run: Some(run),
        } => (
            "running",
            Some(*run),
            format!(
                "trial of {branch}: not measured: {apps} has no ci.yml leg; covered by {workflow} run {run}, which is still running (not a pass)"
            ),
            Exit::NotMeasured,
        ),
        Trial::OwnLeg { apps, workflow, run: None } => (
            "no-run",
            None,
            format!(
                "trial of {branch}: not measured: {apps} has no ci.yml leg and no {workflow} trial of this head is listed (`./dev merge ready-check` dispatches it, or `./dev ci dispatch {workflow} --trial {branch} --onto origin/main --activate {} --max 2h`)",
                apps.replace(", ", ",")
            ),
            Exit::NotMeasured,
        ),
    };
    let mut data = serde_json::json!({"state": state, "run": run, "branch": branch});
    // The reason a trial was not measured travels in the JSON too: a caller that reads only the wire (`merge ready-check`) must not be left
    // with a bare `not-measured` and no cause (train bk: the token was not set).
    if let Trial::NotMeasured(why) = t {
        data["why"] = serde_json::json!(why);
    }
    Report::new(data, text).with_exit(exit)
}

pub(crate) fn append(path: &str, text: &str) -> Result<(), CliError> {
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .map_err(|e| CliError::failure(format!("{path} cannot be written: {e}.")))
}

/// The verdict that lets `commit` land, from `server`'s `repo` (what `pre_push::landing_held` reads for its CI half): the complete green
/// run of `workflow` on it ([`verdict::verdict_landing_at`]), read with the token in `GITEA_TOKEN`; without one it is NotMeasured,
/// never green.
pub fn landing_verdict(server: &str, repo: &str, workflow: &str, sha: &str, root: &std::path::Path) -> verdict::Verdict {
    match token() {
        Err(_) => verdict::Verdict::NotMeasured("GITEA_TOKEN is not set, so the runs cannot be read".into()),
        Ok(token) => {
            let mut http = CurlHttp;
            let mut client = Client::new(&mut http, server, repo, &token);
            verdict::verdict_landing_at(&mut client, workflow, sha, root)
        }
    }
}

/// The apps run `run` of `workflow` tested (its declared scope's `app <app> (...)` legs), for the landing's rule 54 reading (user decision 382).
/// Without a token or a readable scope it is empty: nothing is assumed tested (ER-33), so a gates-off record is then not held.
pub fn tested_apps(server: &str, repo: &str, workflow: &str, run: u64) -> std::collections::BTreeSet<String> {
    let Ok(token) = token() else {
        return std::collections::BTreeSet::new();
    };
    let mut http = CurlHttp;
    let mut client = Client::new(&mut http, server, repo, &token);
    verdict::apps_tested_by(&mut client, workflow, run).unwrap_or_default()
}

/// What the counting run `run` of `workflow` settles of the installers the register wants built at `sha` (rule 54, user decision 784 (e)):
/// the apps are `docs/ci-rule54.toml`'s wish at that commit among the apps with a `bundle` block, the record is the run's own scope line
/// (for that exact commit), and a `due` app's legs are in the run's expected jobs, which the verdict has shown ran. `Ok` holds a notice to
/// print (empty when none); `Err` says why the landing is not held. Without a token or a readable record nothing is settled (ER-33).
pub fn bundles_cover(server: &str, repo: &str, workflow: &str, run: u64, sha: &str, root: &std::path::Path) -> Result<String, String> {
    let git = crate::git::Git::new(root);
    let src = rule54::AtRev {
        git: &git,
        rev: sha.to_string(),
    };
    let register = rule54::Register::read(&src)?;
    let wanted = register.bundles_wanted(&rule54::bundle_capable(&src)?);
    let token = token().map_err(|e| format!("the run's bundles record cannot be read: {e}"))?;
    let mut http = CurlHttp;
    let mut client = Client::new(&mut http, server, repo, &token);
    let (record, expected) = verdict::bundles_of(&mut client, workflow, run)?;
    record.covers(sha, &wanted, &expected)
}

/// The nightly hold of a landing ([`nightly_hold`], user decision 359) from `server`'s `repo`, with the fix branches recorded in `root`'s
/// state folder and the rule's presence read from `root`'s history; without `GITEA_TOKEN` it is not measured, never clear.
pub fn landing_nightly_hold(server: &str, repo: &str, root: &std::path::Path) -> nightly_hold::Hold {
    let apps = dispatch_guards::apps_in(root);
    let latest = match token() {
        Err(_) => Err(nightly_hold::Unread::of("GITEA_TOKEN is not set, so the runs cannot be read")),
        Ok(token) => match dispatch_guards::demos_in(root) {
            Err(e) => Err(nightly_hold::Unread::of(format!("the demo apps cannot be read: {e}"))),
            Ok(demos) => {
                let mut http = CurlHttp;
                let mut client = Client::new(&mut http, server, repo, &token);
                let mut answered = |sha: &str| {
                    dispatch_guards::answered_at_remote(&mut CurlHttp, server, repo, &token, sha, &apps, &demos)
                };
                nightly_hold::latest_for_hold(&mut client, &apps, &mut answered)
            }
        },
    };
    let state = crate::git::state_dir(root);
    nightly_hold::judge(
        latest,
        &mut |sha| nightly_hold::has_rule(root, sha),
        &mut || nightly_hold::read_acks(&state, "nightly"),
        &mut |commit, sha| nightly_hold::in_tree(root, commit, sha),
        &mut || nightly_hold::read_unmeasured(&state),
    )
}

/// Cancels run `id` of the family's server (the pre-push slow set calls this when a slow row fails): the line to print, or why not.
pub fn cancel_by_id(id: u64) -> Result<String, String> {
    let token = token().map_err(|e| e.to_string())?;
    let mut http = CurlHttp;
    cancel::cancel_run(&mut http, SERVER, crate::ci_server::REPO, &token, id).map(|d| d.line())
}

pub(crate) fn token() -> Result<String, CliError> {
    token_from(std::env::var("GITEA_TOKEN").ok())
}

pub(crate) fn token_from(value: Option<String>) -> Result<String, CliError> {
    value.filter(|t| !t.is_empty()).ok_or_else(|| {
        CliError::usage("GITEA_TOKEN is not set.").with_hint("Run `source ~/.zshenv`, or export a read token for the Gitea API.")
    })
}

/// The folder containing `.git`, from `start` upwards.
pub(crate) fn find_root(start: &std::path::Path) -> Option<PathBuf> {
    start.ancestors().find(|d| d.join(".git").exists()).map(PathBuf::from)
}

/// The verdict of `workflow` on `sha` from the family's server: the one reader (`ci verdict` and the pre-push shortcut). Without a
/// token it is NotMeasured, never green.
pub fn ci_verdict(workflow: &str, sha: &str) -> verdict::Verdict {
    match token() {
        Err(_) => verdict::Verdict::NotMeasured("GITEA_TOKEN is not set, so the runs cannot be read".into()),
        Ok(token) => {
            let mut http = CurlHttp;
            let mut client = Client::new(&mut http, SERVER, crate::ci_server::REPO, &token);
            verdict::verdict(&mut client, workflow, sha)
        }
    }
}

/// The nightly or weekly run that `--run` names, or the newest finished scheduled one on main: `Err` with the exit for "cannot be read" or "none".
pub(crate) fn nightly_of(run: Option<u64>, server: &str, repo: &str) -> Result<nightly_hold::Nightly, Report> {
    let not = |why: String| Report::new(serde_json::json!({"verdict": "not_measured"}), why).with_exit(Exit::NotMeasured);
    let token = token().map_err(|_| not("GITEA_TOKEN is not set, so the runs cannot be read".into()))?;
    let mut http = CurlHttp;
    let mut client = Client::new(&mut http, server, repo, &token);
    match run {
        Some(id) => nightly_hold::read(&mut client, id).map_err(|e| not(format!("not measured, never green (ER-33): {e}"))),
        None => match nightly_hold::latest(&mut client) {
            Ok(Some(n)) => Ok(n),
            Ok(None) => Err(not("no finished scheduled nightly on main among the newest runs".into())),
            Err(e) => Err(not(format!("the nightly runs on main cannot be read: {e}"))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_token_is_a_usage_error_that_names_the_next_step() {
        let e = token_from(None).unwrap_err();
        assert!(
            e.text().contains("GITEA_TOKEN is not set") && e.text().contains("source ~/.zshenv"),
            "{}",
            e.text()
        );
        assert!(token_from(Some(String::new())).is_err());
        assert_eq!(token_from(Some("t".into())).unwrap(), "t");
    }

    #[test]
    fn the_repository_root_is_the_folder_with_git() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("a/b")).unwrap();
        assert_eq!(find_root(&d.path().join("a/b")), None);
        std::fs::create_dir(d.path().join(".git")).unwrap();
        assert_eq!(find_root(&d.path().join("a/b")).as_deref(), Some(d.path()));
    }
}
