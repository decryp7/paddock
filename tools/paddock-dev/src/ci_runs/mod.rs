// ci-runs-reader: the commands over the client: triage, schedule-skip, verdict
//! The `ci` commands over the Gitea Actions API (read-only):
//!
//! - `ci triage <run>`: NEW, ALREADY FAILING ON MAIN or FLAKY for each failed test of a run ([`triage`]); its flake history is
//!   [`flakes`] (the tests nextest and Playwright marked flaky, vitest's failed specs, and tests that failed and then passed on
//!   a rerun of the same commit; the log readers are [`logfind`]). A run whose logs cannot be read is "not measured", never
//!   "no flakes" (ER-33).
//! - `ci verdict --workflow <file> --sha <sha>`: is there a full green run of the workflow on the commit ([`verdict`]; exit 0, 5
//!   red or partial only, 6 not measured). The one reader of the runs for a pass/fail answer; the tag workflow asks it.
//! - `ci schedule-skip`: whether a scheduled run ends early because a landing is in CI ([`schedule_skip`]; the job token in
//!   `PLAN_TOKEN` or `GITEA_TOKEN`, and it never fails the run).
//!
//! The API client ([`client`]) reuses the planner's [`Http`](crate::http::Http) and [`GiteaRuns`](crate::plan_since::GiteaRuns).
//! The token is read from `GITEA_TOKEN`, travels in a header only and is printed nowhere.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod after_landing;
pub mod artifact;
pub mod artifact_upload;
pub mod board;
pub mod cache_audit;
pub mod cancel;
pub mod client;
pub mod dispatch;
pub mod dispatch_guards;
pub mod dispatch_queue;
pub mod failed_first;
pub mod first_red;
pub mod fix_items;
pub mod flakes;
pub mod forgotten;
pub mod green;
pub mod held_dispatch;
pub mod infra;
pub mod job_record;
pub mod landing;
pub mod last_line;
pub mod logfind;
pub mod main_state;
pub mod nightly_hold;
pub mod record;
#[cfg(test)]
pub(crate) mod replay;
pub mod report_only;
pub mod results;
pub mod results_adapt;
pub mod results_find;
pub mod reuse;
pub mod role;
pub mod rule54;
pub mod run_test;
pub mod schedule_skip;
pub mod so_far;
pub mod step;
pub mod step_log;
pub mod tested;
#[cfg(test)]
pub(crate) mod testutil;
pub mod time;
pub mod tool_clone;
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
            format!(
                "trial of {branch}: no trial run of this head (dispatch it: `./dev ci dispatch ci.yml --trial {branch} --onto origin/main --max 2h`)"
            ),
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
                "trial of {branch}: not measured: {apps} has no ci.yml leg and no {workflow} trial of this head is listed (start it: `./dev ci dispatch {workflow} --trial {branch} --onto origin/main --activate {} --max 2h`)",
                apps.replace(", ", ",")
            ),
            Exit::NotMeasured,
        ),
    };
    let mut data = serde_json::json!({"state": state, "run": run, "branch": branch});
    // The reason a trial was not measured travels in the JSON too: a caller that reads only the wire must not be left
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
        Err(e) => verdict::Verdict::NotMeasured(no_token(&e)),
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
    let tested = token().map_err(|e| no_token(&e)).and_then(|token| {
        let mut http = CurlHttp;
        let mut client = Client::new(&mut http, server, repo, &token);
        verdict::apps_tested_by(&mut client, workflow, run)
    });
    crate::log_text::or_warn(
        tested,
        &format!("which apps run {run} tested is not known, so none counts as tested"),
    )
    .unwrap_or_default()
}

/// The night that [`nightly_hold_of`] judges, for a landing: from `server`'s `repo`; without `GITEA_TOKEN` it is not read, never green.
pub fn landing_night(server: &str, repo: &str, root: &std::path::Path) -> Result<Option<nightly_hold::Nightly>, nightly_hold::Unread> {
    night_for_hold(&mut CurlHttp, server, repo, token().map_err(|e| no_token(&e)), root)
}

/// [`landing_night`] through `http`, with this token or why there is none.
pub fn night_for_hold(
    http: &mut dyn crate::http::Http,
    server: &str,
    repo: &str,
    token: Result<String, String>,
    root: &std::path::Path,
) -> Result<Option<nightly_hold::Nightly>, nightly_hold::Unread> {
    let token = token.map_err(nightly_hold::Unread::of)?;
    let apps = dispatch_guards::apps_on_main(root).map_err(nightly_hold::Unread::of)?;
    let mut client = Client::new(http, server, repo, &token);
    nightly_hold::latest_for_hold(&mut client, &apps, (time::now_secs() as u64) * 1000)
}

/// The nightly hold ([`nightly_hold`], user decision 359): what `night` says to the landing of `change`, with the fix branches recorded in
/// `root`'s state folder and the rule's presence read from `root`'s history. `None`: what it says to any landing, whatever that changes.
pub fn nightly_hold_of(
    night: Result<Option<nightly_hold::Nightly>, nightly_hold::Unread>,
    root: &std::path::Path,
    change: Option<&nightly_hold::Change<'_>>,
) -> nightly_hold::Hold {
    let state = crate::git::state_dir(crate::kept_names::For::Kept(crate::kept_names::Kept::PrePushState), root);
    nightly_hold::judge(
        night,
        &mut || {
            change.map_or(Ok(std::collections::BTreeSet::new()), |change| {
                nightly_hold::apps_changed(root, change)
            })
        },
        &mut |sha| nightly_hold::has_rule(root, sha),
        &mut || nightly_hold::read_acks(&state, "nightly"),
        &mut |commit, sha| nightly_hold::in_tree(root, commit, sha),
        &mut || nightly_hold::read_unmeasured(&state),
    )
}

/// The red jobs without a recorded fix of the newest run on real Windows after a landing ([`after_landing::open_reds`]).
pub fn after_landing_through(
    http: &mut dyn crate::http::Http,
    server: &str,
    repo: &str,
    token: Result<String, String>,
    root: &std::path::Path,
) -> Result<Option<(u64, usize)>, String> {
    let newest = after_landing::newest(&mut Client::new(http, server, repo, &token?))?;
    let state = crate::git::state_dir(crate::kept_names::For::Kept(crate::kept_names::Kept::PrePushState), root);
    let acks = nightly_hold::read_acks(&state, "nightly")?;
    after_landing::open_reds(newest, &acks, &mut |commit, sha| nightly_hold::in_tree(root, commit, sha))
}

/// The answer of a reader of runs that has no token.
pub(crate) fn no_token(e: &CliError) -> String {
    format!("{}, so the runs cannot be read", e.message.trim_end_matches('.'))
}

pub(crate) fn token() -> Result<String, CliError> {
    token_from(crate::process_env::var("GITEA_TOKEN"))
}

pub(crate) fn token_from(value: Option<String>) -> Result<String, CliError> {
    token_that_can(value, "read the Gitea API")
}

/// [`token_from`] for a command that needs more than reading: `what` says in the hint what the token has to be able to do.
pub(crate) fn token_that_can(value: Option<String>, what: &str) -> Result<String, CliError> {
    value.filter(|t| !t.is_empty()).ok_or_else(|| {
        CliError::usage("GITEA_TOKEN is not set.").with_hint(format!("Run `source ~/.zshenv`, or export a token that can {what}."))
    })
}

/// The folder containing `.git`, from `start` upwards.
pub(crate) fn find_root(start: &std::path::Path) -> Option<PathBuf> {
    crate::ci_run::find_root(start)
}

/// The folder containing `.git`, from the current folder upwards.
pub(crate) fn root_here() -> Option<PathBuf> {
    crate::log_text::or_warn(std::env::current_dir(), "the current folder is not known").and_then(|d| find_root(&d))
}

/// The verdict of `workflow` on `sha` from the family's server: the one reader (`ci verdict` and the pre-push shortcut). Without a
/// token it is NotMeasured, never green.
pub fn ci_verdict(workflow: &str, sha: &str) -> verdict::Verdict {
    match token() {
        Err(e) => verdict::Verdict::NotMeasured(no_token(&e)),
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
        let e = token_that_can(None, "write Actions").unwrap_err();
        assert!(e.text().ends_with("or export a token that can write Actions."), "{e}");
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
