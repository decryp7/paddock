//! The record a CI plan run saves (ADR 0117 D13): what the plan selected and what the change could reach, with its scope line. The
//! verdict reader finds the scope line there when the plan job's log is lost ([`crate::ci_runs::artifact::scope_of_run`]).

use crate::ci_runs::artifact::FileSink;
use crate::escape::{Record, Sel};
use crate::plan::Request;
use std::collections::BTreeMap;
use std::path::Path;

/// The record of a plan: what ran (`selected`: the graph's selection, what CI runs) and what the change could reach (the model's reach, the conservative one: every project when a file is
/// unowned).
pub fn record_for(
    commit: &str,
    base: Option<&str>,
    at: i64,
    selected: BTreeMap<String, Sel>,
    reached: &paddock_repo_graph::model::Reached,
    projects: &[(String, String)],
) -> Record {
    let mut reach: BTreeMap<String, Vec<String>> = reached
        .nodes
        .iter()
        .filter(|(id, _)| id.as_str() != "docs")
        .map(|(id, n)| (id.clone(), n.why.clone()))
        .collect();
    if reached.everything {
        let why = format!("an unowned file ({}) makes the plan answer everything", reached.unowned.join(", "));
        for (id, _) in projects {
            reach.entry(id.clone()).or_insert_with(|| vec![why.clone()]);
        }
    }
    Record {
        commit: commit.to_string(),
        base: base.map(str::to_string),
        at,
        reach,
        selected,
    }
}

/// How a git command that did not succeed ended, with the last of its standard error (ER-27); `None` when it succeeded.
fn git_failure(what: &str, status: std::process::ExitStatus, stderr: &[u8]) -> Option<String> {
    (!status.success()).then(|| format!("{what} failed ({status}): {}", String::from_utf8_lossy(stderr).trim()))
}

/// The commit time of `rev`.
fn commit_time(root: &Path, rev: &str) -> Result<i64, String> {
    let mut cmd = crate::git_env::git();
    cmd.arg("-C").arg(root).args(["log", "-1", "--format=%ct", rev, "--"]);
    let o = cmd.output().map_err(|e| format!("git log: {e}"))?;
    if let Some(why) = git_failure("git log", o.status, &o.stderr) {
        return Err(why);
    }
    String::from_utf8_lossy(&o.stdout)
        .trim()
        .parse()
        .map_err(|_| format!("git log {rev}: no commit time ({})", String::from_utf8_lossy(&o.stderr).trim()))
}

/// The model's reach of a commit with every project id and folder (what [`save_ci`] records beside the selection).
pub type ReachOf<'a> = dyn FnMut(&str) -> Result<(paddock_repo_graph::model::Reached, Vec<(String, String)>), String> + 'a;

/// The env variable that names the file the plan job writes its record to; the job's upload step publishes that folder as the run's
/// artifact `plan-record` (ci.yml stays read-only: nothing pushes a ref, ADR 0117 D13).
pub const RECORD_FILE_ENV: &str = "PLAN_RECORD_FILE";

/// What `dev plan --ci` does after planning in a workflow run: writes the selection record (`selected`, what this run's plan runs) with
/// the model's reach to `PLAN_RECORD_FILE`. Never fails the plan: a record that is not saved is a `::warning::` naming the cause (ER-27);
/// if the plan job's log is lost too, the run's scope cannot be read and is not measured. `reach` gives the model's reach (the graph planner has it already).
pub fn save_ci(root: &Path, req: &Request, selected: BTreeMap<String, Sel>, reach: &mut ReachOf, log: &mut dyn FnMut(&str)) {
    // Only a workflow run saves a record: a local `dev plan --ci` (and the golden harness, which removes GITHUB_*) writes no file, and a
    // workflow that names no file (every one but ci.yml) keeps none.
    if !std::env::var("GITHUB_ACTIONS").is_ok_and(|v| v == "true") {
        return;
    }
    let Some(file) = std::env::var_os(RECORD_FILE_ENV).filter(|f| !f.is_empty()) else {
        return;
    };
    let mut run = || -> Result<String, String> {
        let mut head = crate::git_env::git();
        head.arg("-C")
            .arg(root)
            .args(["rev-parse", "--verify", &format!("{}^{{commit}}", req.head)]);
        let o = head.output().map_err(|e| format!("git rev-parse: {e}"))?;
        if let Some(why) = git_failure("git rev-parse (head)", o.status, &o.stderr) {
            return Err(why);
        }
        let commit = String::from_utf8_lossy(&o.stdout).trim().to_string();
        let base = match &req.base {
            Some(b) => {
                let mut c = crate::git_env::git();
                c.arg("-C").arg(root).args(["rev-parse", "--verify", &format!("{b}^{{commit}}")]);
                let o = c.output().map_err(|e| format!("git rev-parse: {e}"))?;
                if let Some(why) = git_failure("git rev-parse (base)", o.status, &o.stderr) {
                    return Err(why);
                }
                Some(String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| crate::escape::valid_commit(s))
            }
            None => None,
        };
        let (reached, projects) = reach(&commit)?;
        let rec = record_for(
            &commit,
            base.as_deref(),
            commit_time(root, &commit)?,
            selected.clone(),
            &reached,
            &projects,
        );
        crate::escape::save(&FileSink { path: file.clone().into() }, &rec)?;
        Ok(commit)
    };
    match run() {
        Ok(c) => log(&format!("selection record saved for {}", &c[..c.len().min(9)])),
        Err(e) => log(&format!(
            "::warning::the selection record of this plan was not saved ({e}); if this job's log is lost too, the run's scope cannot be read and is not measured. Next: fix the cause above; nothing else is needed."
        )),
    }
}

/// The key under which the plan job also keeps its scope line (`plan scope: {json}`) in the record: the log that holds it can be
/// lost or cut short by the server (run 10253: 7.8 KB of the plan job's log), the artifact is not.
pub const SCOPE_KEY: &str = "scope";

/// `record` (the JSON [`save_ci`] wrote) with the scope `line` under [`SCOPE_KEY`]; every other field is kept, so [`crate::escape::Record::parse`]
/// reads it as before.
pub fn record_with_scope(record: &str, line: &str) -> Result<String, String> {
    let mut v: serde_json::Value = serde_json::from_str(record).map_err(|e| format!("not JSON: {e}"))?;
    v.as_object_mut().ok_or("not an object")?.insert(SCOPE_KEY.into(), line.into());
    serde_json::to_string(&v).map_err(|e| e.to_string())
}

/// Adds the plan's scope line to the record [`save_ci`] wrote, so a reader that finds the plan job's log cut short reads the same
/// declaration from the artifact ([`crate::ci_runs::artifact::scope_of_run`]). Never fails the plan: with no record file (not a workflow run, or
/// the record was not saved) it does nothing, and a record that cannot be rewritten is a `::warning::` (the log line is the other copy).
pub fn add_scope(line: &str, log: &mut dyn FnMut(&str)) {
    if !std::env::var("GITHUB_ACTIONS").is_ok_and(|v| v == "true") {
        return;
    }
    let Some(file) = std::env::var_os(RECORD_FILE_ENV).filter(|f| !f.is_empty()) else {
        return;
    };
    let file = std::path::PathBuf::from(file);
    let Ok(text) = std::fs::read_to_string(&file) else {
        return;
    };
    let rewritten = record_with_scope(&text, line).and_then(|t| std::fs::write(&file, t).map_err(|e| format!("{}: {e}", file.display())));
    if let Err(e) = rewritten {
        log(&format!(
            "::warning::the plan's scope line was not added to its record ({e}); a reader that cannot read this job's log cannot read the scope either. Next: nothing; the log line is the other copy."
        ));
    }
}
