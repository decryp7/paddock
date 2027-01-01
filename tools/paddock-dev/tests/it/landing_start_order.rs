//! What a landing starts first on the Windows PC, and what it does not do there at all (roadmap 1935).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::workflow_steps::{parse, root, workflows};
use regex::Regex;
use std::path::Path;
use yaml_rust2::Yaml;

fn ci() -> String {
    let found = workflows().into_iter().find(|(name, _)| name == "ci.yml");
    found.expect("ci.yml is there").1
}

/// The jobs with a Windows leg that stand before the apps' job, which is to be the first: a runner takes waiting jobs in the order of the file.
fn before_the_apps(text: &str) -> Vec<String> {
    let doc = parse(text);
    let jobs: Vec<&str> = doc["jobs"].as_hash().unwrap().keys().filter_map(Yaml::as_str).collect();
    let app = jobs.iter().position(|j| *j == "app").expect("the apps have a job");
    let others = ["paddock-dev", "kit", "crate"].map(|o| (o, jobs.iter().position(|j| *j == o)));
    let before = others.into_iter().filter(|(_, at)| at.expect("the job is there") < app);
    before.map(|(job, _)| job.to_string()).collect()
}

#[test]
fn the_apps_job_stands_before_the_other_jobs_with_a_windows_leg() {
    assert_eq!(before_the_apps(&ci()), Vec::<String>::new());
    let late = "jobs:\n  kit: {}\n  app: {}\n  paddock-dev: {}\n  crate: {}\n";
    assert_eq!(before_the_apps(late), ["kit"], "the control");
}

/// The steps that check the format and may run on more than Linux, as `job: step`, and how many such checks there are.
fn format_off_linux(text: &str) -> (Vec<String>, usize) {
    let doc = parse(text);
    let (mut off, mut all) = (Vec::new(), 0);
    for (name, job) in doc["jobs"].as_hash().unwrap() {
        let only_linux = job["runs-on"].as_str() == Some("ubuntu-latest");
        for step in job["steps"].as_vec().into_iter().flatten() {
            let Some(run) = step["run"].as_str().filter(|r| r.split_whitespace().any(|w| w == "fmt")) else {
                continue;
            };
            all += 1;
            if !only_linux && !step["if"].as_str().is_some_and(|i| i.contains("&& runner.os == 'Linux' &&")) {
                off.push(format!("{}: {run}", name.as_str().unwrap_or("?")));
            }
        }
    }
    (off, all)
}

#[test]
fn the_format_is_checked_once_and_on_linux() {
    let real = ci();
    let (off, all) = format_off_linux(&real);
    assert_eq!(off, Vec::<String>::new());
    assert!(all >= 3, "the tool, the kit and the crates are checked: {all}");
    let broken = real.replace("runner.os == 'Linux' && !matrix.filter", "!matrix.filter");
    assert_ne!(broken, real);
    assert_eq!(format_off_linux(&broken).0.len(), 2, "the control");
}

/// What a filter with `priority` names and the workspace doesn't have. A clause in a form that this reader doesn't know is an error too:
/// nextest itself says nothing about a name that is gone.
fn gone(filter: &str, sources: &[String], packages: &[String]) -> Vec<String> {
    let clause = Regex::new(r"(\w+)\(([^)]*)\)").unwrap();
    let mut out = Vec::new();
    for c in clause.captures_iter(filter) {
        let here = match (&c[1], c[2].strip_prefix('=')) {
            ("test", Some(path)) => {
                let function = format!("fn {}(", path.rsplit("::").next().unwrap_or(path));
                sources.iter().any(|s| s.contains(&function))
            }
            ("package", Some(name)) => packages.iter().any(|p| p == name),
            ("binary", Some("it")) => true,
            _ => false,
        };
        if !here {
            out.push(c[0].to_string());
        }
    }
    out
}

fn rust_files(dir: &Path, out: &mut Vec<String>, packages: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if entry.file_type().unwrap().is_dir() && name != "target" && name != "node_modules" && !name.starts_with('.') {
            rust_files(&path, out, packages);
        } else if name.ends_with(".rs") {
            out.push(std::fs::read_to_string(&path).unwrap());
        } else if name == "Cargo.toml" {
            let doc: toml::Table = std::fs::read_to_string(&path).unwrap().parse().unwrap();
            packages.extend(doc.get("package").and_then(|p| p["name"].as_str()).map(str::to_string));
        }
    }
}

/// A test that is renamed would start late again, and nobody would see it.
#[test]
fn each_test_that_is_to_start_first_is_there() {
    let mut named = 0;
    for workspace in ["tools/paddock-dev", "kit", "apps/dyno"] {
        let folder = root().join(workspace);
        let text = std::fs::read_to_string(folder.join(".config/nextest.toml")).unwrap();
        let doc: toml::Table = text.parse().unwrap();
        let overrides = doc["profile"]["default"]["overrides"].as_array().unwrap();
        let (mut sources, mut packages) = (Vec::new(), Vec::new());
        rust_files(&folder, &mut sources, &mut packages);
        // The two cost classes are held by `test_cost`.
        let first = overrides
            .iter()
            .filter(|o| o.get("priority").is_some() && o.get("test-group").is_none());
        for filter in first.map(|o| o["filter"].as_str().unwrap()) {
            named += 1;
            assert_eq!(
                gone(filter, &sources, &packages),
                Vec::<String>::new(),
                "{workspace}/.config/nextest.toml"
            );
            assert_eq!(
                gone(&filter.replace("(=", "(=not_"), &sources, &packages).len(),
                filter.matches("(=").count(),
                "the control"
            );
        }
    }
    assert!(named >= 3, "{named} filters were looked at");
}
