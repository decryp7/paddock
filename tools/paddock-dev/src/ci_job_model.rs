//! `dev ci job-model check` (ADR 0123 §7): the one check at the source of the CI job layout. It reads ci.yml, the declared `[ci.jobs]`
//! table and the action files, and fails on:
//!
//! - any problem of the job model (`paddock_ci_config::jobs::model`);
//! - a graded job (not optional) whose last step is not `uses: ./.gitea/actions/job-record` with `if: always()` and a `job-name` equal to
//!   the job's `name:` (user decision 172, 2026-11-29: the job's own result record, read back when its report is lost, `ci_runs::job_record`);
//! - a job without `needs: [plan]`, without the `rerun_jobs` gate, or that calls `./dev` before the dev tool is restored (the actions
//!   that restore it are read from the action files, [`paddock_ci_config::jobs::tool_cache_actions`], ER-42);
//! - a `render` that is not injective over the legs the planner emits ([`shapes`]: whole and partitioned Linux, each OS alone, apps
//!   with their end-to-end legs, no legs), or a name that reads a leg key the scope line does not keep (the rerun legs are written from
//!   the line's leg, so such a key would rename the job);
//! - while `plan_gitea::CI_JOBS` exists: a job whose derived projects differ from it (the bridge to ADR 0117 D12).
//!
//! **Report-only (ER-41).** [`BLOCKING`] is `false`: a finding is a `::warning::` and the exit is 0. It becomes `true` after the first
//! green run on the real tree, recorded in [`BLOCKING_RECORD`]; it has no deadline (user decision 526). Two places run it: a step of ci.yml's
//! plan job and the member gate's `job-model` row (`pre_push/gates/job_model.rs`); a test fails when either is removed (ER-33).

use crate::plan_ci::{self, LINUX_PARTITIONS};
use crate::plan_gitea::CI_JOBS;
use crate::run_scope::{LEG_KEYS, PlannedLegs, expected_of};
use clap::{Args, Subcommand};
use paddock_ci_config::jobs::{self, Declared, JobModel};
use paddock_cli::{CliError, Exit, Report};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Whether a finding fails the command. Report-only until the first green run on the real tree is recorded in [`BLOCKING_RECORD`].
pub const BLOCKING: bool = false;

/// Where the first green run that makes the check blocking is recorded: empty while it is report-only (set the constant above and this
/// to the run id and date together; ER-41).
pub const BLOCKING_RECORD: &str = "";

/// The workflow and the inputs file the check reads.
const WORKFLOW: &str = ".gitea/workflows/ci.yml";
const ACTIONS_DIR: &str = ".gitea/actions";

/// Arguments of `dev ci job-model`.
#[derive(Args, Debug)]
pub struct JobModelArgs {
    /// The command to run.
    #[command(subcommand)]
    pub command: JobModelCommand,
}

/// The commands of `dev ci job-model`.
#[derive(Subcommand, Debug)]
pub enum JobModelCommand {
    /// Check ci.yml's job model: it builds, every job keeps the conventions, `render` is injective over the legs the planner emits.
    /// Report-only (`::warning::` lines, exit 0) until the first green run on the real tree is recorded; then a finding exits 5.
    Check(CheckArgs),
}

/// Arguments of `dev ci job-model check`.
#[derive(Args, Debug)]
pub struct CheckArgs {
    /// The repository root (default: this checkout's root).
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Fail on a finding whatever [`BLOCKING`] says (the positive control and a local strict run).
    #[arg(long)]
    pub strict: bool,
}

/// Which part of the check a finding comes from: a typed marker, so a test counts or ignores a kind of finding without reading its message
/// (ER-42). Not part of the report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// `ci.yml` or an input file cannot be read or does not model: the check could not look.
    Unreadable,
    /// A job's conventions: its need, its `rerun_jobs` gate, the restore of the dev tool.
    Conventions,
    /// The result record of the jobs and the `job-record` action.
    Record,
    /// The artifact uploads of ci.yml: a diagnostic record is bounded and never fatal, a result stays fatal.
    Upload,
    /// The rendered job names.
    Names,
    /// The bridge to `plan_gitea::CI_JOBS`, while that table exists.
    Bridge,
}

/// One thing the check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// Which part of the check found it.
    pub part: Part,
    /// The job, when the finding belongs to one.
    pub job: Option<String>,
    /// What is wrong and what to do.
    pub message: String,
}

fn finding(part: Part, job: Option<&str>, message: impl Into<String>) -> Finding {
    Finding {
        part,
        job: job.map(str::to_string),
        message: message.into(),
    }
}

/// A set of planned legs: a name for the report and the three matrices ci.yml reads from the plan job.
pub struct Shape {
    /// What the planner is doing in this shape.
    pub name: &'static str,
    /// `crate_legs`.
    pub crate_legs: Vec<Value>,
    /// `paddock_dev_legs`.
    pub paddock_dev_legs: Vec<Value>,
    /// `apps`.
    pub apps: Vec<Value>,
    /// `bundle_legs`.
    pub bundles: Vec<Value>,
}

fn packages() -> Vec<String> {
    ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

fn app_leg(app: &str, os: &str, e2e_leg: &str) -> Value {
    json!({ "app": app, "os": os, "e2e_leg": e2e_leg })
}

/// A leg of the installer job (`plan_ci::bundle_legs`): the keys the job's name and the rerun read are `app` and `os`.
fn bundle_leg(app: &str, os: &str) -> Value {
    json!({ "app": app, "os": os, "bundles": "x", "sidecars": "" })
}

/// The legs the planner can emit, made by the planner's own functions where it has them ([`plan_ci::workspace_legs`],
/// [`plan_ci::partition_linux_legs`]); the app legs have the keys `plan_ci::matrix` gives a leg (`app`, `os`, `e2e_leg`), with its e2e
/// shards and the WebKit leg.
pub fn shapes() -> Vec<Shape> {
    let all = plan_ci::os_legs();
    let whole = || plan_ci::workspace_legs(&all, None, "", None);
    let partitioned = || plan_ci::partition_linux_legs(whole(), &packages(), LINUX_PARTITIONS);
    let apps_full = || {
        vec![
            app_leg("x", "ubuntu-latest", ""),
            app_leg("x", "macos-latest", ""),
            app_leg("x", "ubuntu-latest", "e2e-1"),
            app_leg("x", "ubuntu-latest", "e2e-2"),
            app_leg("x", "ubuntu-latest", "e2e-webkit"),
            app_leg("z", "ubuntu-latest", ""),
        ]
    };
    let mut out = vec![
        Shape {
            name: "whole Linux legs and the other two OS",
            crate_legs: whole(),
            paddock_dev_legs: whole(),
            apps: apps_full(),
            bundles: vec![
                bundle_leg("x", "ubuntu-latest"),
                bundle_leg("x", "windows-latest"),
                bundle_leg("z", "macos-latest"),
            ],
        },
        Shape {
            name: "Linux split into partitions",
            crate_legs: partitioned(),
            paddock_dev_legs: partitioned(),
            apps: apps_full(),
            bundles: vec![bundle_leg("x", "ubuntu-latest")],
        },
        Shape {
            name: "no planned leg",
            crate_legs: Vec::new(),
            paddock_dev_legs: Vec::new(),
            apps: Vec::new(),
            bundles: Vec::new(),
        },
    ];
    for os in plan_ci::OS_LEGS {
        let one = || plan_ci::workspace_legs(&[os.to_string()], None, "", None);
        out.push(Shape {
            name: match os {
                "ubuntu-latest" => "the Linux leg alone",
                "windows-latest" => "the Windows leg alone",
                _ => "the macOS leg alone",
            },
            crate_legs: one(),
            paddock_dev_legs: one(),
            apps: vec![app_leg("x", os, "")],
            bundles: vec![bundle_leg("x", os)],
        });
    }
    out
}

/// The plan outputs of a run that wants everything: every project, WebKit and the apps.
fn all_outputs() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = jobs::PROJECT_OUTPUTS
        .iter()
        .map(|(output, _, _)| (output.to_string(), "true".to_string()))
        .collect();
    for o in ["webkit", "any_app", "apps", "any_bundle"] {
        out.push((o.to_string(), "true".to_string()));
    }
    out
}

/// A job's conventions: the plan is its need, `rerun_jobs` its gate, the dev tool restored before its first `./dev`.
fn conventions(model: &JobModel, out: &mut Vec<Finding>) {
    for job in &model.jobs {
        // The plan job is graded too: it carries the record step like every job that is not optional.
        if !job.optional {
            result_record(job, out);
        }
        if job.id == "plan" {
            continue;
        }
        // An optional job starts with the plan job and reads none of its outputs (ADR 0126): it needs neither the
        // plan nor its `rerun_jobs` gate; the restore of the dev tool below still holds.
        if !job.optional && job.needs != ["plan"] {
            out.push(finding(
                Part::Conventions,
                Some(&job.id),
                format!(
                    "job {} must `needs: [plan]` (it needs {:?}): the plan's outputs and `rerun_jobs` come from it",
                    job.id, job.needs
                ),
            ));
        }
        if !job.optional && !job.asks_rerun_jobs {
            out.push(finding(Part::Conventions,
                Some(&job.id),
                format!(
                    "job {}'s `if:` must run it when `rerun_jobs` names it and not when `rerun_jobs` names only another job: a failed-only round would run it whole or never (copy the `contains(fromJSON(needs.plan.outputs.rerun_jobs ...), '{}')` clause of a sibling job)",
                    job.id, job.id
                ),
            ));
        }
        if !job.tool_cache_before_first_dev {
            out.push(finding(Part::Conventions,
                Some(&job.id),
                format!(
                    "job {} runs `./dev` before the dev tool is restored: put `uses: ./.gitea/actions/dev-tool-cache` (or an action that starts with it) before its first `./dev` step",
                    job.id
                ),
            ));
        }
    }
}

/// A graded job ends with the result record: the last step, always, naming the job as the job names itself (the reader looks the artifact
/// up by the name the server gives the job).
fn result_record(job: &jobs::Job, out: &mut Vec<Finding>) {
    let id = &job.id;
    match &job.result_record {
        None => out.push(finding(Part::Record,
            Some(id),
            format!("job {id} must end with `uses: ./.gitea/actions/job-record` (`if: always()`, `job-name` = its `name:`): without its result record a lost report cannot be proven (user decision 172)"),
        )),
        Some(r) => {
            if !r.always {
                out.push(finding(Part::Record,Some(id), format!("job {id}'s result record step must run `if: always()`: a failed job writes it too")));
            }
            if r.job_name.as_deref() != Some(job.name.as_str()) {
                out.push(finding(Part::Record,
                    Some(id),
                    format!(
                        "job {id}'s result record `job-name` is {:?} but its `name:` is {:?}: the reader looks the record up by the job's name, so they must be equal",
                        r.job_name.as_deref().unwrap_or(""),
                        job.name
                    ),
                ));
            }
        }
    }
}

/// The rendered names over every shape (injective), and the leg keys the names read.
fn names(model: &JobModel, out: &mut Vec<Finding>) {
    for shape in shapes() {
        let planned = PlannedLegs {
            crate_legs: &shape.crate_legs,
            paddock_dev_legs: &shape.paddock_dev_legs,
            apps: &shape.apps,
            bundles: &shape.bundles,
        };
        if let Err(e) = expected_of(model, &all_outputs(), &planned) {
            out.push(finding(
                Part::Names,
                None,
                format!("render is not injective or a name cannot be listed (legs: {}): {e}", shape.name),
            ));
        }
    }
    // A name that reads a leg key the scope line does not keep renames a rerun leg (the rerun legs are written from the line's leg).
    for job in &model.jobs {
        for key in matrix_keys(&job.name) {
            if !LEG_KEYS.contains(&key.as_str()) {
                out.push(finding(Part::Names,
                    Some(&job.id),
                    format!("the name of job {} reads matrix.{key}, which the scope line does not keep (run_scope::LEG_KEYS): a rerun leg would rename the job; add the key there", job.id),
                ));
            }
        }
    }
}

/// The `matrix.<key>` names a `name:` template reads.
fn matrix_keys(template: &str) -> Vec<String> {
    template
        .split("matrix.")
        .skip(1)
        .map(|rest| {
            rest.chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect::<String>()
        })
        .filter(|k| !k.is_empty())
        .collect()
}

/// The findings of a workflow text, the inputs file text and the action files by folder name. Pure: nothing is read here.
pub fn findings(workflow: &str, inputs: &str, actions: &BTreeMap<String, String>) -> Vec<Finding> {
    let mut out = Vec::new();
    let tool_cache_actions = match jobs::tool_cache_actions(actions) {
        Ok(t) => t,
        Err(e) => return vec![finding(Part::Unreadable, None, format!("the action files cannot be read: {e}"))],
    };
    let projects = match crate::repo_inputs::ci_jobs(inputs) {
        Ok(p) => p,
        Err(e) => return vec![finding(Part::Unreadable, None, e)],
    };
    let model = match jobs::model(
        workflow,
        &Declared {
            projects,
            tool_cache_actions,
        },
    ) {
        Ok(m) => m,
        Err(problems) => {
            return problems
                .iter()
                .map(|p| {
                    finding(
                        Part::Unreadable,
                        p.job.as_deref(),
                        format!("ci.yml does not model (line {}): {}", p.line, p.message),
                    )
                })
                .collect();
        }
    };
    conventions(&model, &mut out);
    record_action(actions, &mut out);
    uploads(workflow, &mut out);
    names(&model, &mut out);
    bridge(&model, &mut out);
    out
}

/// The result record never fails a job and never costs minutes (user decision 172: "it never fails the job"; the 2026-11-30 incident,
/// runs 9529 and 9530: a dead artifact service failed five jobs after every real step had passed, 5 tries and about 2 minutes each): every
/// step of the `job-record` action that calls another action (the upload) is `continue-on-error: true` and has a `timeout-minutes`. The
/// runner honours both on a composite action's steps (the same step executor as a workflow's: nektos/act `pkg/runner/step.go`, the
/// `isContinueOnError` branch and `evaluateStepTimeout`).
fn record_action(actions: &BTreeMap<String, String>, out: &mut Vec<Finding>) {
    let Some(text) = actions.get("job-record") else {
        out.push(finding(
            Part::Record,
            None,
            "the `job-record` action file (.gitea/actions/job-record/action.yml) is missing: the result record cannot be checked",
        ));
        return;
    };
    let doc = match paddock_ci_config::yaml::parse(text) {
        Ok(d) => d,
        Err(e) => {
            return out.push(finding(
                Part::Record,
                None,
                format!("the `job-record` action file cannot be read: {e}"),
            ));
        }
    };
    let steps = doc.get("runs").and_then(|r| r.get("steps")).map(|s| s.items()).unwrap_or_default();
    for step in steps.iter().filter(|s| s.get_text("uses").is_some()) {
        let uses = step.get_text("uses").unwrap_or_default();
        if step.get_text("continue-on-error") != Some("true") {
            out.push(finding(
                Part::Record,
                None,
                format!("the `job-record` action's step `uses: {uses}` must be `continue-on-error: true`: the record never fails the job"),
            ));
        }
        if step.get_text("timeout-minutes").is_none() {
            out.push(finding(Part::Record,None, format!("the `job-record` action's step `uses: {uses}` must have a `timeout-minutes`: a dead artifact service must cost seconds, not minutes")));
        }
    }
    results_upload(steps, out);
}

/// Every test step's results reach the artifact (user decision 398): the `job-record` action, the last step of every graded job, writes the
/// job's test results (`./dev ci test-results write`) and uploads the file it names as `test-results-<job>-a<attempt>`, for the days
/// [`results::RETENTION_DAYS`](crate::ci_runs::results::RETENTION_DAYS) says. The job-record check above already makes every graded job
/// end with this action, so a test step in any job is covered by it.
fn results_upload(steps: &[paddock_ci_config::yaml::Node], out: &mut Vec<Finding>) {
    let writes = steps
        .iter()
        .any(|s| s.get_text("id") == Some("results") && s.get_text("run").is_some_and(|r| r.contains("ci test-results write")));
    if !writes {
        out.push(finding(
            Part::Record,
            None,
            "the `job-record` action has no step `id: results` that runs `./dev ci test-results write`: the job's test results would not be written (user decision 398)",
        ));
    }
    let upload = steps.iter().find(|s| {
        s.get("with")
            .and_then(|w| w.get_text("name"))
            .is_some_and(|n| n.contains("steps.results.outputs.name"))
    });
    match upload {
        None => out.push(finding(
            Part::Record,
            None,
            "the `job-record` action has no upload step named `${{ steps.results.outputs.name }}`: the test results would not reach the artifact (user decision 398)",
        )),
        Some(u) => {
            let days = u.get("with").and_then(|w| w.get_text("retention-days")).and_then(|d| d.parse::<u32>().ok());
            if days != Some(crate::ci_runs::results::RETENTION_DAYS) {
                out.push(finding(
                    Part::Record,
                    None,
                    format!(
                        "the test results upload keeps {days:?} days; ci_runs::results::RETENTION_DAYS says {}: change both",
                        crate::ci_runs::results::RETENTION_DAYS
                    ),
                ));
            }
        }
    }
}

/// The v4 fork every artifact upload of ci.yml goes through.
const UPLOAD_ACTION: &str = "ChristopherHX/gitea-upload-artifact@";

/// What an upload of ci.yml carries (user decision 362, 2026-12-10; nightly runs 9772, 9851 and 9945: five lost attempts of `plan-record`
/// ended its step in exit 1 and skipped every job after the plan). A **diagnostic** record helps to read a run and decides nothing: its step is
/// `continue-on-error: true`, has a `timeout-minutes` and is followed by a step that says `record not uploaded`. A **result** (what a test
/// run or a release produced, which a person or a later job reads as the answer) stays fatal: it has no `continue-on-error`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadKind {
    /// The plan's selection record, the coverage file, the Windows Chrome logs, the plan job's ./dev handed to the Linux installer legs.
    Diagnostic,
    /// The browser tests' failure reports.
    Result,
}

/// The kind of the artifact named `name` (a template with `${{ }}` parts keeps its literal start or middle); `None` for one not declared here:
/// a new upload is classified when it is added, never by default (ER-52: an unresolved case fails closed).
pub fn upload_kind(name: &str) -> Option<UploadKind> {
    let diagnostic = ["plan-record", "crates-lcov", "chrome-logs-", "dev-tool-linux"];
    let result = ["e2e-webkit-results"];
    if diagnostic.iter().any(|d| name.starts_with(d)) {
        Some(UploadKind::Diagnostic)
    } else if result.contains(&name) || name.contains("-results-") {
        Some(UploadKind::Result)
    } else {
        None
    }
}

/// Every upload step of `workflow` is declared ([`upload_kind`]) and keeps its kind's conventions (ER-42: read through the YAML reader).
fn uploads(workflow: &str, out: &mut Vec<Finding>) {
    let Ok(doc) = paddock_ci_config::yaml::parse(workflow) else {
        return;
    };
    let Some(jobs) = doc.get("jobs") else { return };
    for (job, node) in jobs.entries() {
        let steps = node.get("steps").map(|s| s.items()).unwrap_or_default();
        for (i, step) in steps.iter().enumerate() {
            if !step.get_text("uses").is_some_and(|u| u.starts_with(UPLOAD_ACTION)) {
                continue;
            }
            let name = step.get("with").and_then(|w| w.get_text("name")).unwrap_or_default();
            let at = |what: String| finding(Part::Upload, Some(job), format!("the upload of `{name}`: {what}"));
            match upload_kind(name) {
                None => out.push(at("is not declared as a diagnostic record or a result in `ci_job_model::upload_kind`: say which, so its failure is judged the right way".into())),
                Some(UploadKind::Result) => {
                    if step.get_text("continue-on-error") == Some("true") {
                        out.push(at("carries a test result and must stay fatal: remove `continue-on-error`".into()));
                    }
                }
                Some(UploadKind::Diagnostic) => {
                    if step.get_text("continue-on-error") != Some("true") {
                        out.push(at("is a diagnostic record and must be `continue-on-error: true`: a lost record never fails the job".into()));
                    }
                    if step.get_text("timeout-minutes").is_none() {
                        out.push(at("is a diagnostic record and must have a `timeout-minutes`: a dead artifact service must cost seconds, not minutes".into()));
                    }
                    let says = |id: &str| {
                        steps[i + 1..].iter().any(|n| {
                            n.get_text("if").is_some_and(|c| c.contains(&format!("steps.{id}.outcome")) && c.contains("failure"))
                                && n.get_text("run").is_some_and(|r| r.contains("not uploaded"))
                        })
                    };
                    match step.get_text("id") {
                        Some(id) if says(id) => {}
                        _ => out.push(at("is a diagnostic record and needs an `id` and a later step `if: steps.<id>.outcome == 'failure'` whose `run` says `record not uploaded`".into())),
                    }
                }
            }
        }
    }
}

/// While `CI_JOBS` exists: the model's projects of every job equal it.
fn bridge(model: &JobModel, out: &mut Vec<Finding>) {
    let table: BTreeSet<&str> = CI_JOBS.iter().map(|(j, _)| *j).collect();
    let modelled: BTreeSet<&str> = model.jobs.iter().map(|j| j.id.as_str()).collect();
    for j in modelled.difference(&table) {
        out.push(finding(
            Part::Bridge,
            Some(j),
            format!("job {j} is in ci.yml but not in plan_gitea::CI_JOBS (until ADR 0117 D12 both name the jobs)"),
        ));
    }
    for j in table.difference(&modelled) {
        out.push(finding(
            Part::Bridge,
            Some(j),
            format!("plan_gitea::CI_JOBS names job {j}, which ci.yml does not have"),
        ));
    }
    for (job, want) in CI_JOBS {
        let Some(m) = model.job(job) else { continue };
        let want: BTreeSet<String> = want.iter().map(|p| p.to_string()).collect();
        if m.projects != want {
            out.push(finding(Part::Bridge,
                Some(job),
                format!("job {job} runs for {:?} by ci.yml's conditions and [ci.jobs], and for {want:?} by plan_gitea::CI_JOBS: make them equal", m.projects),
            ));
        }
    }
}

/// The action files of a checkout: folder name to `action.yml` text. A folder without one is left out.
fn read_actions(root: &Path) -> Result<BTreeMap<String, String>, String> {
    let dir = root.join(ACTIONS_DIR);
    let mut out = BTreeMap::new();
    for entry in std::fs::read_dir(&dir).map_err(|e| format!("{ACTIONS_DIR} cannot be read: {e}"))? {
        let entry = entry.map_err(|e| format!("{ACTIONS_DIR}: {e}"))?;
        let file = entry.path().join("action.yml");
        if file.is_file() {
            let text = std::fs::read_to_string(&file).map_err(|e| format!("{} cannot be read: {e}", file.display()))?;
            out.insert(entry.file_name().to_string_lossy().into_owned(), text.replace("\r\n", "\n"));
        }
    }
    Ok(out)
}

/// The findings of the repository at `root`; `Err` when a file cannot be read (a check that cannot see its input is not a pass, ER-33).
pub fn findings_at(root: &Path) -> Result<Vec<Finding>, String> {
    let read = |rel: &str| {
        std::fs::read_to_string(root.join(rel))
            .map(|t| t.replace("\r\n", "\n"))
            .map_err(|e| format!("{rel} cannot be read: {e}"))
    };
    Ok(findings(&read(WORKFLOW)?, &read(crate::repo_inputs::FILE)?, &read_actions(root)?))
}

/// `dev ci job-model check`.
pub fn command(a: &JobModelArgs) -> Result<Report, CliError> {
    let JobModelCommand::Check(c) = &a.command;
    let root = match &c.root {
        Some(r) => r.clone(),
        None => {
            let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("current folder: {e}")))?;
            crate::worktree::git::git_at(&cwd)
                .text(&["rev-parse", "--show-toplevel"])
                .map(|t| PathBuf::from(t.trim()))
                .map_err(|e| CliError::failure(format!("job-model check: {e}")))?
        }
    };
    let found = findings_at(&root).map_err(|why| {
        CliError::new(
            Exit::NotMeasured,
            format!("::error::job-model check NOT MEASURED: {why}. Next step: run it in a full checkout (`./dev worktree add` makes one)."),
        )
    })?;
    let blocking = BLOCKING || c.strict;
    let level = if blocking { "error" } else { "warning" };
    let text: String = found
        .iter()
        .map(|f| {
            format!(
                "::{level}::job-model check: {} Next step: fix ci.yml, docs/repo-graph.toml [ci.jobs] or the planner (ADR 0123 §7).\n",
                f.message
            )
        })
        .collect();
    let data = json!({
        "findings": found.iter().map(|f| json!({"job": f.job, "message": f.message})).collect::<Vec<_>>(),
        "blocking": blocking,
    });
    let text = if found.is_empty() {
        "job-model check: ci.yml models, every job keeps the conventions and every name is unique over the planner's legs\n".to_string()
    } else if blocking {
        text
    } else {
        format!(
            "{text}job-model check: report-only until its first green run is recorded; {} finding(s)\n",
            found.len()
        )
    };
    let report = Report::new(data, text);
    Ok(if blocking && !found.is_empty() {
        report.with_exit(Exit::Findings)
    } else {
        report
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const INPUTS: &str = "version = 1\n[[project]]\nid = \"ui\"\n[[project]]\nid = \"crates\"\n[ci.jobs]\nplan = [\"everything\"]\n";
    const RESTORE: &str = "runs:\n  using: composite\n  steps:\n    - run: echo restore\n";

    /// The result-record action in the shape of the real one: its upload step is non-fatal and bounded.
    const RECORD: &str = "runs:\n  using: composite\n  steps:\n    - id: write\n      run: echo write\n    - id: upload\n      uses: ChristopherHX/gitea-upload-artifact@abc\n      continue-on-error: true\n      timeout-minutes: 1\n    - id: results\n      run: ./dev ci test-results write --dir x\n    - id: upload-results\n      uses: ChristopherHX/gitea-upload-artifact@abc\n      continue-on-error: true\n      timeout-minutes: 1\n      with:\n        name: ${{ steps.results.outputs.name }}\n        retention-days: 14\n    - if: steps.upload.outcome == 'failure'\n      run: echo warn\n";

    fn actions() -> BTreeMap<String, String> {
        BTreeMap::from([
            ("dev-tool-cache".to_string(), RESTORE.to_string()),
            ("job-record".to_string(), RECORD.to_string()),
        ])
    }

    /// A workflow in the shape of ci.yml: a plan job, a `ui` job and a `crate` job over the planner's legs.
    fn workflow(crate_name: &str, ui_extra: &str, crate_extra: &str) -> String {
        let record = |name: &str| {
            format!("      - uses: ./.gitea/actions/job-record\n        if: always()\n        with:\n          job-name: {name}\n")
        };
        let (plan_record, ui_record, crate_record) = (record("plan"), record("ui"), record(crate_name));
        format!(
            "name: ci\njobs:\n  plan:\n    runs-on: ubuntu-latest\n    steps:\n      - run: ./dev plan --ci\n{plan_record}  ui:\n    needs: [plan]\n    if: ${{{{ needs.plan.outputs.ui == 'true' && contains(fromJSON(needs.plan.outputs.rerun_jobs || '[\"ui\"]'), 'ui') }}}}\n{ui_extra}    runs-on: ubuntu-latest\n    steps:\n      - uses: ./.gitea/actions/dev-tool-cache\n      - run: ./dev ci run ui tests\n{ui_record}  crate:\n    needs: [plan]\n    if: ${{{{ needs.plan.outputs.crates == 'true' && contains(fromJSON(needs.plan.outputs.rerun_jobs || '[\"crate\"]'), 'crate') }}}}\n    name: {crate_name}\n{crate_extra}    strategy:\n      matrix:\n        include: ${{{{ fromJSON(needs.plan.outputs.crate_legs) }}}}\n    runs-on: ${{{{ matrix.os }}}}\n    steps:\n      - uses: ./.gitea/actions/dev-tool-cache\n      - run: ./dev ci run crates tests\n{crate_record}"
        )
    }

    fn good() -> String {
        workflow("crate (${{ matrix.os }}${{ matrix.part_label }})", "", "")
    }

    fn run(workflow: &str, inputs: &str) -> Vec<Finding> {
        // the bridge compares with the real CI_JOBS, which names more jobs than the toy workflow: leave it out of these tests' reading
        findings(workflow, inputs, &actions())
            .into_iter()
            .filter(|f| f.part != Part::Bridge)
            .collect()
    }

    /// A workflow of one job whose steps are `steps`.
    fn one_job(steps: &str) -> String {
        format!("name: ci\njobs:\n  plan:\n    steps:\n{steps}")
    }

    const GOOD_RECORD: &str = "      - id: save\n        continue-on-error: true\n        timeout-minutes: 2\n        uses: ChristopherHX/gitea-upload-artifact@abc\n        with:\n          name: plan-record\n      - if: steps.save.outcome == 'failure'\n        run: echo \"::warning::record not uploaded\"\n";

    fn upload_findings(workflow: &str) -> Vec<Finding> {
        let mut out = Vec::new();
        uploads(workflow, &mut out);
        out
    }

    /// User decision 362: nightly 9945's `plan-record` upload failed five times and ended its step in exit 1, which skipped ci.yml's every job.
    #[test]
    fn a_diagnostic_upload_that_is_fatal_or_unbounded_or_silent_is_a_finding() {
        assert_eq!(upload_findings(&one_job(GOOD_RECORD)), Vec::<Finding>::new());
        for (broken, why) in [
            (GOOD_RECORD.replace("        continue-on-error: true\n", ""), "continue-on-error"),
            (GOOD_RECORD.replace("        timeout-minutes: 2\n", ""), "timeout-minutes"),
            (GOOD_RECORD.replace("record not uploaded", "done"), "record not uploaded"),
            (
                GOOD_RECORD.replace("steps.save.outcome", "steps.other.outcome"),
                "record not uploaded",
            ),
        ] {
            let found = upload_findings(&one_job(&broken));
            assert!(
                found.len() == 1 && found[0].part == Part::Upload && found[0].message.contains(why),
                "{why}: {found:?}"
            );
        }
    }

    /// A result stays fatal and an upload nobody declared fails closed (ER-52, ER-33).
    #[test]
    fn a_result_upload_stays_fatal_and_an_undeclared_upload_is_a_finding() {
        let result = "      - uses: ChristopherHX/gitea-upload-artifact@abc\n        with:\n          name: e2e-webkit-results\n";
        assert_eq!(upload_findings(&one_job(result)), Vec::<Finding>::new());
        let loosened = result.replace("        with:", "        continue-on-error: true\n        with:");
        assert!(upload_findings(&one_job(&loosened))[0].message.contains("must stay fatal"));
        let unknown = result.replace("e2e-webkit-results", "something-new");
        assert!(upload_findings(&one_job(&unknown))[0].message.contains("not declared"));
        // Positive control: a step that is not an upload is not looked at.
        assert!(upload_findings(&one_job("      - run: echo hi\n")).is_empty());
    }

    #[test]
    fn a_workflow_that_keeps_every_convention_has_no_finding() {
        assert_eq!(run(&good(), INPUTS), Vec::<Finding>::new());
    }

    /// Positive control (ER-33): a name template without the partition label renders the three Linux partitions alike.
    #[test]
    fn a_name_template_without_part_label_is_not_injective_over_the_partitions() {
        let found = run(&workflow("crate (${{ matrix.os }})", "", ""), INPUTS);
        assert!(
            found
                .iter()
                .any(|f| f.message.contains("twice") && f.message.contains("partitions")),
            "{found:?}"
        );
    }

    /// Positive controls (user decision 172): a graded job must end with its result record, always, naming itself.
    #[test]
    fn a_graded_job_without_its_result_record_is_found() {
        let rec = "      - uses: ./.gitea/actions/job-record\n        if: always()\n        with:\n          job-name: ui\n";
        assert!(good().contains(rec));
        // none at all
        let found = run(&good().replacen(rec, "", 1), INPUTS);
        assert!(
            found
                .iter()
                .any(|f| f.job.as_deref() == Some("ui") && f.message.contains("job-record")),
            "{found:?}"
        );
        // not the last step
        let found = run(&good().replacen(rec, &format!("{rec}      - run: echo after\n"), 1), INPUTS);
        assert!(
            found
                .iter()
                .any(|f| f.job.as_deref() == Some("ui") && f.message.contains("job-record")),
            "{found:?}"
        );
        // not always
        let found = run(&good().replacen(rec, &rec.replace("        if: always()\n", ""), 1), INPUTS);
        assert!(
            found
                .iter()
                .any(|f| f.job.as_deref() == Some("ui") && f.message.contains("always()")),
            "{found:?}"
        );
        // another job's name: the reader would look the record up under a name the server never gave
        let found = run(&good().replacen(rec, &rec.replace("job-name: ui", "job-name: other"), 1), INPUTS);
        assert!(
            found
                .iter()
                .any(|f| f.job.as_deref() == Some("ui") && f.message.contains("must be equal")),
            "{found:?}"
        );
        // the matrix name written in the job and in the record must be the same text
        let found = run(
            &workflow("crate (${{ matrix.os }}${{ matrix.part_label }})", "", "").replace(
                "job-name: crate (${{ matrix.os }}${{ matrix.part_label }})",
                "job-name: crate (${{ matrix.os }})",
            ),
            INPUTS,
        );
        assert!(
            found
                .iter()
                .any(|f| f.job.as_deref() == Some("crate") && f.message.contains("must be equal")),
            "{found:?}"
        );
        // the plan job is graded too
        let found = run(
            &good().replacen(
                "      - uses: ./.gitea/actions/job-record\n        if: always()\n        with:\n          job-name: plan\n",
                "",
                1,
            ),
            INPUTS,
        );
        assert!(
            found
                .iter()
                .any(|f| f.job.as_deref() == Some("plan") && f.message.contains("job-record")),
            "{found:?}"
        );
    }

    /// Positive controls (the 2026-11-30 incident, runs 9529 and 9530): the result record never fails a job and never costs minutes, so
    /// every step of the action that calls another action is `continue-on-error: true` with a `timeout-minutes`.
    #[test]
    fn a_result_record_step_that_can_fail_or_hang_the_job_is_found() {
        let with = |action: &str| {
            let mut files = actions();
            files.insert("job-record".into(), action.into());
            findings(&good(), INPUTS, &files)
                .into_iter()
                .filter(|f| f.part != Part::Bridge)
                .collect::<Vec<Finding>>()
        };
        assert_eq!(with(RECORD), Vec::<Finding>::new());
        let found = with(&RECORD.replace("      continue-on-error: true\n", ""));
        assert!(found.iter().any(|f| f.message.contains("continue-on-error")), "{found:?}");
        let found = with(&RECORD.replace("      timeout-minutes: 1\n", ""));
        assert!(found.iter().any(|f| f.message.contains("timeout-minutes")), "{found:?}");
        // no action file at all: the check cannot see what it checks, which is a finding, never a pass (ER-33)
        let mut files = actions();
        files.remove("job-record");
        let found = findings(&good(), INPUTS, &files);
        assert!(
            found
                .iter()
                .any(|f| f.message.contains("job-record") && f.message.contains("action file")),
            "{found:?}"
        );
    }

    /// User decision 398: every test step's results reach the artifact, because the `job-record` action every graded job ends with writes
    /// and uploads them. Each part, taken away, is a finding (the positive controls of the check).
    #[test]
    fn a_job_record_action_that_does_not_write_and_upload_the_test_results_is_found() {
        let with = |action: &str| {
            let mut files = actions();
            files.insert("job-record".into(), action.into());
            findings(&good(), INPUTS, &files)
                .into_iter()
                .filter(|f| f.part != Part::Bridge)
                .collect::<Vec<Finding>>()
        };
        let found = with(&RECORD.replace("test-results write", "echo nothing"));
        assert!(found.iter().any(|f| f.message.contains("test-results write")), "{found:?}");
        let found = with(&RECORD.replace("steps.results.outputs.name", "steps.other.outputs.name"));
        assert!(found.iter().any(|f| f.message.contains("no upload step")), "{found:?}");
        let found = with(&RECORD.replace("retention-days: 14", "retention-days: 3"));
        assert!(found.iter().any(|f| f.message.contains("RETENTION_DAYS")), "{found:?}");
    }

    /// An optional job (`continue-on-error: true` on the job) is not graded and needs no record.
    #[test]
    fn an_optional_job_needs_no_result_record() {
        let rec = "      - uses: ./.gitea/actions/job-record\n        if: always()\n        with:\n          job-name: ui\n";
        let wf = good().replacen(rec, "", 1).replacen(
            "  ui:\n    needs: [plan]\n",
            "  ui:\n    continue-on-error: true\n    needs: [plan]\n",
            1,
        );
        let found = run(&wf, INPUTS);
        assert!(!found.iter().any(|f| f.part == Part::Record), "{found:?}");
    }

    /// Positive control: a job without the rerun gate.
    #[test]
    fn a_job_without_the_rerun_gate_is_found() {
        let wf = good().replace(" && contains(fromJSON(needs.plan.outputs.rerun_jobs || '[\"ui\"]'), 'ui')", "");
        let found = run(&wf, INPUTS);
        assert!(
            found
                .iter()
                .any(|f| f.job.as_deref() == Some("ui") && f.message.contains("rerun_jobs")),
            "{found:?}"
        );
    }

    /// Positive control: a job that does not need the plan.
    #[test]
    fn a_job_that_does_not_need_the_plan_is_found() {
        let wf = good().replacen("  ui:\n    needs: [plan]\n", "  ui:\n    needs: []\n", 1);
        let found = run(&wf, INPUTS);
        assert!(
            found
                .iter()
                .any(|f| f.job.as_deref() == Some("ui") && f.message.contains("needs: [plan]")),
            "{found:?}"
        );
    }

    /// Positive control: a `./dev` call before the tool is restored; and the same job passes through an action the files show restores it.
    #[test]
    fn a_dev_call_before_the_tool_cache_is_found_and_an_action_that_restores_it_counts() {
        let late = good().replacen(
            "      - uses: ./.gitea/actions/dev-tool-cache\n      - run: ./dev ci run ui tests\n",
            "      - run: ./dev ci run ui tests\n",
            1,
        );
        let found = run(&late, INPUTS);
        assert!(
            found
                .iter()
                .any(|f| f.job.as_deref() == Some("ui") && f.message.contains("dev-tool-cache")),
            "{found:?}"
        );
        let through = good().replacen(
            "      - uses: ./.gitea/actions/dev-tool-cache\n      - run: ./dev ci run ui tests\n",
            "      - uses: ./.gitea/actions/node-caches\n      - run: ./dev ci run ui tests\n",
            1,
        );
        let mut files = actions();
        files.insert(
            "node-caches".into(),
            "runs:\n  using: composite\n  steps:\n    - uses: ./.gitea/actions/dev-tool-cache\n".into(),
        );
        let found: Vec<Finding> = findings(&through, INPUTS, &files)
            .into_iter()
            .filter(|f| f.part != Part::Bridge)
            .collect();
        assert_eq!(
            found,
            Vec::<Finding>::new(),
            "an action that starts with the restore counts, read from its file"
        );
        // without the action file the same workflow is found: the set is derived from the files, not declared
        let found = run(&through, INPUTS);
        assert!(found.iter().any(|f| f.message.contains("dev-tool-cache")), "{found:?}");
    }

    /// Positive control: a workflow the model cannot build (a job that runs for no project) is a finding, never a pass.
    #[test]
    fn a_workflow_that_does_not_model_is_a_finding() {
        let found = run(&good(), "version = 1\n[ci.jobs]\n");
        assert!(found.iter().any(|f| f.message.contains("does not model")), "{found:?}");
    }

    /// A leg the scope line records must render the name it was recorded under: a key the name uses and the line drops renames a rerun.
    #[test]
    fn a_name_that_uses_a_key_the_scope_line_does_not_keep_is_found() {
        let found = run(
            &workflow("crate (${{ matrix.os }}${{ matrix.part_label }}${{ matrix.part }})", "", ""),
            INPUTS,
        );
        assert!(found.iter().any(|f| f.message.contains("would rename")), "{found:?}");
    }
}
