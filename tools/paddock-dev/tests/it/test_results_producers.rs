//! Every test tool of the family writes the report the results reader needs (user decision 398, ER-33): the nextest `ci` profiles write
//! JUnit, every app's and the UI workspace's vitest target writes the JSON report the `job-record` action collects, and every Playwright
//! config adds the JSON reporter. A tool whose config drops it would leave its job read from the log, which is a fallback and not a pass.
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
            if p.is_file() {
                found.push(p);
            }
        }
    }
    found.sort();
    found
}

#[test]
fn tree_every_nextest_ci_profile_writes_junit() {
    let mut files = tracked(".config/nextest.toml", &["apps", "tools"]);
    files.push(repo().join("crates/.config/nextest.toml"));
    files.push(repo().join("crates/.config/nextest-demos.toml"));
    // tools/throttle's own tests are not a CI job's results (no `ci` profile there).
    files.retain(|f| !f.starts_with(repo().join("tools/throttle")));
    assert!(files.len() >= 8, "{files:?}");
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

#[test]
fn tree_every_vitest_target_writes_its_json_report_under_the_folder_the_action_collects() {
    let mut files = tracked("app/angular.json", &["apps"]);
    files.push(repo().join("ui/angular.json"));
    let mut targets = 0;
    for f in files {
        let doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        for (name, project) in doc["projects"].as_object().unwrap() {
            let test = &project["architect"]["test"];
            if test["builder"] != "@angular/build:unit-test" {
                continue;
            }
            targets += 1;
            let want = format!(".angular/vitest-results/vitest-{name}.json");
            let found = test["options"]["reporters"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|r| r[0] == "json" && r[1]["outputFile"] == want.as_str());
            assert!(
                found,
                "{} project {name}: reporters must hold [\"json\", {{ \"outputFile\": \"{want}\" }}]",
                f.display()
            );
        }
    }
    assert!(targets >= 7, "{targets} vitest targets found");
}

#[test]
fn tree_every_playwright_config_adds_the_json_results_reporter() {
    let mut files = tracked("app/playwright.config.ts", &["apps"]);
    files.push(repo().join("ui/playwright.config.ts"));
    assert!(files.len() >= 6, "{files:?}");
    for f in files {
        // A TypeScript config has no parser here (ER-42's exception): the call itself is the contract, and `resultsReporters` has its own test.
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(
            text.contains("...resultsReporters()"),
            "{}: reporter must spread resultsReporters() (decision 398)",
            f.display()
        );
    }
}
