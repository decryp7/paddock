//! The job model of one workflow file (ADR 0123 §2).

use crate::expr::{self, Lookup, Tri, Val};
use crate::yaml::{self, Node};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

mod coverage;
pub use coverage::{CRATES_DIR, Coverage, CoverageLine, Gap, crate_coverage};

/// A leg of a matrix: its values by key (`os`, `part_label`, ...).
pub type Leg = BTreeMap<String, String>;

/// The ci.yml job outputs that say whether a project runs: (output name, project id, plan key). The one table: the planner writes
/// them, and [`model`] reads a job's `if:` through it to know which project the job runs for.
pub const PROJECT_OUTPUTS: [(&str, &str, &str); 6] = [
    ("crates", "crates", "crates"),
    ("kit", "kit", "kit"),
    ("conformance", "conformance", "conformance"),
    ("c99", "c99", "c99"),
    ("tools", "tools", "tools"),
    ("paddock_dev", "paddock-dev", "paddockDev"),
];

/// A Cargo workspace that is no app and has a job of its own in ci.yml, with one leg per system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkspaceJob {
    /// The job's id in ci.yml, and its name before the bracket.
    pub job: &'static str,
    /// The project ([`PROJECT_OUTPUTS`]).
    pub project: &'static str,
    /// The plan output that holds the legs.
    pub legs: &'static str,
    /// The workspace's folder. Its contract lies in it.
    pub dir: &'static str,
}

/// The one list of these jobs: the planner, a rerun and the readers of a run all go through it.
pub const WORKSPACE_JOBS: [WorkspaceJob; 3] = [
    WorkspaceJob {
        job: "crate",
        project: "crates",
        legs: "crate_legs",
        dir: "crates",
    },
    WorkspaceJob {
        job: "kit",
        project: "kit",
        legs: "kit_legs",
        dir: "kit",
    },
    WorkspaceJob {
        job: "paddock-dev",
        project: "paddock-dev",
        legs: "paddock_dev_legs",
        dir: "tools/paddock-dev",
    },
];

impl WorkspaceJob {
    /// The plan key of the project.
    pub fn key(&self) -> &'static str {
        self.of_project().2
    }

    /// The plan output that switches the job on.
    pub fn switch(&self) -> &'static str {
        self.of_project().0
    }

    fn of_project(&self) -> (&'static str, &'static str, &'static str) {
        let row = PROJECT_OUTPUTS
            .iter()
            .find(|(_, project, _)| *project == self.project);
        // A test holds that every project of the list is in the table.
        *row.unwrap_or(&("", "", ""))
    }
}

/// The project a job that runs for the apps carries (every app leg).
pub const APPS_PROJECT: &str = "apps";

/// What the model cannot take from the workflow text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Declared {
    /// Per job id: the projects it runs for by choice, which no `if:` shows (`[ci.jobs]` of docs/repo-graph.toml).
    pub projects: BTreeMap<String, Vec<String>>,
    /// The ids of the declared projects (`[[project]]` of docs/repo-graph.toml). The plan output of a project is its id with `_` for `-`, so a
    /// new workspace needs no change here before ci.yml can ask for it.
    pub project_ids: BTreeSet<String>,
    /// The local actions whose first step restores the dev tool before any `./dev` call (the edge reads the action files).
    pub tool_cache_actions: BTreeSet<String>,
}

/// How a job's matrix is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Legs {
    /// No matrix: the job runs once.
    None,
    /// Written in the file: one leg per combination.
    Static(Vec<Leg>),
    /// Written by the planner: the plan job output that holds the legs.
    Planned(String),
}

/// One job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// The key under `jobs:`.
    pub id: String,
    /// The raw `name:` template (the id when absent).
    pub name: String,
    /// The matrix.
    pub legs: Legs,
    /// The jobs it needs.
    pub needs: Vec<String>,
    /// Whether its `if:` runs it when `rerun_jobs` names it and not when `rerun_jobs` names only another job.
    pub asks_rerun_jobs: bool,
    /// The raw `if:` of the job (`None` when it has none: it is not gated by the plan, like the plan job itself). The planner evaluates
    /// it against the outputs it is about to emit to know which jobs the run has ([`expr::condition`]).
    pub condition: Option<String>,
    /// Whether a step that restores the dev tool comes before the first step that runs `./dev`.
    pub tool_cache_before_first_dev: bool,
    /// Whether the job's first dev-tool cache use (the one that does the work: later uses in the job do nothing) is the producer, the
    /// one writer of the runner store and the Actions cache (`with: producer: "true"` on the dev-tool-cache step, or on a declared
    /// action that hands it on; user decision 109).
    pub tool_cache_producer: bool,
    /// The projects it runs for: derived from the plan outputs its conditions read, plus the declared ones. Empty only where `reports` holds.
    pub projects: BTreeSet<String>,
    /// Whether it only reports on the run as a whole ([`reports_on_the_run`]).
    pub reports: bool,
    /// Whether the job is optional: its failure never fails the run, because `continue-on-error: true` stands on it or it calls
    /// [`PAGE_WORKFLOW`]. An optional job
    /// need not wait for the plan job (it reads no plan output) and no scope line expects it, so a run in which it was skipped,
    /// cancelled or never scheduled is complete (ADR 0126, decision 6).
    pub optional: bool,
    /// The workflow that the job calls (`uses:`). Such a job has no steps of its own: no runner, no log and no result record.
    pub calls: Option<String>,
    /// The job's last step when it uses the `job-record` action ([`RESULT_RECORD_ACTION`]); `None` when the last step is another one.
    pub result_record: Option<ResultRecord>,
}

/// The last step of a job when it writes the job's result record (user decision 172, 2026-11-29).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultRecord {
    /// Whether the step runs whatever happened before (`if: always()`).
    pub always: bool,
    /// The `job-name` it passes: the job's `name:`, copied.
    pub job_name: Option<String>,
}

/// Something the model could not tell, with its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The job, when the problem belongs to one.
    pub job: Option<String>,
    /// The 1-based line in the workflow file (0 when none).
    pub line: usize,
    /// What is wrong and what to do.
    pub message: String,
}

/// The jobs of one workflow, in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobModel {
    /// The jobs.
    pub jobs: Vec<Job>,
}

impl JobModel {
    /// The job with this id.
    pub fn job(&self, id: &str) -> Option<&Job> {
        self.jobs.iter().find(|j| j.id == id)
    }
}

/// The plan output that switches on [`SETUP_WINDOWS_JOB`]: a JSON list of the systems it runs on ([`setup_windows_legs`]). Its ending makes it an output
/// of legs for every reader of ci.yml, also for main's tool, which checks a landing and doesn't know this job yet.
pub const SETUP_WINDOWS_OUTPUT: &str = "setup_windows_legs";

/// The value of [`SETUP_WINDOWS_OUTPUT`]: Windows when the job runs, else an empty list.
pub fn setup_windows_legs(runs: bool) -> String {
    if runs { "[\"windows-latest\"]" } else { "[]" }.into()
}

/// The job of ci.yml that tests on Windows what `paddock-setup` refuses, the program that works as an administrator.
pub const SETUP_WINDOWS_JOB: &str = "setup-windows-tests";

/// The local action that writes a job's result record (user decision 172, 2026-11-29): the last step of every graded job.
pub const RESULT_RECORD_ACTION: &str = "job-record";

/// The workflow that makes a run's page. Its one job may fail and says so itself: Gitea 29 starts no workflow whose calling job says it.
/// A job that calls it is therefore optional ([`Job::optional`]).
pub const PAGE_WORKFLOW: &str = "./.gitea/workflows/run-page.yml";

/// The local action that restores the dev tool; a step that uses it counts as the restore whatever [`Declared`] says.
const TOOL_CACHE_ACTION: &str = "dev-tool-cache";

/// The prefix of a plan job output in an expression.
const PLAN_OUTPUT: &str = "needs.plan.outputs.";

/// What kind of output of the plan job a name is.
enum Output {
    /// A project flag of the plan (one of [`PROJECT_OUTPUTS`], or of [`Declared::project_ids`]): the project id.
    Project(String),
    /// An app output (`any_app`, `apps`, `any_bundle`): every app.
    Apps,
    /// An output that shapes legs, filters or the rerun and adds no project.
    Shape,
    /// Not known: a layout change the table has not seen.
    Unknown,
}

fn classify(output: &str, project_ids: &BTreeSet<String>) -> Output {
    if let Some((_, project, _)) = PROJECT_OUTPUTS.iter().find(|(name, _, _)| *name == output) {
        return Output::Project(project.to_string());
    }
    if let Some(id) = project_ids.iter().find(|id| id.replace('-', "_") == output) {
        return Output::Project(id.clone());
    }
    match output {
        "any_app" | "apps" | "any_bundle" => Output::Apps,
        "rerun_jobs" | "selection" | "partial" | "dev_tool_hash" | "dev_tool_sha256" => {
            Output::Shape
        }
        o if o.ends_with("_legs") || o.ends_with("_filter") => Output::Shape,
        _ => Output::Unknown,
    }
}

fn problem(job: Option<&str>, line: usize, message: String) -> Problem {
    Problem {
        job: job.map(str::to_string),
        line,
        message,
    }
}

/// Records every plan output an expression asks for; each is a plan-job output "that runs".
#[derive(Default)]
struct Reads(RefCell<Vec<String>>);

impl Lookup for Reads {
    fn get(&self, name: &str) -> Val {
        match name.strip_prefix(PLAN_OUTPUT) {
            Some(output) => {
                self.0.borrow_mut().push(output.to_string());
                Val::Planned(output.to_string())
            }
            None => Val::Unknown,
        }
    }
}

/// `rerun_jobs` is `list`; every other plan output reads as set.
struct RerunAs<'a>(&'a str);

impl Lookup for RerunAs<'_> {
    fn get(&self, name: &str) -> Val {
        match name.strip_prefix(PLAN_OUTPUT) {
            Some("rerun_jobs") => Val::Str(self.0.to_string()),
            Some(output) => Val::Planned(output.to_string()),
            None => Val::Unknown,
        }
    }
}

/// The plan outputs a condition reads (in any order, repeats kept), or `None` when the evaluator could not read all of it.
fn reads(condition: &str) -> Option<Vec<String>> {
    let lookup = Reads::default();
    let _ = expr::condition(condition, &lookup);
    let found = lookup.0.into_inner();
    (found.len() >= condition.matches(PLAN_OUTPUT).count()).then_some(found)
}

fn asks_rerun_jobs(id: &str, condition: Option<&str>) -> bool {
    let Some(c) = condition else { return false };
    let runs = |list: &str| expr::condition(c, &RerunAs(list)).0;
    runs(&format!("[\"{id}\"]")) == Tri::Yes && runs("[\"\u{1}another job\"]") == Tri::No
}

fn text_list(n: Option<&Node>) -> Vec<String> {
    n.map(|n| match n.text() {
        Some(t) => vec![t.to_string()],
        None => n
            .items()
            .iter()
            .filter_map(|i| i.text().map(str::to_string))
            .collect(),
    })
    .unwrap_or_default()
}

/// The words of a shell text that are `./dev` (comment lines left out).
fn runs_dev(run: &str) -> bool {
    run.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .flat_map(|l| l.split(|c: char| c.is_whitespace() || ";&|()\"'`".contains(c)))
        .any(|w| w == "./dev")
}

/// The job's last step when it uses the result-record action: its `if:` and its `job-name`.
fn result_record(steps: &[Node]) -> Option<ResultRecord> {
    let last = steps.last()?;
    if last.get_text("uses")?.strip_prefix("./.gitea/actions/")? != RESULT_RECORD_ACTION {
        return None;
    }
    let condition = last.get_text("if").map(|c| {
        c.trim()
            .trim_start_matches("${{")
            .trim_end_matches("}}")
            .trim()
    });
    Some(ResultRecord {
        always: condition == Some("always()"),
        job_name: last
            .get("with")
            .and_then(|w| w.get_text("job-name"))
            .map(str::to_string),
    })
}

/// Whether the dev tool's cache restore can apply to the job: the `dev-tool-cache` action restores only on a Linux runner (hosts keep the
/// tool by its hash in the CI home), so a job whose every `runs-on` is a literal that names no Linux runner has nothing to restore, and
/// a host job that builds the tool itself (`dev-tool-prebuild`) is not asked to. A `runs-on` that reads an expression (a matrix) may be Linux.
fn restore_applies(body: &Node) -> bool {
    let mut runs_on = Vec::new();
    if let Some(r) = body.get("runs-on") {
        scalars(r, &mut runs_on);
    }
    runs_on.is_empty()
        || runs_on.iter().any(|r| {
            let r = r.to_ascii_lowercase();
            r.contains("${{") || r.contains("ubuntu") || r.contains("linux")
        })
}

fn tool_cache_before_first_dev(steps: &[Node], declared: &Declared) -> bool {
    for step in steps {
        if is_tool_cache_use(step, declared) {
            return true;
        }
        if step.get_text("run").is_some_and(runs_dev) {
            return false;
        }
    }
    true
}

/// Whether `steps` restore the dev tool before the first `./dev` call: a step that uses `restoring` (a local action that restores it)
/// comes first. A list that never calls `./dev` and never restores is not one that restores.
fn restores_dev_tool(steps: &[Node], restoring: &BTreeSet<String>) -> bool {
    for step in steps {
        if let Some(action) = step
            .get_text("uses")
            .and_then(|u| u.strip_prefix("./.gitea/actions/"))
            && (action == TOOL_CACHE_ACTION || restoring.contains(action))
        {
            return true;
        }
        if step.get_text("run").is_some_and(runs_dev) {
            return false;
        }
    }
    false
}

/// The local actions (by folder name, with their `action.yml` text) that restore the dev tool before any `./dev` of their own: the
/// action `dev-tool-cache` itself, and every composite action whose steps use one of those first (to a fixed point). What the model's
/// [`Declared::tool_cache_actions`] is made of, so a new action that restores it counts without a hand list (ADR 0123 §7, ER-42).
pub fn tool_cache_actions(
    action_files: &BTreeMap<String, String>,
) -> Result<BTreeSet<String>, String> {
    let mut parsed: BTreeMap<&str, Vec<Node>> = BTreeMap::new();
    for (name, text) in action_files {
        let doc = yaml::parse(text).map_err(|e| format!("action {name}: {e}"))?;
        let steps = doc
            .get("runs")
            .and_then(|r| r.get("steps"))
            .map(|s| s.items().to_vec())
            .unwrap_or_default();
        parsed.insert(name.as_str(), steps);
    }
    let mut found: BTreeSet<String> = BTreeSet::new();
    loop {
        let before = found.len();
        for (name, steps) in &parsed {
            if *name == TOOL_CACHE_ACTION || restores_dev_tool(steps, &found) {
                found.insert((*name).to_string());
            }
        }
        if found.len() == before {
            return Ok(found);
        }
    }
}

fn is_tool_cache_use(step: &Node, declared: &Declared) -> bool {
    step.get_text("uses")
        .and_then(|u| u.strip_prefix("./.gitea/actions/"))
        .is_some_and(|action| {
            action == TOOL_CACHE_ACTION || declared.tool_cache_actions.contains(action)
        })
}

fn tool_cache_producer(steps: &[Node], declared: &Declared) -> bool {
    steps
        .iter()
        .find(|s| is_tool_cache_use(s, declared))
        .and_then(|s| s.get("with"))
        .and_then(|w| w.get_text("producer"))
        .is_some_and(|v| v.trim() == "true")
}

/// `${{ fromJSON(needs.plan.outputs.<name>) }}`: the name.
fn planned_output(text: &str) -> Option<String> {
    let inner = text.trim().strip_prefix("${{")?.strip_suffix("}}")?.trim();
    let name = inner
        .strip_prefix("fromJSON(")?
        .strip_suffix(')')?
        .trim()
        .strip_prefix(PLAN_OUTPUT)?;
    (!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| name.to_string())
}

fn scalar_leg(entry: &Node) -> Option<Leg> {
    entry
        .entries()
        .iter()
        .map(|(k, v)| v.text().map(|t| (k.clone(), t.to_string())))
        .collect()
}

fn legs_of(id: &str, body: &Node) -> Result<Legs, Problem> {
    let Some(matrix) = body.get("strategy").and_then(|s| s.get("matrix")) else {
        return Ok(Legs::None);
    };
    let bad = |message: String| problem(Some(id), matrix.line, message);
    let mut axes: Vec<(&str, Vec<String>)> = Vec::new();
    let mut include: Option<Legs> = None;
    for (key, value) in matrix.entries() {
        match key.as_str() {
            "include" => {
                include = Some(match value.text() {
                    Some(t) => Legs::Planned(planned_output(t).ok_or_else(|| {
                        bad(format!(
                            "matrix include `{t}` is not fromJSON(needs.plan.outputs.<name>)"
                        ))
                    })?),
                    None => Legs::Static(
                        value
                            .items()
                            .iter()
                            .map(|e| {
                                scalar_leg(e).ok_or_else(|| {
                                    bad("a matrix include entry holds a value that is not text"
                                        .to_string())
                                })
                            })
                            .collect::<Result<_, _>>()?,
                    ),
                });
            }
            "exclude" => {
                return Err(bad(
                    "matrix exclude is not expanded by this model: write the legs with include"
                        .to_string(),
                ));
            }
            axis => {
                let values: Option<Vec<String>> = (value.text().is_none()
                    && !value.items().is_empty())
                .then(|| {
                    value
                        .items()
                        .iter()
                        .map(|i| i.text().map(str::to_string))
                        .collect::<Option<_>>()
                })
                .flatten();
                axes.push((
                    axis,
                    values.ok_or_else(|| {
                        bad(format!("matrix axis `{axis}` is not a list of text"))
                    })?,
                ));
            }
        }
    }
    match (axes.is_empty(), include) {
        (true, None) => Ok(Legs::None),
        (true, Some(legs)) => Ok(legs),
        (false, Some(_)) => Err(bad(
            "the matrix mixes axes and include; this model reads one or the other".to_string(),
        )),
        (false, None) => {
            let mut legs = vec![Leg::new()];
            for (axis, values) in axes {
                legs = legs
                    .iter()
                    .flat_map(|leg| {
                        values.iter().map(move |v| {
                            let mut l = leg.clone();
                            l.insert(axis.to_string(), v.clone());
                            l
                        })
                    })
                    .collect();
            }
            Ok(Legs::Static(legs))
        }
    }
}

/// The projects the plan outputs of a condition name; a problem for an output the table does not know.
fn project_reads(
    job: &str,
    node: &Node,
    project_ids: &BTreeSet<String>,
    projects: &mut BTreeSet<String>,
    problems: &mut Vec<Problem>,
) {
    let Some(condition) = node.text() else { return };
    let Some(outputs) = reads(condition) else {
        problems.push(problem(
            Some(job),
            node.line,
            format!("the condition `{condition}` reads a plan output the evaluator cannot read: rewrite it in the supported subset"),
        ));
        return;
    };
    for output in outputs {
        match classify(&output, project_ids) {
            Output::Project(p) => {
                projects.insert(p);
            }
            Output::Apps => {
                projects.insert(APPS_PROJECT.to_string());
            }
            Output::Shape => {}
            Output::Unknown => problems.push(problem(
                Some(job),
                node.line,
                format!("the plan output `{output}` is neither a project output, an app output nor a known leg or filter output: declare its project in docs/repo-graph.toml, or add it to the model"),
            )),
        }
    }
}

/// Whether the job `id` of `jobs` is one of the run itself: it needs every other job and is optional, so it can only report what they did. It
/// runs for no project, and what it uses says nothing about what gates a change.
pub fn reports_on_the_run(id: &str, body: &Node, jobs: &Node) -> bool {
    let needs = text_list(body.get("needs"));
    let mut others = jobs.entries().iter().filter(|(other, _)| other != id);
    optional(body) && !needs.is_empty() && others.all(|(other, _)| needs.contains(other))
}

/// Builds the model of a workflow text; every problem is reported together (ER-33: what it cannot tell is never a pass).
pub fn model(workflow_text: &str, declared: &Declared) -> Result<JobModel, Vec<Problem>> {
    let doc = yaml::parse(workflow_text).map_err(|e| vec![problem(None, 0, e)])?;
    let Some(jobs_node) = doc.get("jobs").filter(|j| !j.entries().is_empty()) else {
        return Err(vec![problem(
            None,
            0,
            "the workflow has no `jobs:` mapping".to_string(),
        )]);
    };
    let mut problems = Vec::new();
    let mut jobs = Vec::new();
    for (id, body) in jobs_node.entries() {
        let steps = body.get("steps").map(Node::items).unwrap_or_default();
        let mut projects: BTreeSet<String> = BTreeSet::new();
        if let Some(c) = body.get("if") {
            project_reads(id, c, &declared.project_ids, &mut projects, &mut problems);
        }
        for step in steps {
            if let Some(c) = step.get("if") {
                project_reads(id, c, &declared.project_ids, &mut projects, &mut problems);
            }
        }
        projects.extend(declared.projects.get(id).into_iter().flatten().cloned());
        let reports = reports_on_the_run(id, body, jobs_node);
        if projects.is_empty() && !reports {
            problems.push(problem(
                Some(id),
                body.line,
                "the job runs for no project: its conditions read no project output and [ci.jobs] declares none (a job is never `always`)".to_string(),
            ));
        }
        let legs = legs_of(id, body).unwrap_or_else(|p| {
            problems.push(p);
            Legs::None
        });
        jobs.push(Job {
            id: id.clone(),
            name: body.get_text("name").unwrap_or(id).to_string(),
            legs,
            needs: text_list(body.get("needs")),
            asks_rerun_jobs: asks_rerun_jobs(id, body.get_text("if")),
            condition: body.get_text("if").map(str::to_string),
            tool_cache_before_first_dev: !restore_applies(body)
                || tool_cache_before_first_dev(steps, declared),
            tool_cache_producer: tool_cache_producer(steps, declared),
            projects,
            reports,
            optional: optional(body),
            calls: body.get_text("uses").map(str::to_string),
            result_record: result_record(steps),
        });
    }
    for job in declared
        .projects
        .keys()
        .filter(|d| !jobs.iter().any(|j| &j.id == *d))
    {
        problems.push(problem(
            None,
            0,
            format!("[ci.jobs] declares the job `{job}`, which the workflow does not have"),
        ));
    }
    if problems.is_empty() {
        Ok(JobModel { jobs })
    } else {
        Err(problems)
    }
}

/// The display name of a job for one leg: the `name:` template evaluated with the leg's values. A value the leg lacks is empty, as
/// on the runner.
pub fn render(job: &Job, leg: &Leg) -> String {
    render_name(&job.name, leg)
}

/// A job's id, `name:` template and matrix, without the project reading of [`Job`]: what a workflow that is not ci.yml (an app's own)
/// offers to a reader that only needs its display names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedJob {
    /// The key under `jobs:`.
    pub id: String,
    /// The raw `name:` template (the id when absent).
    pub name: String,
    /// The matrix.
    pub legs: Legs,
}

/// The jobs of a workflow with their name templates and matrices, in file order; every problem is reported together.
pub fn named_jobs(workflow_text: &str) -> Result<Vec<NamedJob>, Vec<Problem>> {
    let doc = yaml::parse(workflow_text).map_err(|e| vec![problem(None, 0, e)])?;
    let Some(jobs_node) = doc.get("jobs").filter(|j| !j.entries().is_empty()) else {
        return Err(vec![problem(
            None,
            0,
            "the workflow has no `jobs:` mapping".to_string(),
        )]);
    };
    let mut problems = Vec::new();
    let mut out = Vec::new();
    for (id, body) in jobs_node.entries() {
        let legs = legs_of(id, body).unwrap_or_else(|p| {
            problems.push(p);
            Legs::None
        });
        out.push(NamedJob {
            id: id.clone(),
            name: body.get_text("name").unwrap_or(id).to_string(),
            legs,
        });
    }
    if problems.is_empty() {
        Ok(out)
    } else {
        Err(problems)
    }
}

/// What a job's matrix says about the values its `runs-on` expression can take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatrixValues {
    /// No matrix.
    None,
    /// Every text written in the file under `matrix:`.
    Literal(Vec<String>),
    /// Written at run time (a `fromJSON(...)` of a plan output or of a caller's input): the file does not say.
    Dynamic,
}

/// The runner side of one job: what a reader that only asks "which machines can this workflow use" needs. It reads no leg and
/// expands nothing, so a matrix the model cannot expand ([`named_jobs`]) still gives its runners.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnerJob {
    /// The key under `jobs:`.
    pub id: String,
    /// Every `runs-on` label, whatever the nesting (a list, or the `labels:` of a mapping); a `${{ matrix.x }}` label stays an
    /// expression and stands for [`RunnerJob::matrix`].
    pub runs_on: Vec<String>,
    /// The `uses:` of a job that calls a reusable workflow.
    pub uses: Option<String>,
    /// The matrix values the `runs-on` expression can take.
    pub matrix: MatrixValues,
    /// The workflow inputs (`inputs.<name>`) that the `runs-on` labels or the matrix values read, by whole name: `inputs.os_full` is
    /// `os_full`, never `os`. Sorted, each once. Only these two places choose the runner.
    pub inputs_read: Vec<String>,
    /// The display `name:` (the id when absent).
    pub name: String,
    /// The jobs it needs.
    pub needs: Vec<String>,
    /// The `uses:` of each step (a step without one is left out).
    pub step_uses: Vec<String>,
    /// Whether its failure never fails the run ([`Job::optional`]).
    pub optional: bool,
    /// What it gives a reusable workflow (`with:`): the plain values, each as the file writes it.
    pub with: BTreeMap<String, String>,
    /// Whether it runs only under a condition (`if:`).
    pub conditional: bool,
}

/// What starts a workflow (`on:`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Triggers {
    /// The event names: `on: push`, `on: [push, pull_request]` or the keys of `on: {push: ..., workflow_dispatch: ...}`.
    pub events: Vec<String>,
    /// The names of the `workflow_dispatch` inputs (empty when the workflow cannot be dispatched or declares none).
    pub dispatch_inputs: Vec<String>,
}

impl Triggers {
    /// Whether `workflow_dispatch` declares the input `name`.
    pub fn takes_input(&self, name: &str) -> bool {
        self.dispatch_inputs.iter().any(|i| i == name)
    }
}

/// The triggers of a workflow; a problem when the text is not YAML. A workflow without `on:` has none.
pub fn triggers(workflow_text: &str) -> Result<Triggers, Vec<Problem>> {
    let doc = yaml::parse(workflow_text).map_err(|e| vec![problem(None, 0, e)])?;
    let Some(on) = doc.get("on") else {
        return Ok(Triggers::default());
    };
    let events = match on.text() {
        Some(t) => vec![t.to_string()],
        None if !on.items().is_empty() => on
            .items()
            .iter()
            .filter_map(|i| i.text().map(str::to_string))
            .collect(),
        None => on.entries().iter().map(|(k, _)| k.clone()).collect(),
    };
    let dispatch_inputs = on
        .get("workflow_dispatch")
        .and_then(|d| d.get("inputs"))
        .map(|i| i.entries().iter().map(|(k, _)| k.clone()).collect())
        .unwrap_or_default();
    Ok(Triggers {
        events,
        dispatch_inputs,
    })
}

/// Every scalar under `n`, whatever the nesting.
fn scalars(n: &Node, out: &mut Vec<String>) {
    if let Some(t) = n.text() {
        out.push(t.to_string());
    }
    n.items().iter().for_each(|i| scalars(i, out));
    n.entries().iter().for_each(|(_, v)| scalars(v, out));
}

/// The names after `inputs.` in `texts`, whole names only (`inputs.os_full` names `os_full`), sorted, each once.
fn inputs_read<'a>(texts: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut names = std::collections::BTreeSet::new();
    for t in texts {
        let mut rest = t.as_str();
        while let Some(i) = rest.find("inputs.") {
            // `github.event.inputs.x` is the same input read another way; both name it. A longer word before `inputs` (`myinputs.`)
            // is not the context.
            let before = rest[..i].chars().next_back();
            rest = &rest[i + "inputs.".len()..];
            if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                continue;
            }
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            if !name.is_empty() {
                names.insert(name);
            }
        }
    }
    names.into_iter().collect()
}

/// The runner side of every job of a workflow, in file order; a problem when the text is not YAML or has no `jobs:`.
pub fn runner_jobs(workflow_text: &str) -> Result<Vec<RunnerJob>, Vec<Problem>> {
    let doc = yaml::parse(workflow_text).map_err(|e| vec![problem(None, 0, e)])?;
    let Some(jobs_node) = doc.get("jobs").filter(|j| !j.entries().is_empty()) else {
        return Err(vec![problem(
            None,
            0,
            "the workflow has no `jobs:` mapping".to_string(),
        )]);
    };
    Ok(jobs_node
        .entries()
        .iter()
        .map(|(id, body)| {
            let mut runs_on = Vec::new();
            if let Some(r) = body.get("runs-on") {
                scalars(r, &mut runs_on);
            }
            let mut values = Vec::new();
            if let Some(m) = body.get("strategy").and_then(|s| s.get("matrix")) {
                scalars(m, &mut values);
            }
            let inputs_read = inputs_read(runs_on.iter().chain(values.iter()));
            let matrix = if values.iter().any(|v| v.contains("${{")) {
                MatrixValues::Dynamic
            } else if values.is_empty() {
                MatrixValues::None
            } else {
                MatrixValues::Literal(values)
            };
            RunnerJob {
                id: id.clone(),
                optional: optional(body),
                runs_on,
                uses: body.get_text("uses").map(str::to_string),
                matrix,
                inputs_read,
                name: body.get_text("name").unwrap_or(id).to_string(),
                needs: text_list(body.get("needs")),
                step_uses: body
                    .get("steps")
                    .map(Node::items)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|st| st.get_text("uses").map(str::to_string))
                    .collect(),
                with: body
                    .get("with")
                    .map(Node::entries)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|(key, value)| Some((key.clone(), value.text()?.to_string())))
                    .collect(),
                conditional: body.get("if").is_some(),
            }
        })
        .collect())
}

/// Whether a job is optional ([`Job::optional`]).
fn optional(body: &Node) -> bool {
    body.get_text("continue-on-error") == Some("true")
        || body.get_text("uses") == Some(PAGE_WORKFLOW)
}

/// [`render`] of a raw `name:` template.
pub fn render_name(template: &str, leg: &Leg) -> String {
    let lookup = |name: &str| match name.strip_prefix("matrix.") {
        Some(key) => leg.get(key).map_or(Val::Null, |v| Val::Str(v.clone())),
        None => Val::Unknown,
    };
    expr::interpolate(template, &lookup).text
}
