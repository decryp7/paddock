//! C117 (rule 3: fix everything locally first; ER-9, ER-33): a step that still runs after an earlier step failed (`if: ... !cancelled()`,
//! so one run reports every failed check) in a job that sets up with build-jobs or job-isolation must also test
//! `env.PADDOCK_JOB_ABORTED != '1'`. When that setup fails (./dev could not be built, no slot) `conformance/ci/kit.sh` writes the variable
//! to GITHUB_ENV; without the test the job goes on and runs its checks without the slot, temp folders and core share (run 8027). Reads
//! `.gitea/workflows/*.yml|yaml` and `.gitea/actions/**/action.yml|yaml` through the shared YAML tree (`paddock_ci_config::yaml`, ER-42). A
//! job is isolated when one of its steps uses `./.gitea/actions/build-jobs` or `./.gitea/actions/job-isolation`; the composite actions such
//! a job uses are held to the same rule in their own steps. A job-level `if:` is not a step and is not read. Blocking since its first green
//! run on the real tree, ci.yml run 8869 (ER-41). Positive controls (ER-33): no workflow found, or no isolated job at all, is "check
//! broken", never a pass. A workflow or a used action that cannot be read or does not parse is not measured.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C117-job-abort-guard.mjs`, retired with decision 371): its answers are recorded
//! in `tests/fixtures/check/recorded/c117-*.json` and `tests/it/check_c117.rs` holds this check to them. The JavaScript host read with the
//! `yaml` package, which also read a file with YAML errors as far as it could; here such a file is not measured.

use super::finding::Finding;
use super::jsre::rx;
use super::outcome::Outcome;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx};
use paddock_ci_config::yaml::Node;
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

static WORKFLOW: LazyLock<Regex> = LazyLock::new(|| rx(r"^\.gitea/workflows/[^/]+\.ya?ml$"));
static ACTION: LazyLock<Regex> = LazyLock::new(|| rx(r"^\.gitea/actions/((?:.+/)?[^/]+)/action\.ya?ml$"));
static SETUP_USES: LazyLock<Regex> = LazyLock::new(|| rx(r"^\./\.gitea/actions/(?:build-jobs|job-isolation)/?$"));
static LOCAL_USES: LazyLock<Regex> = LazyLock::new(|| rx(r"^\./\.gitea/actions/(.+?)/?$"));

const GUARD: &str = paddock_ci_config::settings::PADDOCK_JOB_ABORTED.name;
const RULE: u32 = 3;
const NEXT: &str = "Add `&& env.PADDOCK_JOB_ABORTED != '1'` after `!cancelled()` in this step's `if:` (conformance/ci/kit.sh job_setup sets it when the job's setup failed).";

/// One step: what it uses, its `if:` condition (empty for none) and its line (the `if:` value's, else the step's).
#[derive(Debug, PartialEq, Eq)]
pub struct Step {
    /// The `uses:` value, or empty.
    pub uses: String,
    /// The `if:` value, or empty.
    pub condition: String,
    /// The 1-based line.
    pub line: usize,
}

/// One job of a workflow.
#[derive(Debug, PartialEq, Eq)]
pub struct Job {
    /// The job id.
    pub name: String,
    /// Whether a step sets up with build-jobs or job-isolation.
    pub isolated: bool,
    /// The local actions (`./.gitea/actions/<name>`) its steps use, by name.
    pub used: Vec<String>,
    /// The steps.
    pub steps: Vec<Step>,
}

/// A scalar as JavaScript's `String(value ?? '')` writes it: YAML's null (`~`, `null`, nothing) is empty.
fn scalar(node: Option<&Node>) -> String {
    match node.and_then(Node::text) {
        None | Some("~" | "null" | "Null" | "NULL") => String::new(),
        Some(t) => t.to_string(),
    }
}

/// The steps of a job's or a composite action's `steps:` sequence; an item that is not a mapping is not a step.
pub fn steps_of(seq: Option<&Node>) -> Vec<Step> {
    let Some(seq) = seq else { return Vec::new() };
    seq.items()
        .iter()
        .filter(|s| matches!(s.value, paddock_ci_config::yaml::Value::Map(_)))
        .map(|s| {
            let cond = s.get("if");
            Step {
                uses: scalar(s.get("uses")),
                condition: scalar(cond),
                line: cond.map_or(s.line, |c| c.line),
            }
        })
        .collect()
}

/// The jobs of a workflow (`Err` when it does not parse).
pub fn workflow_jobs(text: &str) -> Result<Vec<Job>, String> {
    let doc = paddock_ci_config::yaml::parse(text)?;
    Ok(doc
        .get("jobs")
        .map(|jobs| {
            jobs.entries()
                .iter()
                .map(|(name, job)| {
                    let steps = steps_of(job.get("steps"));
                    Job {
                        name: name.clone(),
                        isolated: steps.iter().any(|s| SETUP_USES.is_match(&s.uses)),
                        used: steps
                            .iter()
                            .filter_map(|s| LOCAL_USES.captures(&s.uses).map(|c| c[1].to_string()))
                            .collect(),
                        steps,
                    }
                })
                .collect()
        })
        .unwrap_or_default())
}

/// The steps of a composite action (`runs.steps`; `Err` when it does not parse).
pub fn action_steps(text: &str) -> Result<Vec<Step>, String> {
    let doc = paddock_ci_config::yaml::parse(text)?;
    Ok(steps_of(doc.get("runs").and_then(|r| r.get("steps"))))
}

fn broken(file: &str, message: &str, fix: &str) -> CheckOutput {
    CheckOutput {
        findings: vec![
            Finding::error("C117", RULE, file, 1, message, fix)
                .unwaivable()
                .with_outcome(Outcome::CheckBroken),
        ],
        probes: 1,
        completed: true,
        precondition: Precondition {
            met: true,
            detail: message.to_string(),
        },
    }
}

/// The check.
pub struct C117;

impl Check for C117 {
    fn id(&self) -> &'static str {
        "C117"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "steps that run after a failure also stop when the job setup failed"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn control(&self) -> Control {
        Control {
            files: vec![(
                ".gitea/workflows/ci.yml",
                "jobs:\n  a:\n    steps:\n      - uses: ./.gitea/actions/job-isolation\n      - run: x\n        if: ${{ !cancelled() }}\n",
            )],
            expect: vec![(".gitea/workflows/ci.yml", 6)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        if ctx.config().app() != "paddock" && !ctx.is_in_memory() {
            return CheckOutput::not_applicable("only Paddock's own workflows are read");
        }
        let files = ctx.files();
        let workflows: Vec<&String> = files.iter().filter(|f| WORKFLOW.is_match(f)).collect();
        if workflows.is_empty() {
            return broken(
                ".gitea",
                "check broken: no workflow file was found to read",
                "Run it with --root at the repository root; a tree without .gitea/ should not select C117.",
            );
        }
        let mut findings = Vec::new();
        let mut unread = Vec::new();
        let mut isolated_actions: HashSet<String> = HashSet::new();
        let mut isolated_jobs = 0;
        let check = |file: &str, label: &str, steps: &[Step], out: &mut Vec<Finding>| {
            for s in steps {
                if s.condition.contains("!cancelled()") && !s.condition.contains(GUARD) {
                    out.push(Finding::error(
                        "C117",
                        RULE,
                        file,
                        s.line,
                        format!("{label}: this step runs after a failed step (!cancelled()) but not after the job's setup failed (no {GUARD} test)"),
                        NEXT,
                    ));
                }
            }
        };
        for file in &workflows {
            let Some(text) = ctx.read(file) else {
                unread.push(file.to_string());
                continue;
            };
            let Ok(jobs) = workflow_jobs(&text) else {
                unread.push(file.to_string());
                continue;
            };
            for job in jobs.iter().filter(|j| j.isolated) {
                isolated_jobs += 1;
                isolated_actions.extend(job.used.iter().cloned());
                check(file, &format!("job {}", job.name), &job.steps, &mut findings);
            }
        }
        if isolated_jobs == 0 && unread.is_empty() {
            return broken(
                ".gitea/workflows",
                "check broken: no job that uses build-jobs or job-isolation was found, so the check saw nothing it was built for",
                "Fix the check (a renamed action?) or retire it.",
            );
        }
        for file in files.iter() {
            let Some(name) = ACTION.captures(file).map(|c| c[1].to_string()) else {
                continue;
            };
            if !isolated_actions.contains(&name) {
                continue;
            }
            let Some(text) = ctx.read(file) else {
                unread.push(file.clone());
                continue;
            };
            match action_steps(&text) {
                Ok(steps) => check(file, &format!("action {name} (used by an isolated job)"), &steps, &mut findings),
                Err(_) => unread.push(file.clone()),
            }
        }
        CheckOutput {
            findings,
            probes: workflows.len(),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{} workflow(s), {isolated_jobs} isolated job(s)", workflows.len()),
            },
        }
        .unless_unread(&unread)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_line_is_its_if_value_or_the_step() {
        let jobs = workflow_jobs(
            "jobs:\n  a:\n    steps:\n      - uses: ./.gitea/actions/build-jobs/\n      - name: t\n        run: x\n        if: ${{ !cancelled() }}\n      - run: y\n",
        )
        .unwrap();
        assert!(jobs[0].isolated);
        assert_eq!(jobs[0].used, ["build-jobs"]);
        assert_eq!(jobs[0].steps[1].line, 7);
        assert_eq!(jobs[0].steps[2].line, 8);
        assert_eq!(jobs[0].steps[2].condition, "");
    }
}
