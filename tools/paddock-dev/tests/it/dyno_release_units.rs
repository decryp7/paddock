//! Dyno's `linux-units` job of `dyno-release.yml` is NOT MEASURED BY DESIGN (user decision 159, 2026-11-29): no CI container has a
//! systemd user manager, so the job says `not measured` as a notice and never goes red, and neither the installers verdict nor the
//! release counts it. The by-hand Linux check is a step of apps/dyno/docs/releasing.md. This is the contract of the job in the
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

/// The jobs that name `JOB` in their `needs`.
fn counted_by(workflow: &str) -> Vec<String> {
    let doc = &YamlLoader::load_from_str(workflow).unwrap()[0];
    let Yaml::Hash(jobs) = &doc["jobs"] else { panic!("no jobs") };
    let mut out = Vec::new();
    for (id, job) in jobs {
        let id = id.as_str().unwrap();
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
    assert_eq!(
        doc["jobs"][JOB]["continue-on-error"].as_bool(),
        Some(true),
        "its own failure does not fail the run"
    );
}

/// Positive control (ER-33): a workflow whose verdict waits for the job is seen.
#[test]
fn a_verdict_that_needs_the_units_job_is_seen() {
    let bad = "jobs:\n  linux-units:\n    runs-on: x\n  verdict:\n    needs: [plan, linux-units]\n    runs-on: x\n";
    assert_eq!(counted_by(bad), ["verdict"]);
}

#[test]
fn the_release_checklist_has_the_by_hand_linux_check_with_its_command() {
    let doc = read("apps/dyno/docs/releasing.md");
    assert!(doc.contains("decision 159"), "the checklist names the decision");
    assert!(
        doc.contains("cargo test -p dyno-agent --test bench_units -- --ignored --test-threads=1"),
        "the checklist gives the command to run by hand on a Linux machine with a user session"
    );
}
