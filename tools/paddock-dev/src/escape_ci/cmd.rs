// ci-runs-reader: escapes: the previous green nightly's commit and the nightly's own failed jobs; the monitor judges plans, not a release
//! The edges of the escape monitor: the record a CI plan run saves and the nightly's `dev plan --escapes` (ADR 0117 WP-9). The
//! judgement itself is [`crate::escape::judge`]; this file reads the tree, the run and the arguments.

use crate::ci_runs::artifact::{ArtifactStore, FileSink};
use crate::escape::{Failure, Record, Sel, WHOLE_JOB, register};
use crate::plan::Request;
use crate::plan_ci::LINUX;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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
/// the model's reach to `PLAN_RECORD_FILE`. Never fails the plan: a record that is not saved makes the nightly `not measured` for that
/// commit, which says so (ER-27); the cause is a `::warning::`. `reach` gives the model's reach (the graph planner has it already).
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
            "::warning::the selection record of this plan was not saved ({e}); the next nightly counts this commit as not measured. Next: fix the cause above; nothing else is needed."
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

/// The failures of a nightly's run, from its failed jobs: a job names its project (the run's scope line, or the leg's app) and its OS. A failed
/// job that cannot be mapped is returned as a line: not measured, never dropped.
pub fn failures_of(plan: &crate::plan_since::SincePlan) -> (Vec<Failure>, Vec<String>) {
    let (mut out, mut unmapped) = (Vec::new(), Vec::new());
    for r in &plan.reruns {
        let key = r.key.as_deref().unwrap_or("");
        if key == "plan" {
            continue;
        }
        let project = if key == "app" {
            r.leg.app.as_ref().map(|a| format!("app:{a}"))
        } else {
            crate::run_scope::lookup_entry(&plan.expected, &r.name)
                .and_then(|e| e.primary_project())
                .map(str::to_string)
        };
        match (
            project,
            r.leg
                .os
                .clone()
                .or_else(|| (key != "app" && key != "crate" && key != "paddock-dev").then(|| LINUX.to_string())),
        ) {
            (Some(project), Some(os)) => out.push(Failure {
                project,
                os,
                target: WHOLE_JOB.to_string(),
            }),
            _ => unmapped.push(format!("job {:?} (key {key:?}) names no project or OS", r.name)),
        }
    }
    out.sort();
    out.dedup();
    (out, unmapped)
}

/// A failures file: `[{"project": "ui", "os": "ubuntu-latest", "target": "*"}]` (the target may be left out for the whole job).
pub fn read_failures(text: &str) -> Result<Vec<Failure>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    v.as_array()
        .ok_or("not a list")?
        .iter()
        .map(|f| {
            let s = |k: &str| f[k].as_str().map(str::to_string);
            Ok(Failure {
                project: s("project").ok_or("a failure has no project")?,
                os: s("os").ok_or("a failure has no os")?,
                target: s("target").unwrap_or_else(|| WHOLE_JOB.to_string()),
            })
        })
        .collect()
}

/// What a nightly's read that the server refused for its scope sees (nightly 10023: `PLAN_TOKEN` was `BUILD_INPUTS_TOKEN`, which holds
/// `read:package` only, so the runs API answered 403 `required=[read:repository]` and the step ended in a bare curl exit 22). Nothing was
/// read, so nothing is measured: the exit is [`paddock_cli::Exit::NotMeasured`] in either mode (ER-33), with the cause and the next step
/// (ER-27). `None` for every other error, which stays a crash of the check. The status is read through the one reader of curl's text.
pub fn scope_not_measured(error: &str) -> Option<(Value, String, crate::locks_guard::Seen)> {
    if crate::wait::http_status(error) != Some(403) {
        return None;
    }
    let text =
        "::error::escape: not measured: token lacks read:repository, so the Actions runs could not be read (the server answered 403). \
                Next step: give the step PLAN_TOKEN: ${{ github.token }} (the workflow's own token, as ci.yml's run-reading steps do), \
                not a token that holds only read:package"
            .to_string();
    Some(nothing_measured(text))
}

/// The answer of a monitor that could read nothing to measure against: exit 6 in either mode.
fn nothing_measured(text: String) -> (Value, String, crate::locks_guard::Seen) {
    let data = serde_json::json!({"commits": [], "escapes": 0, "notMeasured": 1, "unreadable": 0, "clean": false, "runsUsed": 0});
    let seen = crate::locks_guard::Seen {
        nothing_measured: true,
        ..Default::default()
    };
    (data, text, seen)
}

/// What [`previous_green`] answers when none of the last 50 scheduled runs of the nightly is green (nightly 10038: the monitor ended in exit 7).
pub const NO_GREEN_NIGHTLY: &str = "no earlier green nightly run was found in the last 50 scheduled runs; pass --since <commit>";

/// A night with no green nightly in the last 50 has no span to measure: `not measured: no green nightly yet`, exit 6 in either mode
/// (ER-33), with the next step (ER-27). `None` for every other error, which stays a crash of the check.
pub fn no_green_not_measured(error: &str) -> Option<(Value, String, crate::locks_guard::Seen)> {
    (error == NO_GREEN_NIGHTLY).then(|| {
        nothing_measured(
            "::error::escape: not measured: no green nightly yet, so there is no span of commits to check (none of the last 50 scheduled runs is green). \
             Next step: get one nightly green (the monitor then measures from it), or pass --since <a commit known to be good> by hand"
                .to_string(),
        )
    })
}

/// The commit of the newest finished, green run of the nightly workflow other than `current` (ADR 0117 §8: the span runs from the last
/// green nightly, across a weekend and a paused night). `Err` says what to pass instead.
pub fn previous_green(http: &mut dyn crate::http::Http, env: &dyn Fn(&str) -> Option<String>, current: u64) -> Result<String, String> {
    let server = crate::ci_server::resolve(None, env)?;
    let repo = env("GITHUB_REPOSITORY").unwrap_or_else(|| crate::ci_server::REPO.into());
    let token = env("PLAN_TOKEN").unwrap_or_default();
    let url = format!(
        "{}/api/v1/repos/{repo}/actions/runs?event=schedule&limit=50",
        server.trim_end_matches('/')
    );
    let body = http
        .get_json(&url, &token)
        .map_err(|e| format!("the nightly runs could not be read ({e}); pass --since <the previous green nightly's commit>"))?;
    pick_green(&body, current).ok_or_else(|| NO_GREEN_NIGHTLY.to_string())
}

/// The head commit of the newest green nightly run in an API answer, apart from the run whose id is `current` (a run id, never a run number: nightly 10242).
pub fn pick_green(body: &Value, current: u64) -> Option<String> {
    body["workflow_runs"]
        .as_array()?
        .iter()
        .filter(|r| r["path"].as_str().is_some_and(|p| p.split('@').next() == Some("nightly.yml")))
        .filter(|r| r["conclusion"] == "success" && r["id"].as_u64() != Some(current))
        .find_map(|r| r["head_sha"].as_str().map(str::to_string))
}

/// What [`nightly_to_judge`] answers when no finished nightly is among the newest runs.
pub const NO_FINISHED_NIGHTLY: &str = "no finished nightly run was found among the newest 50 runs";

/// The nightly the monitor judges (user decision 427): the newest run of `nightly.yml` that has finished with a verdict (`success` or
/// `failure`; a cancelled run measured nothing and a run still going is never judged), as `(run id, head commit)`. The monitor runs as its own
/// workflow after the night's usual end, so what it reads has an end and it cannot see itself. `Err` says why none could be chosen.
pub fn nightly_to_judge(body: &Value) -> Result<(u64, String), String> {
    let nightly: Vec<&Value> = body["workflow_runs"]
        .as_array()
        .ok_or("the runs answer has no workflow_runs")?
        .iter()
        .filter(|r| r["path"].as_str().is_some_and(|p| p.split('@').next() == Some("nightly.yml")))
        .collect();
    let judged = nightly
        .iter()
        .filter(|r| r["status"] == "completed" && matches!(r["conclusion"].as_str(), Some("success" | "failure")))
        .filter_map(|r| Some((r["id"].as_u64()?, r["head_sha"].as_str()?.to_string())))
        .max_by_key(|(id, _)| *id);
    judged.ok_or_else(|| {
        if nightly.iter().any(|r| r["status"] != "completed") {
            format!("{NO_FINISHED_NIGHTLY}: the newest is still running, so it is not judged (run this monitor after the night ends)")
        } else {
            NO_FINISHED_NIGHTLY.to_string()
        }
    })
}

/// `dev plan --escapes --head <sha> --since <sha> (--results <file> | --run <id>) [--bisect-cmd <script>] [--register <run> <date>]`.
/// Returns what the run saw; [`report_of`] turns it into the exit code.
pub fn command(
    root: &Path,
    args: &[String],
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<(Value, String, crate::locks_guard::Seen), String> {
    let mut a = args.iter();
    let (mut head, mut since, mut results, mut run, mut bisect) = (None, None, None, None, None);
    let mut register_at: Option<(u64, String)> = None;
    let mut nightly = false;
    while let Some(k) = a.next() {
        let mut val = || a.next().cloned().ok_or(format!("{k} needs a value"));
        match k.as_str() {
            "--head" => head = Some(val()?),
            "--since" => since = Some(val()?),
            "--results" => results = Some(PathBuf::from(val()?)),
            "--run" => {
                run = Some(
                    val()?
                        .parse::<u64>()
                        .map_err(|_| "--run needs a run id (github.run_id, not the run number)".to_string())?,
                )
            }
            // The newest finished nightly: its run and its commit (user decision 427).
            "--nightly" => nightly = true,
            "--bisect-cmd" => bisect = Some(PathBuf::from(val()?)),
            "--register" => {
                let id = val()?.parse::<u64>().map_err(|_| "--register needs <run> <date>".to_string())?;
                register_at = Some((id, val()?));
            }
            other => return Err(format!("dev plan --escapes: unknown argument {other:?}")),
        }
    }
    if nightly {
        if run.is_some() || head.is_some() {
            return Err("dev plan --escapes: --nightly picks the run and its commit; it takes neither --run nor --head".into());
        }
        let mut http = crate::wait::CurlHttp;
        let server = crate::ci_server::resolve(None, env)?;
        let repo = env("GITHUB_REPOSITORY").unwrap_or_else(|| crate::ci_server::REPO.into());
        let url = format!("{}/api/v1/repos/{repo}/actions/runs?limit=50", server.trim_end_matches('/'));
        let body = crate::http::Http::get_json(&mut http, &url, &env("PLAN_TOKEN").unwrap_or_default())
            .map_err(|e| format!("the nightly runs could not be read ({e})"))?;
        match nightly_to_judge(&body) {
            Ok((id, sha)) => {
                eprintln!("escape monitor: judging nightly run {id} on {sha}");
                run = Some(id);
                head = Some(sha);
            }
            Err(e) if e.starts_with(NO_FINISHED_NIGHTLY) => {
                return Ok(nothing_measured(format!(
                    "::error::escape: not measured: {e}. Next step: look at the nightly's run (it may be stuck); the monitor judges the newest finished one on its next run"
                )));
            }
            Err(e) => return scope_not_measured(&e).ok_or(e),
        }
    }
    let head = head.unwrap_or_else(|| "HEAD".to_string());
    let since = match (since, run) {
        (Some(s), _) => s,
        (None, Some(id)) => {
            let mut http = crate::wait::CurlHttp;
            match previous_green(&mut http, env, id) {
                Ok(s) => s,
                Err(e) => return scope_not_measured(&e).or_else(|| no_green_not_measured(&e)).ok_or(e),
            }
        }
        (None, None) => return Err("--since <the previous green nightly's commit> is needed".into()),
    };
    for c in [&head, &since] {
        if c.starts_with('-') {
            return Err(format!("{c:?} is not a revision"));
        }
    }
    let rev = |r: &str| -> Result<String, String> {
        let mut c = crate::git_env::git();
        c.arg("-C").arg(root).args(["rev-parse", "--verify", &format!("{r}^{{commit}}")]);
        let o = c.output().map_err(|e| format!("git rev-parse: {e}"))?;
        let t = String::from_utf8_lossy(&o.stdout).trim().to_string();
        if o.status.success() && crate::escape::valid_commit(&t) {
            Ok(t)
        } else {
            Err(format!("{r} is not a commit here"))
        }
    };
    let (head, since) = (rev(&head)?, rev(&since)?);
    let (failures, unmapped) = match (&results, run) {
        (Some(p), None) => (
            read_failures(&std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?)?,
            Vec::new(),
        ),
        (None, Some(id)) => match crate::plan_cmd::read_run(root, env, id, false) {
            Ok(run) => failures_of(&run),
            Err(e) => return scope_not_measured(&e).ok_or(e),
        },
        _ => return Err("exactly one of --results <file> and --run <id> is needed".into()),
    };
    let server = crate::ci_server::resolve(None, env)?;
    let repo = env("GITHUB_REPOSITORY").unwrap_or_else(|| crate::ci_server::REPO.into());
    let token = env("PLAN_TOKEN").unwrap_or_default();
    let mut http = crate::wait::CurlHttp;
    let store = ArtifactStore::new(crate::ci_runs::client::Client::new(&mut http, &server, &repo, &token));
    let reached = |c: &str| {
        c == since || {
            let mut cmd = crate::git_env::git();
            cmd.arg("-C").arg(root).args(["merge-base", "--is-ancestor", c, &since]);
            cmd.status().is_ok_and(|s| s.success())
        }
    };
    let commits = crate::escape::chain(&store, &head, &reached);
    let mut runner: Box<dyn crate::escape::Runner> = match &bisect {
        Some(p) => Box::new(crate::escape::CommandRunner { program: p, root }),
        None => Box::new(crate::escape::NoRunner),
    };
    let mut judged = crate::escape::judge(&commits, &store, &failures, runner.as_mut());
    for u in &unmapped {
        judged.outcomes.push(crate::escape::Outcome::NotMeasured(
            Failure {
                project: "?".into(),
                os: "?".into(),
                target: WHOLE_JOB.into(),
            },
            u.clone(),
        ));
    }
    let mut lines = judged.lines();
    lines.push(format!(
        "escape monitor: {} commits judged, {} failures, {} escapes, {} not measured, {} records unreadable, {} bisect runs; {}",
        commits.len(),
        failures.len(),
        judged.escapes().len(),
        judged.not_measured(),
        judged.unreadable.len(),
        judged.runs_used,
        if judged.clean() { "clean" } else { "NOT clean" }
    ));
    let row = register::Row {
        run: register_at.as_ref().map_or(run.unwrap_or(0), |r| r.0),
        date: register_at.as_ref().map_or_else(String::new, |r| r.1.clone()),
        head: head.clone(),
        commits: commits.len() as u64,
        escapes: judged.escapes().len() as u64,
        not_measured: judged.not_measured() as u64,
        unreadable: judged.unreadable.len() as u64,
    };
    if register_at.is_some() {
        register::append(root, &row)?;
        lines.push(format!("recorded run {} in {}", row.run, register::FILE));
    } else {
        lines.push(format!("row for {}:{}", register::FILE, register::row_text(&row)));
    }
    let data = serde_json::json!({"commits": commits, "escapes": judged.escapes().len(), "notMeasured": judged.not_measured(),
        "unreadable": judged.unreadable.len(), "clean": judged.clean(), "runsUsed": judged.runs_used});
    Ok((data, lines.join("\n"), seen_of(&judged, commits.len())))
}

/// What a nightly's judgement saw, for the exit code ([`MODE`]`.exit`, rule 113): `commits` is how many records it
/// had to read. It measured nothing when no record could be read or every failure is unmeasured; an escape is a finding. (Here, not in
/// `escape`: that module is the repo layer and the exit rule lives in the host layer, `locks_guard`.)
pub fn seen_of(judged: &crate::escape::Judged, commits: usize) -> crate::locks_guard::Seen {
    let nothing_read = commits > 0 && judged.unreadable.len() >= commits;
    let nothing_judged = !judged.outcomes.is_empty() && judged.not_measured() == judged.outcomes.len();
    crate::locks_guard::Seen {
        broken: false,
        nothing_measured: nothing_read || nothing_judged,
        part_not_measured: !judged.unreadable.is_empty() || judged.not_measured() > 0,
        findings: !judged.escapes().is_empty(),
    }
}

/// The mode of the escape monitor: report-only until its first green run on the real tree is recorded here by run id (ER-41), in the same
/// change that sets it to [`Mode::Gate`]. Report-only means an escape is a `::warning::` and the exit stays 0; it never means green when the
/// monitor is broken or measured nothing ([`Mode::exit`], rule 113, user decision 288).
pub const MODE: crate::locks_guard::Mode = crate::locks_guard::Mode::ReportOnly;

/// The report of a run of [`command`]: its exit comes from [`MODE`]`.exit`. An error of the command (the nightly's run or a record store could
/// not be read, a bad argument) is a crash of the check: [`paddock_cli::Exit::CheckBroken`], never a pass.
pub fn report_of(done: Result<(Value, String, crate::locks_guard::Seen), String>) -> Result<paddock_cli::Report, paddock_cli::CliError> {
    match done {
        Ok((data, text, seen)) => {
            let text = if MODE == crate::locks_guard::Mode::ReportOnly {
                text.replace("::error::escape:", "::warning::escape:")
            } else {
                text
            };
            Ok(paddock_cli::Report::new(data, text).with_exit(MODE.exit(seen)))
        }
        Err(e) => Err(paddock_cli::CliError::new(
            MODE.exit(crate::locks_guard::Seen {
                broken: true,
                ..Default::default()
            }),
            e,
        )),
    }
}
