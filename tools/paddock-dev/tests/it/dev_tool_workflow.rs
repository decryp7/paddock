//! `dev-tool.yml` (ADR 0022 R0b) publishes the tool for every kind of runner CI uses, and its push filter covers the tool's inputs:
//! a runner kind added to a CI workflow without a published binary would build the tool on every run, silently.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::input_hash::parse_inputs;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const LABELS: [&str; 3] = ["ubuntu-latest", "windows-latest", "macos-latest"];

fn repo_root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

/// The runner labels a workflow names on `runs-on:` and `os:` lines (comments are skipped).
fn runner_labels(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for line in text.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
        if line.contains("runs-on:") || line.starts_with("os:") || line.starts_with("- os:") {
            let code = line.split('#').next().unwrap();
            found.extend(LABELS.iter().filter(|l| code.contains(*l)).map(|l| l.to_string()));
        }
    }
    found
}

#[test]
fn the_publish_workflow_covers_every_runner_kind_ci_runs_on() {
    let dir = repo_root().join(".gitea/workflows");
    let publish = std::fs::read_to_string(dir.join("dev-tool.yml")).unwrap();
    let published = runner_labels(&publish);
    let mut used = BTreeSet::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let p = entry.unwrap().path();
        if p.extension().is_some_and(|e| e == "yml") && p.file_name().unwrap() != "dev-tool.yml" {
            used.extend(runner_labels(&std::fs::read_to_string(&p).unwrap()));
        }
    }
    assert!(!used.is_empty(), "no runner labels found in .gitea/workflows: the scan is broken");
    assert_eq!(
        published, used,
        "dev-tool.yml must publish for exactly the runner kinds the other workflows use"
    );
}

#[test]
fn the_publish_workflow_runs_when_an_input_of_the_tool_changes() {
    let root = repo_root();
    let publish = std::fs::read_to_string(root.join(".gitea/workflows/dev-tool.yml")).unwrap();
    let paths: Vec<String> = publish
        .lines()
        .skip_while(|l| l.trim() != "paths:")
        .skip(1)
        .map_while(|l| l.trim().strip_prefix("- ").map(|p| p.trim().to_string()))
        .collect();
    assert!(!paths.is_empty(), "no push paths found in dev-tool.yml");
    let inputs = std::fs::read_to_string(root.join("tools/paddock-dev/inputs.txt")).unwrap();
    for input in parse_inputs(&inputs).unwrap() {
        let covered = paths.iter().any(|p| {
            let base = p.trim_end_matches("/**");
            input == base || input.starts_with(&format!("{base}/"))
        });
        assert!(
            covered,
            "{input} is an input of the tool but not a push path of dev-tool.yml ({paths:?})"
        );
    }
    assert!(
        publish.contains("workflow_dispatch:") && publish.contains("schedule:"),
        "manual and nightly runs are part of the contract"
    );
}

/// ci.yml hands the CI tier to every job on a branch or train and to no job on `main` or a tag, and no other workflow names it: the
/// tier is read by non-`main` jobs only (ADR NEW-dev-binary-per-hash, decision 3; `dev-tool.yml` never reads it).
#[test]
fn only_ci_ymls_non_main_runs_are_given_the_ci_tier() {
    use paddock_ci_config::expr::{Val, eval};
    let dir = repo_root().join(".gitea/workflows");
    let ci = std::fs::read_to_string(dir.join("ci.yml")).unwrap().replace("\r\n", "\n");
    let doc = paddock_ci_config::yaml::parse(&ci).unwrap();
    let value = doc
        .get("env")
        .and_then(|e| e.get_text("PADDOCK_DEV_CI_PACKAGES"))
        .expect("ci.yml's workflow-level env sets PADDOCK_DEV_CI_PACKAGES");
    let inner = value
        .trim()
        .strip_prefix("${{")
        .and_then(|v| v.strip_suffix("}}"))
        .expect("an expression");
    let answer = |git_ref: &str| {
        let lookup = |name: &str| {
            if name == "github.ref" {
                Val::Str(git_ref.to_string())
            } else {
                Val::Unknown
            }
        };
        match eval(inner, &lookup).0 {
            Val::Str(s) => s,
            other => panic!("{git_ref}: {other:?}"),
        }
    };
    assert_eq!(answer("refs/heads/main"), "", "main reads the main store only");
    assert_eq!(answer("refs/tags/v1.2.3"), "", "a tag reads the main store only");
    for r in ["refs/heads/train/2026-11-29-a", "refs/heads/feat/x", "refs/heads/trial/x"] {
        assert_eq!(
            answer(r),
            "https://dev.decryptology.net/api/packages/paddock-build-ci/generic",
            "{r}"
        );
    }
    for entry in std::fs::read_dir(&dir).unwrap() {
        let p = entry.unwrap().path();
        if p.extension().is_some_and(|e| e == "yml") && p.file_name().unwrap() != "ci.yml" {
            let text = std::fs::read_to_string(&p).unwrap();
            assert!(
                !text.contains("PADDOCK_DEV_CI_PACKAGES"),
                "{} names the CI tier: only ci.yml hands it out",
                p.display()
            );
        }
    }
}
