//! The push gate leaves the real-browser tests of `crates/` to CI when no test browser is given (`pre_push::exec::BROWSER_GROUP`). That
//! rests on CI running them on every OS and failing without the browser, so this holds ci.yml, the crates' nextest group and the two
//! names together, through the YAML and TOML parsers (ER-42).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::pre_push::exec::{BROWSER_GROUP, BROWSER_WORKSPACE};
use yaml_rust2::{Yaml, YamlLoader};

/// What is wrong with ci.yml's `crate` job for the claim; empty when it holds.
fn problems(text: &str) -> Vec<String> {
    let doc = &YamlLoader::load_from_str(text).unwrap()[0];
    let job = &doc["jobs"]["crate"];
    let steps = job["steps"].as_vec().cloned().unwrap_or_default();
    let mut p = Vec::new();
    let runs = |s: &&Yaml| s["run"].as_str().is_some_and(|r| r.contains("cargo nextest run"));
    match steps.iter().find(runs) {
        None => p.push("no step of the job runs `cargo nextest run`".to_string()),
        Some(s) => {
            if s["env"]["PADDOCK_REQUIRE_TEST_BROWSER"].as_str() != Some("1") {
                p.push("the test step does not set PADDOCK_REQUIRE_TEST_BROWSER: a missing browser would pass".into());
            }
            if s["continue-on-error"].as_bool() == Some(true) {
                p.push("the test step may fail without failing the job".into());
            }
        }
    }
    let installs = |s: &Yaml| {
        s["uses"].as_str() == Some("./.gitea/actions/install-test-browser")
            && s["if"].as_str().is_some_and(|c| c.contains("runner.os != 'Linux'"))
    };
    if !steps.iter().any(installs) {
        p.push("no step installs the test browser on macOS and Windows".into());
    }
    if !job["container"].as_str().is_some_and(|c| c.contains("paddock-ci")) {
        p.push("the Linux leg does not run in the image that holds the browser".into());
    }
    p
}

fn ci() -> String {
    crate::workflow_steps::workflows()
        .into_iter()
        .find(|(name, _)| name == "ci.yml")
        .expect("ci.yml")
        .1
}

#[test]
fn ci_runs_the_browser_tests_the_push_gate_leaves_to_it_and_fails_without_a_browser() {
    assert_eq!(problems(&ci()), Vec::<String>::new());
}

/// The control: without the variable, or without the install step, the claim is refused.
#[test]
fn a_ci_that_would_pass_without_a_browser_is_seen() {
    let text = ci();
    let loose = text.replace("PADDOCK_REQUIRE_TEST_BROWSER: \"1\"", "PADDOCK_REQUIRE_TEST_BROWSER: \"\"");
    let none = text.replace("uses: ./.gitea/actions/install-test-browser", "uses: ./.gitea/actions/build-jobs");
    assert!(loose != text && none != text, "the control changed nothing");
    assert_eq!(problems(&loose).len(), 1, "{:?}", problems(&loose));
    assert_eq!(problems(&none).len(), 1, "{:?}", problems(&none));
}

/// The one place that says which tests need the browser: the group of the workspace's nextest configuration.
#[test]
fn the_browser_group_is_declared_in_the_workspace_the_gate_names() {
    let root = crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let text = std::fs::read_to_string(root.join(BROWSER_WORKSPACE).join(".config/nextest.toml")).unwrap();
    let doc: toml::Value = toml::from_str(&text).unwrap();
    assert!(doc["test-groups"].get(BROWSER_GROUP).is_some(), "no test group {BROWSER_GROUP}");
    let placed = doc["profile"]["default"]["overrides"].as_array().unwrap().iter().any(|o| {
        o.get("test-group").and_then(toml::Value::as_str) == Some(BROWSER_GROUP)
            && o.get("filter")
                .and_then(toml::Value::as_str)
                .is_some_and(|f| f.contains("package(paddock-chromium)"))
    });
    assert!(placed, "no override puts paddock-chromium's tests in {BROWSER_GROUP}");
}
