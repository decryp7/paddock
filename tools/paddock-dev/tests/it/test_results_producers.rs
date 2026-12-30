//! Every test tool of the family writes the report the results reader needs (user decision 398, ER-33): the nextest `ci` profiles write
//! JUnit. A profile that drops it would leave its job read from the log, which is a fallback and not a pass.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn tracked(pattern_end: &str, under: &[&str]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for dir in under {
        for entry in std::fs::read_dir(repo().join(dir)).unwrap().flatten() {
            let p = entry.path().join(pattern_end);
            if paddock_testkit::path::is_dir(entry.path()) && paddock_testkit::path::is_file(&p) {
                found.push(p);
            }
        }
    }
    found.sort();
    found
}

#[test]
fn every_nextest_ci_profile_writes_junit() {
    let mut files = tracked(".config/nextest.toml", &["apps", "tools"]);
    files.push(repo().join("crates/.config/nextest.toml"));
    assert!(files.len() >= 7, "{files:?}");
    for f in files {
        let doc: toml::Value = toml::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        let path = doc
            .get("profile")
            .and_then(|p| p.get("ci"))
            .and_then(|c| c.get("junit"))
            .and_then(|j| j.get("path"));
        assert_eq!(
            path.and_then(|p| p.as_str()),
            Some("junit.xml"),
            "{}: [profile.ci.junit] path (decision 398)",
            f.display()
        );
    }
}

// The reach of the search that finds these reports (`ci_runs::results_find`): a Cargo workspace's `target` within `TARGET_DEPTH` folders of
// the checkout root and an Angular project's `.angular` within `ANGULAR_DEPTH`. A new app layout that goes deeper would lose its reports
// without a word (the job would read as "no tests"), so these tests say so.
use paddock_dev::ci_runs::results_find::{ANGULAR_DEPTH, TARGET_DEPTH};
use serde_json::Value;

fn root() -> PathBuf {
    repo()
}

/// How many folders deep `folder` is below the root (`.` and empty parts count nothing).
fn depth(folder: &str) -> usize {
    folder.split('/').filter(|c| !c.is_empty() && *c != ".").count()
}

/// The folders whose child (`target`, `.angular`) would lie deeper than `max`.
fn too_deep(folders: &[String], max: usize) -> Vec<String> {
    folders.iter().filter(|f| depth(f) + 1 > max).cloned().collect()
}

fn git_tracked(pattern: &str) -> Vec<String> {
    let out = paddock_proc::command("git")
        .args(["ls-files", pattern])
        .current_dir(root())
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().lines().map(str::to_string).collect()
}

/// The Cargo workspace folder of every app contract (`apps/<app>/paddock.ci.json`, its `cargo` field below the app's folder).
fn cargo_workspaces() -> Vec<String> {
    git_tracked("apps/*/paddock.ci.json")
        .iter()
        .filter_map(|file| {
            let contract: Value = serde_json::from_str(&std::fs::read_to_string(root().join(file)).unwrap()).unwrap();
            let cargo = contract.get("cargo")?.as_str()?;
            let app = Path::new(file).parent()?.to_string_lossy().replace('\\', "/");
            Some(format!("{app}/{cargo}"))
        })
        .collect()
}

/// The folder of every `angular.json` among `files`, less the tests' fixtures and the shared preset.
fn angular_folders(files: &[String]) -> Vec<String> {
    files
        .iter()
        .filter(|f| !f.contains("/tests/") && f.ends_with("/angular.json") || *f == "angular.json")
        .map(|f| f.trim_end_matches("angular.json").trim_end_matches('/').to_string())
        .filter(|f| !f.starts_with("tsconfig"))
        .collect()
}

#[test]
fn every_cargo_workspace_of_a_contract_keeps_its_target_within_the_search() {
    let folders = cargo_workspaces();
    assert!(
        folders.len() >= 5,
        "the test saw {} contracts with a cargo folder: the reader is broken",
        folders.len()
    );
    assert_eq!(
        too_deep(&folders, TARGET_DEPTH),
        Vec::<String>::new(),
        "their `target` lies deeper than ci_runs::results_find::TARGET_DEPTH"
    );
    // Control: a workspace one folder deeper than the reach is found, one at the reach is not.
    let at = "apps/x/src-tauri".to_string();
    assert_eq!(depth(&at) + 1, TARGET_DEPTH);
    assert!(too_deep(std::slice::from_ref(&at), TARGET_DEPTH).is_empty());
    assert_eq!(too_deep(&[format!("{at}/deeper")], TARGET_DEPTH), vec![format!("{at}/deeper")]);
}

#[test]
fn every_angular_project_keeps_its_dot_angular_within_the_search() {
    // Control: the reader finds a project and leaves out what is none. The number of real ones is not asked: they all go (roadmap 1706).
    let files = [
        "angular.json",
        "ui/angular.json",
        "tsconfig/angular.json",
        "tools/x/tests/a/angular.json",
    ]
    .map(String::from);
    assert_eq!(angular_folders(&files), ["", "ui"]);
    let folders = angular_folders(&git_tracked("*angular.json"));
    assert_eq!(
        too_deep(&folders, ANGULAR_DEPTH),
        Vec::<String>::new(),
        "their `.angular` lies deeper than ci_runs::results_find::ANGULAR_DEPTH"
    );
    let at = "apps/x/app".to_string();
    assert!(too_deep(std::slice::from_ref(&at), ANGULAR_DEPTH).is_empty());
    assert_eq!(too_deep(&[format!("{at}/deeper")], ANGULAR_DEPTH).len(), 1);
}
