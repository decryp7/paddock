//! C167 (a workflow job that runs the merge-base growth tests checks out the history and names the base ref), ported from the JavaScript
//! host (decision 371): the Rust check against the JavaScript check's answers on fixture trees (the cases of the retired
//! `c167-growth-test-history.test.mjs`, run as `paddock`) and on this tree.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold_as, live_tree_sound, tree_of};

const W: &str = ".gitea/workflows/demo.yml";
const BASE_ENV: &str = "    env:\n      PADDOCK_BASE_REF: ${{ inputs.base || 'origin/main' }}\n";

fn checkout(extra: &str) -> String {
    format!("      - uses: actions/checkout@v4\n        with:\n          persist-credentials: false\n{extra}")
}
fn job(checkout: &str, env: &str, run: &str) -> String {
    format!("name: x\non: push\njobs:\n  gates:\n    runs-on: x\n{env}    steps:\n{checkout}      - name: t\n        run: {run}\n")
}
fn full() -> String {
    checkout("          fetch-depth: 0\n")
}
fn at(case: &str, text: &str) {
    hold_as(case, "C167", tree_of(&[(W, text)]).path(), "paddock");
}

#[test]
fn full_history_and_the_base_ref_on_the_job_or_the_step_pass() {
    at("c167-good", &job(&full(), BASE_ENV, "npm run test:scripts"));
    let step_env = format!(
        "name: x\non: push\njobs:\n  gates:\n    runs-on: x\n    steps:\n{}      - name: t\n        env:\n          PADDOCK_BASE_REF: origin/main\n        run: npm run test:scripts\n",
        full()
    );
    at("c167-step-env", &step_env);
}

#[test]
fn a_one_commit_checkout_no_base_ref_or_no_checkout_is_a_finding() {
    at("c167-shallow", &job(&checkout(""), BASE_ENV, "npm run test:scripts"));
    at(
        "c167-depth-1",
        &job(&checkout("          fetch-depth: 1\n"), BASE_ENV, "npm run test:scripts"),
    );
    at("c167-no-base", &job(&full(), "", "npm run test:scripts"));
    at("c167-both", &job(&checkout(""), "", "npm run test:scripts"));
    at("c167-no-checkout", &job("", BASE_ENV, "npm run test:scripts"));
}

#[test]
fn a_dev_ci_run_phase_runs_the_tests_when_its_contract_says_so() {
    let contract = (
        "ui/paddock.ci.json",
        "{\"scripts\":[\"cd ui\",\"npm run test:scripts\"],\"build\":[\"cd ui\",\"npm run build\"]}",
    );
    for (case, env, run) in [
        ("c167-phase-scripts", "", "./dev ci run ui scripts"),
        ("c167-phase-build", "", "./dev ci run ui build"),
        ("c167-phase-scripts-ok", BASE_ENV, "./dev ci run ui scripts"),
    ] {
        hold_as(case, "C167", tree_of(&[contract, (W, &job(&full(), env, run))]).path(), "paddock");
    }
}

#[test]
fn a_comment_that_names_the_script_is_not_a_run() {
    at(
        "c167-comment",
        &job(&checkout(""), "", "|\n          # npm run test:scripts\n          npm run build"),
    );
}

#[test]
fn no_workflow_or_one_that_does_not_parse_is_check_broken() {
    hold_as("c167-none", "C167", tree_of(&[("README.md", "x")]).path(), "paddock");
    // The message names the reader's own parse error, so only its shape is held (the `yaml` package words it otherwise).
    let got = crate::ported::rust_answer("C167", tree_of(&[(".gitea/workflows/a.yml", "jobs: [\n")]).path(), "paddock");
    let f = got["findings"].as_array().unwrap();
    assert_eq!(f.len(), 1, "{got}");
    assert_eq!(f[0]["unwaivable"], true);
    assert!(
        f[0]["message"]
            .as_str()
            .unwrap()
            .starts_with("check broken: the workflow does not parse (")
    );
}

#[cfg(unix)]
#[test]
fn a_contract_it_cannot_read_is_not_measured() {
    crate::ported::blind_as(
        "c167-blind-contract",
        "C167",
        &[
            ("ui/paddock.ci.json", "{\"scripts\":[\"npm run test:scripts\"]}"),
            (W, &job(&full(), "", "./dev ci run ui scripts")),
        ],
        "ui/paddock.ci.json",
        "the JavaScript check took an unreadable contract for a missing one and passed the job",
        "paddock",
    );
}

#[test]
fn live_c167_tree_run_is_sound() {
    live_tree_sound("C167");
}
