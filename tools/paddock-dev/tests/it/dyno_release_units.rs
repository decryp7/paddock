//! Dyno's `linux-units` job of `dyno-release.yml` skips itself where there is no systemd user manager (user decisions 159, 2026-11-29, and
//! 293, 2026-12-07: no CI container has one), by reading the plan job's probe output in its `if:`, so it shows as skipped, never green or
//! red, and neither the installers verdict nor the release counts it. The by-hand Linux check is step 2c of apps/dyno/docs/releasing.md. This is the contract of the job in the
//! workflow, read through the YAML parser (ER-42), with a positive control that a workflow breaking it is seen (ER-33).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use yaml_rust2::{Yaml, YamlLoader};

const JOB: &str = "linux-units";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().to_path_buf()
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(root().join(rel)).unwrap().replace("\r\n", "\n")
}

/// The jobs that name `JOB` in their `needs`. The job that makes the run's page names every job, and its own result counts nowhere
/// (`continue-on-error`): it is left out, as long as it says so.
fn counted_by(workflow: &str) -> Vec<String> {
    let doc = &YamlLoader::load_from_str(workflow).unwrap()[0];
    let Yaml::Hash(jobs) = &doc["jobs"] else { panic!("no jobs") };
    let mut out = Vec::new();
    for (id, job) in jobs {
        let id = id.as_str().unwrap();
        if job["uses"].as_str() == Some("./.gitea/workflows/run-page.yml") && job["continue-on-error"].as_bool() == Some(true) {
            continue;
        }
        let needs = match &job["needs"] {
            Yaml::String(s) => vec![s.as_str()],
            Yaml::Array(a) => a.iter().filter_map(Yaml::as_str).collect(),
            _ => vec![],
        };
        if needs.contains(&JOB) {
            out.push(id.to_string());
        }
    }
    out
}

fn has_job(workflow: &str) -> bool {
    let doc = &YamlLoader::load_from_str(workflow).unwrap()[0];
    !doc["jobs"][JOB].is_badvalue()
}

#[test]
fn nothing_needs_the_units_job_so_it_cannot_fail_the_verdict_or_the_release() {
    let wf = read(".gitea/workflows/dyno-release.yml");
    assert!(has_job(&wf), "a positive control: the workflow still has the {JOB} job");
    assert_eq!(
        counted_by(&wf),
        Vec::<String>::new(),
        "no job (the verdict, the release) needs {JOB}"
    );
    assert!(!wf.contains(&format!("needs.{JOB}.")), "no job reads the result of {JOB}");
    let doc = &YamlLoader::load_from_str(&wf).unwrap()[0];
    assert!(
        doc["jobs"][JOB]["continue-on-error"].is_badvalue(),
        "no `continue-on-error` (rule 113, user decision 288): the tool ends 0 for a finding and red (7) when it \
         could not run, so a broken check is not hidden"
    );
    // User decision 293: the job skips itself where there is no systemd manager: its `if:` reads the probe job's output.
    let cond = doc["jobs"][JOB]["if"].as_str().unwrap_or("");
    assert!(
        cond.contains("needs.plan.outputs.manager == 'true'"),
        "the job's own `if:` reads the probe: {cond}"
    );
    assert!(
        !doc["jobs"]["plan"]["outputs"]["manager"].is_badvalue(),
        "the plan job exposes `manager`, set by its probe step"
    );
    let steps = doc["jobs"]["plan"]["steps"].as_vec().unwrap();
    let probe = steps.iter().find(|s| s["id"].as_str() == Some("units")).expect("the probe step");
    assert!(probe["run"].as_str().unwrap_or("").contains("ci dyno-linux-units --probe"));
}

/// Positive control (ER-33): a workflow whose verdict waits for the job is seen.
#[test]
fn a_verdict_that_needs_the_units_job_is_seen() {
    let bad = "jobs:\n  linux-units:\n    runs-on: x\n  verdict:\n    needs: [plan, linux-units]\n    runs-on: x\n";
    assert_eq!(counted_by(bad), ["verdict"]);
    let page = "jobs:\n  run-page:\n    needs: [linux-units]\n    continue-on-error: true\n    uses: ./.gitea/workflows/run-page.yml\n";
    assert_eq!(counted_by(page), [""; 0]);
    assert_eq!(
        counted_by(&page.replace("true", "false")),
        ["run-page"],
        "a page job whose result counts"
    );
}
