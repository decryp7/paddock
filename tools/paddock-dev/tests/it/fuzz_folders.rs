//! Every fuzz target of the repository runs somewhere (roadmap 2040). Dyno's three stood in no workflow for months, and nothing said so.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::workflow_steps::{parse, root, workflows};
use paddock_dev::active_apps::ActiveApps;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use yaml_rust2::Yaml;

/// The targets of each fuzz folder: a tracked `Cargo.toml` that cargo-fuzz calls its own.
fn folders(root: &Path) -> BTreeMap<String, Vec<String>> {
    let listed = paddock_dev::git_env::git()
        .args(["ls-files", "-z", "--", "*Cargo.toml"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(listed.status.success(), "git ls-files: {}", String::from_utf8_lossy(&listed.stderr));
    let mut out = BTreeMap::new();
    for file in String::from_utf8(listed.stdout).unwrap().split('\0') {
        let Some(dir) = file.strip_suffix("/Cargo.toml") else { continue };
        let manifest: toml::Table = std::fs::read_to_string(root.join(file)).unwrap().parse().unwrap();
        let of_fuzz = |t: &toml::Table| t.get("package")?.get("metadata")?.get("cargo-fuzz")?.as_bool();
        if of_fuzz(&manifest) == Some(true) {
            let bins = manifest["bin"].as_array().unwrap();
            out.insert(
                dir.to_string(),
                bins.iter().map(|b| b["name"].as_str().unwrap().to_string()).collect(),
            );
        }
    }
    out
}

/// The texts of a job. Its comments are not among them.
fn texts(y: &Yaml, out: &mut Vec<String>) {
    match y {
        Yaml::String(s) => out.push(s.clone()),
        Yaml::Array(a) => a.iter().for_each(|v| texts(v, out)),
        Yaml::Hash(h) => h.values().for_each(|v| texts(v, out)),
        _ => {}
    }
}

/// The targets, as `<folder> <target>`, that no single job names together with their folder.
fn unnamed(folders: &BTreeMap<String, Vec<String>>, workflows: &[(String, String)], active: &BTreeSet<String>) -> Vec<String> {
    let mut jobs = Vec::new();
    for (_, text) in workflows {
        for job in parse(text)["jobs"].as_hash().unwrap().values() {
            let mut found = Vec::new();
            texts(job, &mut found);
            jobs.push(found);
        }
    }
    let names =
        |job: &[String], of_word: &dyn Fn(char) -> bool, is: &dyn Fn(&str) -> bool| job.iter().any(|t| t.split(|c| !of_word(c)).any(is));
    let mut out = Vec::new();
    for (dir, targets) in folders {
        let app = dir.strip_prefix("apps/").and_then(|d| d.split('/').next());
        if app.is_some_and(|a| !active.contains(a)) {
            continue;
        }
        let below = format!("{dir}/");
        for target in targets {
            let named = jobs.iter().any(|job| {
                names(job, &|c| c.is_alphanumeric() || "_-./".contains(c), &|w| {
                    w == dir || w.starts_with(&below)
                }) && names(job, &|c| c.is_alphanumeric() || "_-".contains(c), &|w| w == target)
            });
            if !named {
                out.push(format!("{dir} {target}"));
            }
        }
    }
    out
}

#[test]
fn every_fuzz_target_runs_in_a_workflow_or_belongs_to_an_inactive_app() {
    let root = root();
    let (folders, workflows) = (folders(&root), workflows());
    assert!(folders.len() > 5, "the scan found only {folders:?}: it is broken");
    let active = ActiveApps::load(&root).unwrap().active;
    assert_eq!(
        unnamed(&folders, &workflows, &active),
        Vec::<String>::new(),
        "no job runs these fuzz targets. Next: call app-fuzz.yml for the folder, in nightly.yml for a crate and in weekly-apps.yml for an app, or add the target to its `shards`"
    );
    // The control, on the same files: an app that is active counts, one that is not doesn't, and a comment names nothing.
    let without: Vec<(String, String)> = workflows
        .iter()
        .map(|(name, text)| {
            (
                name.clone(),
                text.replace("fuzz-dir: ", "# fuzz-dir: ").replace("apps/debrief/fuzz", "elsewhere"),
            )
        })
        .collect();
    let all: usize = folders.values().map(Vec::len).sum();
    let every = folders
        .keys()
        .filter_map(|d| d.strip_prefix("apps/")?.split('/').next().map(String::from))
        .collect();
    assert_eq!(unnamed(&folders, &without, &every).len(), all);
    let of_apps: usize = folders.iter().filter(|(d, _)| d.starts_with("apps/")).map(|(_, t)| t.len()).sum();
    assert_eq!(unnamed(&folders, &without, &BTreeSet::new()).len(), all - of_apps);
}

#[test]
fn a_target_that_its_folders_job_leaves_out_is_named() {
    let folders = BTreeMap::from([("crates/a/fuzz".to_string(), vec!["one".to_string(), "two".to_string()])]);
    let job = |dir: &str, targets: &str| {
        let text = format!("jobs:\n  f:\n    with:\n      fuzz-dir: {dir}\n      shards: '[{{\"shard\":1,\"targets\":\"{targets}\"}}]'\n");
        ("n.yml".to_string(), text)
    };
    let asked = |w: &[(String, String)]| unnamed(&folders, w, &BTreeSet::new());
    assert_eq!(asked(&[job("crates/a/fuzz", "one two")]), Vec::<String>::new());
    assert_eq!(asked(&[job("crates/a/fuzz", "one two-more")]), ["crates/a/fuzz two"]);
    // Another folder's job has a target of that name.
    assert_eq!(
        asked(&[job("crates/a/fuzz", "one"), job("crates/a/fuzz2", "two")]),
        ["crates/a/fuzz two"]
    );
}
