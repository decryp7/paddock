//! Two classes of workflow bug that only showed on a night's run (nightly 10242 and debrief.yml 10245), held by reading every workflow
//! through the YAML parser (ER-42), not by text matching:
//! - a job that uses a local action (`./.gitea/actions/...`) before any `actions/checkout` step has no `action.yml` to read ("can't find
//!   'action.yml'"), so a local action is never the first thing a job runs;
//! - the run id and the run number are two numbers (ids 10242, numbers 2736): a command that takes `--run <id>` is never given
//!   `github.run_number`, which the API answers with "resource does not exist".
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::path::{Path, PathBuf};
use yaml_rust2::{Yaml, YamlLoader};

pub(crate) fn workflows() -> Vec<(String, String)> {
    let root: PathBuf = crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let dir = root.join(".gitea/workflows");
    let mut out: Vec<(String, String)> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "yml"))
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read_to_string(&p).unwrap(),
            )
        })
        .collect();
    out.sort();
    assert!(out.len() > 5, "the scan found only {} workflows: it is broken", out.len());
    out
}

/// The steps of every job of a workflow text: `(job id, steps)`.
fn jobs(text: &str) -> Vec<(String, Vec<Yaml>)> {
    let doc = &YamlLoader::load_from_str(text).unwrap()[0];
    let mut out = Vec::new();
    if let Some(map) = doc["jobs"].as_hash() {
        for (id, job) in map {
            out.push((id.as_str().unwrap().to_string(), job["steps"].as_vec().cloned().unwrap_or_default()));
        }
    }
    out
}

/// The jobs of `text` that use a local action before any checkout step: `(job id, the action)`.
pub(crate) fn local_action_before_checkout(text: &str) -> Vec<(String, String)> {
    let mut bad = Vec::new();
    for (id, steps) in jobs(text) {
        let mut checked_out = false;
        for s in &steps {
            let uses = s["uses"].as_str().unwrap_or_default();
            if uses.starts_with("actions/checkout@") {
                checked_out = true;
            } else if uses.starts_with("./.gitea/actions/") && !checked_out {
                bad.push((id.clone(), uses.to_string()));
                break;
            }
        }
    }
    bad
}

/// The `run` scripts of `text` that hand `github.run_number` to a `--run` or `--since-run` option.
pub(crate) fn run_number_as_run_id(text: &str) -> Vec<(String, String)> {
    let mut bad = Vec::new();
    for (id, steps) in jobs(text) {
        for s in &steps {
            let Some(run) = s["run"].as_str() else { continue };
            for line in run.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
                let takes_id = line.contains("--run ") || line.contains("--run=") || line.contains("--since-run");
                if takes_id && line.contains("github.run_number") {
                    bad.push((id.clone(), line.to_string()));
                }
            }
        }
    }
    bad
}

#[test]
fn no_job_uses_a_local_action_before_it_has_checked_out_the_tree() {
    let mut bad = Vec::new();
    for (name, text) in workflows() {
        for (job, action) in local_action_before_checkout(&text) {
            bad.push(format!("{name}: job `{job}` uses {action} before an actions/checkout step"));
        }
    }
    assert!(
        bad.is_empty(),
        "a local action is read from the checkout; add the checkout first (nightly-mark, run 10245):\n{}",
        bad.join("\n")
    );
}

#[test]
fn the_control_sees_a_local_action_before_the_checkout_and_passes_one_after_it() {
    let before = "jobs:\n  a:\n    steps:\n      - uses: ./.gitea/actions/cache-report\n      - uses: actions/checkout@v4\n";
    let after = "jobs:\n  a:\n    steps:\n      - uses: actions/checkout@v4\n      - uses: ./.gitea/actions/cache-report\n";
    assert_eq!(
        local_action_before_checkout(before),
        [("a".to_string(), "./.gitea/actions/cache-report".to_string())]
    );
    assert!(local_action_before_checkout(after).is_empty());
}

#[test]
fn no_workflow_gives_a_run_number_to_a_command_that_takes_a_run_id() {
    let mut bad = Vec::new();
    for (name, text) in workflows() {
        for (job, line) in run_number_as_run_id(&text) {
            bad.push(format!("{name}: job `{job}`: {line}"));
        }
    }
    assert!(
        bad.is_empty(),
        "`--run` takes the run id (github.run_id), not the run number (nightly run 10242):\n{}",
        bad.join("\n")
    );
}

#[test]
fn the_control_sees_a_run_number_given_as_a_run_id() {
    let text = "jobs:\n  a:\n    steps:\n      - run: ./dev plan --escapes --run \"${{ github.run_number }}\"\n      - run: ./dev plan --escapes --run \"${{ github.run_id }}\"\n";
    assert_eq!(run_number_as_run_id(text).len(), 1);
}
