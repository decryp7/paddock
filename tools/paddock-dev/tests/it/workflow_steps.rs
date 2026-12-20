//! Two classes of workflow bug that only showed on a night's run (nightly 10242 and debrief.yml 10245), held by reading every workflow
//! through the YAML parser (ER-42), not by text matching:
//! - a job that uses a local action (`./.gitea/actions/...`) before any `actions/checkout` step has no `action.yml` to read ("can't find
//!   'action.yml'"), so a local action is never the first thing a job runs;
//! - the run id and the run number are two numbers (ids 10242, numbers 2736): a command that takes `--run <id>` is never given
//!   `github.run_number`, which the API answers with "resource does not exist".
//!
//! And one of security (ER-54): no step unpacks another job's artifact with an action that lets the archive choose the paths.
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

/// The steps of `text` (a workflow or a shared action) that receive artifacts with an action that unpacks them: an entry or an artifact
/// name with `..` then replaces any file of the job, also the script a later step runs with a credential (shown on 2026-12-20 with the
/// pinned ChristopherHX/gitea-download-artifact). `conformance/ci/receive-artifacts.mjs` takes named entries to paths the caller writes.
fn unpacking_downloads(text: &str) -> usize {
    let doc = &YamlLoader::load_from_str(text).unwrap()[0];
    let action = doc["runs"]["steps"].as_vec().cloned().unwrap_or_default();
    let steps = jobs(text).into_iter().flat_map(|(_, steps)| steps).chain(action);
    let unpacks = |s: &Yaml| {
        let uses = s["uses"].as_str().unwrap_or_default().to_ascii_lowercase();
        uses.contains("download") && uses.contains("artifact")
    };
    steps.filter(unpacks).count()
}

/// The places not converted yet, each with the branch that does it. A place that is converted leaves; none is added.
const UNPACKING: [(&str, usize, &str); 5] = [
    ("app-release.yml", 2, "with the signing job of its own (decision 819 of 2026-12-20)"),
    ("debrief.yml", 1, "with the signing job of its own (decision 819 of 2026-12-20)"),
    (
        "shell-demo-release.yml",
        1,
        "fix/ci-app-legs-token or its follow-up for the release jobs",
    ),
    ("throttle-release.yml", 1, "the follow-up for the release jobs"),
    (
        "workbench-demo-release.yml",
        1,
        "fix/ci-app-legs-token or its follow-up for the release jobs",
    ),
];

#[test]
fn artifacts_are_received_by_name_and_never_unpacked_where_they_like() {
    let mut files = workflows();
    let root: PathBuf = crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    for e in std::fs::read_dir(root.join(".gitea/actions")).unwrap() {
        let p = e.unwrap().path().join("action.yml");
        if p.is_file() {
            files.push((p.display().to_string(), std::fs::read_to_string(&p).unwrap()));
        }
    }
    let found: Vec<(String, usize)> = files
        .iter()
        .map(|(f, t)| (f.clone(), unpacking_downloads(t)))
        .filter(|(_, n)| *n > 0)
        .collect();
    let listed: Vec<(String, usize)> = UNPACKING.iter().map(|(f, n, _)| (f.to_string(), *n)).collect();
    assert_eq!(
        found, listed,
        "use conformance/ci/receive-artifacts.mjs; a converted place leaves the list, and nothing joins it"
    );
}

#[test]
fn the_control_sees_an_unpacking_download_in_a_job_and_in_a_shared_action() {
    let step = "uses: ChristopherHX/gitea-download-artifact@75635f32b4c1c41c4b3d64e8f85210112ed4c9c7";
    assert_eq!(unpacking_downloads(&format!("jobs:\n  a:\n    steps:\n      - {step}\n")), 1);
    assert_eq!(
        unpacking_downloads(&format!(
            "runs:\n  steps:\n    - {step}\n    - uses: actions/download-artifact@v4\n"
        )),
        2
    );
    assert_eq!(
        unpacking_downloads("jobs:\n  a:\n    steps:\n      - uses: ChristopherHX/gitea-upload-artifact@x\n"),
        0
    );
}
