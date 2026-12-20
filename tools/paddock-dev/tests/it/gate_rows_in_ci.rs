//! A gate row leaves the required local set (`--set fast`) only when it names a CI job and step that runs the same thing for the same
//! reach (ER-33, ER-42; user decision 550, branch `perf/land-on-ci-verdict`): the slow rows are the host tests CI runs, and a row CI does
//! not run (`text-audits`, `member-audits`, `goldens`, the tests of `tools/throttle` whose macOS branch runs nowhere else) stays local.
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
    // CI runs nothing for these (an inactive app's tests, the audits, the generators, throttle's macOS branch): they stay required locally.
    for id in [
        "tests tools/throttle",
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

/// The whole condition of the `conformance` job: the plan's flag (always true, `conformance always runs`) and the failed-only round list.
const CONFORMANCE_JOB_IF: &str = "${{ needs.plan.outputs.conformance == 'true' && contains(fromJSON(needs.plan.outputs.rerun_jobs || '[\"conformance\"]'), 'conformance') }}";

/// What `./dev land`'s push check may leave to the landing CI run (ER-8, ER-33): the job exists, its step runs the row's own command, and the
/// job runs in every plan (its condition is the plan's `conformance` flag, which `conformance always runs` keeps true, and the failed-only
/// round list), so a landing run narrowed to its diff still has it and `landing-held` waits for it.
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
        if command != "./dev ci run conformance tests" {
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

/// One control for each way a step can be skipped or red with its job green: the step's own `if:`, `continue-on-error` on the step and on
/// the job. Each is found for the landing home and for a `CI_HOMES` home (the same helper).
#[test]
fn a_step_that_can_be_skipped_or_red_with_a_green_job_is_found() {
    let wf = ci_yml();
    let step_if = wf.replacen(
        "      - name: Tests\n        run: ./dev ci run conformance tests",
        "      - name: Tests\n        if: ${{ false }}\n        run: ./dev ci run conformance tests",
        1,
    );
    assert_ne!(step_if, wf, "the replacement missed the step");
    assert!(landing_home_problems(&step_if).iter().any(|p| p.contains("own `if:`")), "step if");
    let step_coe = wf.replacen(
        "      - name: Tests\n        run: ./dev ci run conformance tests",
        "      - name: Tests\n        continue-on-error: true\n        run: ./dev ci run conformance tests",
        1,
    );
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
    let crates = wf.replacen(
        "      - name: Tests (workspace, every feature)\n",
        "      - name: Tests (workspace, every feature)\n        continue-on-error: true\n",
        1,
    );
    assert_ne!(crates, wf, "the replacement missed the crates step");
    assert!(
        homes_missing(&crates, CI_HOMES).iter().any(|p| p.contains("`continue-on-error`")),
        "CI_HOMES"
    );
}

/// The conditions of the host tests' homes as ci.yml has them today: `(job, step, the job's `if:`, the step's `if:`)`. A changed condition is a change of what
/// a landing's green job covers, so it is compared exactly and a person reads the new text (ER-33). The crates step skips on Linux for
/// `os_full`, a release and a tag, where the coverage job runs the same tests under llvm-cov; `--landing` refuses `os_full=true`
/// (`cmd::ci::dispatch::landing_input_refused`).
const HOME_CONDITIONS: &[(&str, &str, &str, &str)] = &[
    (
        "crate",
        "Tests (workspace, every feature)",
        "${{ needs.plan.outputs.crates == 'true' && contains(fromJSON(needs.plan.outputs.rerun_jobs || '[\"crate\"]'), 'crate') }}",
        "${{ !cancelled() && env.PADDOCK_JOB_ABORTED != '1' && (runner.os != 'Linux' || !(inputs.os_full == true || inputs.os_full == 'true' || github.event.inputs.os_full == 'true' || inputs.release == true || startsWith(github.ref, 'refs/tags/'))) }}",
    ),
    (
        "paddock-dev",
        "Tests",
        "${{ needs.plan.outputs.paddock_dev == 'true' && contains(fromJSON(needs.plan.outputs.rerun_jobs || '[\"paddock-dev\"]'), 'paddock-dev') }}",
        "${{ !cancelled() && env.PADDOCK_JOB_ABORTED != '1' }}",
    ),
    (
        "app",
        "./.gitea/actions/app-gates",
        "${{ needs.plan.outputs.any_app == 'true' && contains(fromJSON(needs.plan.outputs.rerun_jobs || '[\"app\"]'), 'app') }}",
        "",
    ),
];

fn conditions_of(workflow: &str, job: &str, step: &str) -> (String, String) {
    let doc = &YamlLoader::load_from_str(workflow).unwrap()[0];
    let j = &doc["jobs"][job];
    let s = j["steps"]
        .as_vec()
        .unwrap()
        .iter()
        .find(|s| s["name"].as_str() == Some(step))
        .unwrap();
    (
        j["if"].as_str().unwrap_or("").to_string(),
        s["if"].as_str().unwrap_or("").to_string(),
    )
}

#[test]
fn the_host_tests_homes_keep_their_known_conditions_exactly() {
    for (job, step, job_if, step_if) in HOME_CONDITIONS {
        assert!(CI_HOMES.iter().any(|h| h.job == *job && h.step == *step), "{job}/{step} is no home");
        assert_eq!(
            conditions_of(&ci_yml(), job, step),
            (job_if.to_string(), step_if.to_string()),
            "{job}/{step}"
        );
    }
    // the control: a widened step condition is found
    let widened = ci_yml().replace("env.PADDOCK_JOB_ABORTED != '1' }}", "env.PADDOCK_JOB_ABORTED != '1' || true }}");
    assert_ne!(
        conditions_of(&widened, "paddock-dev", "Tests"),
        ("${{ needs.plan.outputs.paddock_dev == 'true' && contains(fromJSON(needs.plan.outputs.rerun_jobs || '[\"paddock-dev\"]'), 'paddock-dev') }}".into(),
         "${{ !cancelled() && env.PADDOCK_JOB_ABORTED != '1' }}".into())
    );
}
