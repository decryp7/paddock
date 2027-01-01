//! A gate row leaves a developer's push only when it names a CI job and step that runs the same thing for the same
//! reach (ER-33, ER-42; user decision 550, branch `perf/land-on-ci-verdict`): the slow rows are the host tests CI runs, and a row CI does
//! not run (`text-audits`, `member-audits`, `goldens`) stays local.
//! The homes are read from `.gitea/workflows/ci.yml` through the YAML parser, never a text match.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::gate_rows::{self, CI_HOMES, CiHome, LANDING_CI_HOMES};
use yaml_rust2::YamlLoader;

/// ci.yml through the workflow reader the tests already share (`workflow_steps::workflows`: sparse-tree check included).
fn ci_yml() -> String {
    crate::workflow_steps::workflows()
        .into_iter()
        .find(|(name, _)| name == "ci.yml")
        .expect("ci.yml")
        .1
}

/// What is wrong with the home `h` in `doc`: no such step; or a step that CI can skip or let fail while the job stays green (its own
/// `if:`, `continue-on-error` on the step or on the job). One helper for every table of homes (ER-33).
fn home_problems(doc: &yaml_rust2::Yaml, h: &CiHome, own_if_is_a_problem: bool) -> Vec<String> {
    let job = &doc["jobs"][h.job];
    let named = |s: &&yaml_rust2::Yaml| s["name"].as_str() == Some(h.step) || s["uses"].as_str() == Some(h.step);
    let Some(step) = job["steps"].as_vec().and_then(|steps| steps.iter().find(named)) else {
        return vec![format!(
            "{} {}: job {:?}, step {:?} is not there",
            h.kind, h.workspace, h.job, h.step
        )];
    };
    let mut out = Vec::new();
    let at = format!("{} {}: job {:?}, step {:?}", h.kind, h.workspace, h.job, h.step);
    if own_if_is_a_problem && !step["if"].is_badvalue() {
        out.push(format!("{at} has its own `if:`, so CI can skip it with the job green"));
    }
    let may_fail = |y: &yaml_rust2::Yaml| !y.is_badvalue() && y.as_bool() != Some(false);
    if may_fail(&step["continue-on-error"]) {
        out.push(format!("{at} has `continue-on-error`, so it can be red with the job green"));
    }
    if may_fail(&job["continue-on-error"]) {
        out.push(format!(
            "{at}: the job has `continue-on-error`, so it can be red with the run green"
        ));
    }
    out
}

/// The problems of every home of `homes` in `workflow`. The host tests' steps in `CI_HOMES` carry a guard of their own today
/// (`if: ${{ !cancelled() && env.PADDOCK_JOB_ABORTED != '1' ... }}`, and the crates step's skip when the coverage run replaces it), so for
/// them only a missing step and `continue-on-error` count; the landing home allows no `if:` at all ([`landing_home_problems`]).
fn homes_missing(workflow: &str, homes: &[CiHome]) -> Vec<String> {
    let doc = &YamlLoader::load_from_str(workflow).unwrap()[0];
    homes.iter().flat_map(|h| home_problems(doc, h, false)).collect()
}

#[test]
fn every_ci_home_is_a_job_and_step_of_the_real_ci_yml() {
    assert!(CI_HOMES.len() >= 3, "the table lost its homes");
    assert_eq!(homes_missing(&ci_yml(), CI_HOMES), Vec::<String>::new());
}

#[test]
fn a_home_whose_step_is_gone_from_the_workflow_is_found() {
    let hidden = ci_yml().replace("Tests (workspace, every feature)", "Tests (renamed)");
    let missing = homes_missing(&hidden, CI_HOMES);
    assert_eq!(missing.len(), 1, "{missing:?}");
    assert!(missing[0].contains("crates"), "{missing:?}");
}

#[test]
fn a_row_is_slow_only_where_ci_runs_the_same_thing() {
    for id in ["tests", "tests crates", "tests tools/paddock-dev", "tests apps/dyno"] {
        assert!(gate_rows::is_slow(id), "{id}");
    }
    // CI runs nothing for these (an inactive app's tests, the audits, the generators): they stay required locally.
    for id in [
        "text-audits apps/pitwall",
        "member-audits",
        "goldens",
        "dyno-wire-fixtures",
        "commit-lint",
    ] {
        assert!(!gate_rows::is_slow(id), "{id} would run nowhere");
    }
    // A slow kind with no home at all is a row that runs nowhere.
    for k in gate_rows::ROWS.iter().filter(|k| k.slow) {
        assert!(
            CI_HOMES.iter().any(|h| h.kind == k.name),
            "slow row {} names no CI job and step",
            k.name
        );
    }
}

/// What only the former member gate ran in full, and the job and step of CI that run it now. The third row, `conformance-tests` whatever changed, has
/// its home in [`LANDING_CI_HOMES`].
const ONLY_THE_MEMBER_GATE_RAN: [CiHome; 2] = [
    // The check of ci.yml's layout.
    CiHome {
        kind: "job-model",
        workspace: "",
        job: "plan",
        step: "Job model check",
    },
    // The audits of the `graph_` and `tree_` classes, which a push leaves out.
    CiHome {
        kind: "member-audits",
        workspace: "tools/paddock-dev",
        job: "paddock-dev",
        step: "Tests",
    },
];

/// The problems of [`ONLY_THE_MEMBER_GATE_RAN`] in `workflow`, with the contract of the tool: the plan job runs its check in every run, and the
/// tool's whole suite runs whenever the plan reaches it.
fn member_gate_home_problems(workflow: &str, contract: &str) -> Vec<String> {
    let [layout, audits] = &ONLY_THE_MEMBER_GATE_RAN;
    let doc = &YamlLoader::load_from_str(workflow).unwrap()[0];
    let mut out = home_problems(doc, layout, true);
    out.extend(home_problems(doc, audits, false));
    if !doc["jobs"][layout.job]["if"].is_badvalue() {
        out.push(format!("{}: the job has an `if:`, so a run can leave it out", layout.job));
    }
    let contract: serde_json::Value = serde_json::from_str(contract).unwrap();
    if contract["graph"]["whole"] != true {
        out.push(format!(
            "{}: `graph.whole` is not declared, so a plan can narrow its tests",
            audits.workspace
        ));
    }
    out
}

#[test]
fn what_only_the_member_gate_ran_has_a_job_and_step_in_ci() {
    let (ci, contract) = (ci_yml(), include_str!("../../paddock.ci.json"));
    assert_eq!(member_gate_home_problems(&ci, contract), Vec::<String>::new());
    let problems = |ci: &str, contract: &str| member_gate_home_problems(ci, contract).len();
    let renamed = ci.replace("- name: Job model check", "- name: Something else");
    assert_eq!(problems(&renamed, contract), 1, "the step is gone");
    let skipped = with_step_line(&ci, "plan", "Job model check", "if: ${{ false }}");
    assert_eq!(problems(&skipped, contract), 1, "the step can be skipped");
    assert_eq!(
        problems(&ci, &contract.replace("\"whole\": true", "\"whole\": false")),
        1,
        "narrowed"
    );
}

/// The whole condition of the `conformance` job: the plan's flag (always true, `conformance always runs`) and the list of a run with `since_run`.
const CONFORMANCE_JOB_IF: &str = "${{ needs.plan.outputs.conformance == 'true' && contains(fromJSON(needs.plan.outputs.rerun_jobs || '[\"conformance\"]'), 'conformance') }}";

/// What `./dev land`'s push check may leave to the landing CI run (ER-8, ER-33): the job exists, its step runs the row's own command, and the
/// job runs in every plan (its condition is the plan's `conformance` flag, which `conformance always runs` keeps true, and the list of a run
/// with `since_run`), so a landing run narrowed to its diff still has it and `landing-held` waits for it.
fn landing_home_problems(workflow: &str) -> Vec<String> {
    let doc = &YamlLoader::load_from_str(workflow).unwrap()[0];
    let mut out: Vec<String> = LANDING_CI_HOMES.iter().flat_map(|h| home_problems(doc, h, true)).collect();
    for h in LANDING_CI_HOMES {
        let job = &doc["jobs"][h.job];
        let cond = job["if"].as_str().unwrap_or("");
        if cond != CONFORMANCE_JOB_IF {
            out.push(format!("{}: the job's whole condition changed: {cond:?}", h.job));
        }
        let command = job["steps"]
            .as_vec()
            .and_then(|steps| steps.iter().find(|s| s["name"].as_str() == Some(h.step)))
            .and_then(|s| s["run"].as_str())
            .unwrap_or("");
        if command != "./dev ci run conformance tests --kind test" {
            out.push(format!("{}: step {:?} runs {command:?}, not the row's command", h.job, h.step));
        }
    }
    out
}

#[test]
fn the_rows_land_leaves_to_ci_have_a_job_that_runs_their_command_in_every_plan() {
    assert!(!LANDING_CI_HOMES.is_empty());
    assert_eq!(landing_home_problems(&ci_yml()), Vec::<String>::new());
    assert!(gate_rows::left_to_landing_ci("conformance-tests"));
    // goldens is run by the nightly alone, so land keeps it; the host tests are the slow rows' business.
    for id in ["goldens", "gates-register", "conformance", "tests crates", "member-audits"] {
        assert!(!gate_rows::left_to_landing_ci(id), "{id} would run nowhere");
    }
}

#[test]
fn a_changed_condition_or_command_of_the_conformance_job_is_found() {
    let narrowed = ci_yml().replace(
        "needs.plan.outputs.conformance == 'true' &&",
        "needs.plan.outputs.crates == 'true' &&",
    );
    assert!(!landing_home_problems(&narrowed).is_empty(), "the condition");
    let other = ci_yml().replace("run: ./dev ci run conformance tests", "run: ./dev ci run conformance paddock");
    assert!(!landing_home_problems(&other).is_empty(), "the command");
}

/// `workflow` with `line` (a key of the step) put right after the name of the step `step` of the job `job`, whatever follows the name.
/// Panics when the job has no such step or more than one: a control that changes nothing proves nothing (ER-33).
fn with_step_line(workflow: &str, job: &str, step: &str, line: &str) -> String {
    let (mut in_jobs, mut in_job, mut put) = (false, false, 0);
    let mut out = String::new();
    for l in workflow.lines() {
        out.push_str(l);
        out.push('\n');
        if !l.starts_with([' ', '#']) && !l.is_empty() {
            (in_jobs, in_job) = (l == "jobs:", false);
        } else if in_jobs && l.strip_prefix("  ").is_some_and(|k| !k.starts_with([' ', '#'])) {
            in_job = l.trim() == format!("{job}:");
        } else if in_job && l == format!("      - name: {step}") {
            out.push_str(&format!("        {line}\n"));
            put += 1;
        }
    }
    assert_eq!(put, 1, "job {job:?} has {put} steps named {step:?}");
    out
}

#[test]
#[should_panic(expected = "has 0 steps named")]
fn a_line_for_a_step_that_is_not_in_the_job_is_refused() {
    with_step_line(&ci_yml(), "conformance", "Tests (renamed)", "if: false");
}

/// One control for each way a step can be skipped or red with its job green: the step's own `if:`, `continue-on-error` on the step and on
/// the job. Each is found for the landing home and for a `CI_HOMES` home (the same helper).
#[test]
fn a_step_that_can_be_skipped_or_red_with_a_green_job_is_found() {
    let wf = ci_yml();
    let step_if = with_step_line(&wf, "conformance", "Tests", "if: ${{ false }}");
    assert!(landing_home_problems(&step_if).iter().any(|p| p.contains("own `if:`")), "step if");
    let step_coe = with_step_line(&wf, "conformance", "Tests", "continue-on-error: true");
    assert!(
        landing_home_problems(&step_coe).iter().any(|p| p.contains("`continue-on-error`")),
        "step continue-on-error"
    );
    let job_coe = wf.replacen(
        "  conformance:\n    name: conformance (checks, release scripts)",
        "  conformance:\n    continue-on-error: true\n    name: conformance (checks, release scripts)",
        1,
    );
    assert_ne!(job_coe, wf, "the replacement missed the job");
    assert!(
        landing_home_problems(&job_coe)
            .iter()
            .any(|p| p.contains("job has `continue-on-error`")),
        "job continue-on-error"
    );
    // the same helper reads the host tests' homes
    let crates = with_step_line(&wf, "crate", "Tests (workspace, every feature)", "continue-on-error: true");
    assert!(
        homes_missing(&crates, CI_HOMES).iter().any(|p| p.contains("`continue-on-error`")),
        "CI_HOMES"
    );
}
