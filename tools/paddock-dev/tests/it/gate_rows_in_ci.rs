//! A gate row leaves the required local set (`--set fast`) only when it names a CI job and step that runs the same thing for the same
//! reach (ER-33, ER-42; user decision 550, branch `perf/land-on-ci-verdict`): the slow rows are the host tests CI runs, and a row CI does
//! not run (`text-audits`, `member-audits`, `goldens`, the tests of `tools/throttle` whose macOS branch runs nowhere else) stays local.
//! The homes are read from `.gitea/workflows/ci.yml` through the YAML parser, never a text match.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::gate_rows::{self, CI_HOMES, CiHome};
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
