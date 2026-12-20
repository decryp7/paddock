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

/// The homes of `homes` that `workflow` does not hold: a job key with no step named (`name:`) or used (`uses:`) as the home says.
fn homes_missing(workflow: &str, homes: &[CiHome]) -> Vec<String> {
    let doc = &YamlLoader::load_from_str(workflow).unwrap()[0];
    homes
        .iter()
        .filter(|h| {
            !doc["jobs"][h.job]["steps"].as_vec().is_some_and(|steps| {
                steps
                    .iter()
                    .any(|s| s["name"].as_str() == Some(h.step) || s["uses"].as_str() == Some(h.step))
            })
        })
        .map(|h| format!("{} {}: job {:?}, step {:?}", h.kind, h.workspace, h.job, h.step))
        .collect()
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

/// What `./dev land`'s push check may leave to the landing CI run (ER-8, ER-33): the job exists, its step runs the row's own command, and the
/// job runs in every plan (its condition is the plan's `conformance` flag, which `conformance always runs` keeps true, and the failed-only
/// round list), so a landing run narrowed to its diff still has it and `landing-held` waits for it.
fn landing_home_problems(workflow: &str) -> Vec<String> {
    let doc = &YamlLoader::load_from_str(workflow).unwrap()[0];
    let mut out = homes_missing(workflow, LANDING_CI_HOMES);
    for h in LANDING_CI_HOMES {
        let job = &doc["jobs"][h.job];
        let cond = job["if"].as_str().unwrap_or("");
        if !cond.starts_with("${{ needs.plan.outputs.conformance == 'true' &&") {
            out.push(format!(
                "{}: the job's condition is not the plan's conformance flag: {cond:?}",
                h.job
            ));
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
