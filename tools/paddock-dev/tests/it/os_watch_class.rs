//! The `os_watch_` test class of the crates workspace (ADR NEW-watcher-tests, WP-3): paddock-watch's real-OS smoke tests take turns
//! (one thread, the `os-watch` nextest group) and are selected by the test function's name, in the default profile of
//! `crates/.config/nextest.toml` so `ci` and the push gate inherit it. Read with the TOML parser (ER-42); the controls feed it the
//! same file without the group, without the override, with two threads and with another filter, and each goes red (ER-33).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

/// The filterset of the class: the test function's name starts with `os_watch_`.
const FILTER: &str = "test(/(^|::)os_watch_[^:]*$/)";

/// What is wrong with the class in a nextest.toml's text: nothing when the group and its override are in place.
fn problems(config: &str) -> Vec<String> {
    let doc: toml::Table = config.parse().expect("the nextest configuration parses");
    let mut out = Vec::new();
    let threads = doc
        .get("test-groups")
        .and_then(|g| g.get("os-watch"))
        .and_then(|g| g.get("max-threads"))
        .and_then(toml::Value::as_integer);
    if threads != Some(1) {
        out.push(format!("the os-watch group runs {threads:?} tests at a time, not 1"));
    }
    let in_group = doc
        .get("profile")
        .and_then(|p| p.get("default"))
        .and_then(|p| p.get("overrides"))
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .any(|o| {
            o.get("filter").and_then(toml::Value::as_str) == Some(FILTER)
                && o.get("test-group").and_then(toml::Value::as_str) == Some("os-watch")
        });
    if !in_group {
        out.push(format!("no default-profile override puts {FILTER} in the os-watch group"));
    }
    out
}

fn crates_config() -> String {
    let root = crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    std::fs::read_to_string(root.join("crates/.config/nextest.toml")).unwrap()
}

#[test]
fn the_os_watch_tests_of_the_crates_workspace_run_one_at_a_time_in_the_os_watch_group() {
    assert_eq!(problems(&crates_config()), Vec::<String>::new());
}

/// The positive control: the check sees each way the class can be lost.
#[test]
fn the_os_watch_check_goes_red_without_the_group_its_override_or_with_a_second_thread() {
    let text = crates_config();
    let group = "os-watch = { max-threads = 1 }";
    assert!(text.contains(group), "the control edits the group's line");
    assert!(
        problems(&text.replace(group, ""))
            .iter()
            .any(|p| p.contains("os-watch group runs None"))
    );
    assert!(
        problems(&text.replace(group, "os-watch = { max-threads = 2 }"))
            .iter()
            .any(|p| p.contains("runs Some(2)"))
    );
    assert!(
        problems(&text.replace("test-group = \"os-watch\"", "test-group = \"other\""))
            .iter()
            .any(|p| p.contains("no default-profile override"))
    );
    assert!(
        problems(&text.replace("os_watch_[^:]*$/)\"", "os_wat_[^:]*$/)\""))
            .iter()
            .any(|p| p.contains("no default-profile override"))
    );
}
