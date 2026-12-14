//! C37 (one test binary per crate, every workspace member tested and on the workspace hack), ported from the JavaScript host (decision 371):
//! the Rust check against the JavaScript check's answers, on fixture trees (the cases of the retired `c37-test-binaries.test.mjs`) and on
//! this working tree. The crate-coverage query is the Rust host's own function now; its seam is the `crateCoverage` config key.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::ported::{hold, live_tree_sound, options, tree_of};
use paddock_dev::check::{registry, run_checks};

const HACK: &str = "ws-hack = { version = \"0.1\", path = \"../ws-hack\" }\n";

fn pkg(name: &str, deps: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[dependencies]\n{deps}")
}

fn ci(body: &str) -> String {
    format!("jobs:\n  crate:\n    steps:\n{body}")
}

fn step(cmd: &str) -> String {
    format!("      - run: {cmd}\n")
}

fn config(extra: &str) -> String {
    format!("{{\"app\":\"demo\"{extra}}}")
}

/// A two-crate workspace in crates/ with cargo-hakari: `(path, text)` pairs, later ones replacing earlier ones of the same path.
fn workspace(over: &[(&str, String)]) -> Vec<(String, String)> {
    let mut files: Vec<(String, String)> = vec![
        (
            "crates/Cargo.toml".into(),
            "[workspace]\nresolver = \"3\"\nmembers = [\n    \"alpha\", # the first\n    \"beta\",\n    \"ws-hack\",\n]\n\n[workspace.package]\nedition = \"2024\"\n"
                .into(),
        ),
        ("crates/.config/hakari.toml".into(), "hakari-package = \"ws-hack\"\ndep-format-version = \"4\"\n".into()),
        ("crates/ws-hack/Cargo.toml".into(), pkg("ws-hack", "")),
        ("crates/alpha/Cargo.toml".into(), pkg("alpha", HACK)),
        ("crates/beta/Cargo.toml".into(), pkg("beta", HACK)),
        ("crates/alpha/tests/it/main.rs".into(), "mod one;\n".into()),
        ("crates/alpha/tests/it/one.rs".into(), "#[test]\nfn t() {}\n".into()),
        (
            ".gitea/workflows/ci.yml".into(),
            ci(&(step("cargo nextest run -p alpha --all-features --profile ci") + &step("cargo test -p beta --all-features"))),
        ),
        ("paddock.conformance.json".into(), config(",\"perCrateSteps\":[\"crates\"]")),
    ];
    for (p, t) in over {
        match files.iter_mut().find(|(q, _)| q == p) {
            Some(slot) => slot.1 = t.clone(),
            None => files.push((p.to_string(), t.clone())),
        }
    }
    files
}

fn tree(files: &[(String, String)]) -> tempfile::TempDir {
    let refs: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    tree_of(&refs)
}

#[test]
fn c37_good_tests_in_tests_it_and_every_member_tested_on_the_hack() {
    hold("c37-good", "C37", tree(&workspace(&[])).path());
}

#[test]
fn c37_a_test_binary_beside_tests_it_and_the_own_test_binaries_list() {
    let two = workspace(&[("crates/alpha/tests/two.rs", "#[test]\nfn t() {}\n".into())]);
    hold("c37-binary", "C37", tree(&two).path());
    let extra = ("crates/alpha/tests/installed.rs", "#[test]\nfn t() {}\n".to_string());
    let reason = workspace(&[
        extra.clone(),
        (
            "paddock.conformance.json",
            config(
                ",\"perCrateSteps\":[\"crates\"],\"ownTestBinaries\":{\"crates/alpha/tests/installed.rs\":\"installs the process-wide logger\"}",
            ),
        ),
    ]);
    hold("c37-binary-allowed", "C37", tree(&reason).path());
    let bare = workspace(&[
        extra.clone(),
        (
            "paddock.conformance.json",
            config(",\"perCrateSteps\":[\"crates\"],\"ownTestBinaries\":{\"crates/alpha/tests/installed.rs\":\" \"}"),
        ),
    ]);
    hold("c37-binary-no-reason", "C37", tree(&bare).path());
    let odd = workspace(&[
        extra,
        (
            "paddock.conformance.json",
            config(
                ",\"perCrateSteps\":[\"crates\"],\"ownTestBinaries\":{\"crates/alpha/tests/installed.rs\":null,\"crates/alpha/tests/gone.rs\":\"was here\"}",
            ),
        ),
    ]);
    hold("c37-binary-odd", "C37", tree(&odd).path());
    let stale = workspace(&[(
        "paddock.conformance.json",
        config(",\"perCrateSteps\":[\"crates\"],\"ownTestBinaries\":{\"crates/alpha/tests/gone.rs\":\"was here\"}"),
    )]);
    hold("c37-binary-stale", "C37", tree(&stale).path());
}

#[test]
fn c37_a_member_without_a_ci_step_and_one_without_the_workspace_hack() {
    let no_step = workspace(&[(".gitea/workflows/ci.yml", ci(&step("cargo nextest run -p alpha --profile ci")))]);
    hold("c37-no-step", "C37", tree(&no_step).path());
    let no_hack = workspace(&[("crates/beta/Cargo.toml", pkg("beta", ""))]);
    hold("c37-no-hack", "C37", tree(&no_hack).path());
}

#[test]
fn c37_a_workspace_step_covers_every_member_unless_it_excludes_one_or_the_workspace_is_per_crate() {
    let wide = workspace(&[
        (".gitea/workflows/ci.yml", ci(&step("cargo nextest run --workspace --profile ci"))),
        ("paddock.conformance.json", config("")),
    ]);
    hold("c37-wide", "C37", tree(&wide).path());
    let strict = workspace(&[(".gitea/workflows/ci.yml", ci(&step("cargo nextest run --workspace --profile ci")))]);
    hold("c37-strict", "C37", tree(&strict).path());
    let excluded = workspace(&[
        (
            ".gitea/workflows/ci.yml",
            ci(&step("cargo nextest run --workspace --exclude beta --profile ci")),
        ),
        ("paddock.conformance.json", config("")),
    ]);
    hold("c37-excluded", "C37", tree(&excluded).path());
    let spelled = workspace(&[
        (
            ".gitea/workflows/ci.yml",
            ci(&(step("cargo test --package=alpha")
                + &step("cargo +nightly llvm-cov -p beta\r")
                + &step("cargo nextest run --workspace --exclude=zeta"))),
        ),
        ("paddock.conformance.json", config("")),
    ]);
    hold("c37-spelled", "C37", tree(&spelled).path());
}

#[test]
fn c37_globbed_members_a_workspace_without_hakari_and_a_single_crate_at_the_root() {
    let glob = [
        ("Cargo.toml", "[workspace]\nmembers = [\"plugins/*\"]\n".to_string()),
        ("plugins/a/Cargo.toml", pkg("plug-a", "")),
        ("plugins/b/Cargo.toml", pkg("plug-b", "")),
        (".gitea/workflows/ci.yml", ci(&step("cargo test -p plug-a"))),
    ];
    let d = tree_of(&glob.iter().map(|(p, t)| (*p, t.as_str())).collect::<Vec<_>>());
    hold("c37-glob", "C37", d.path());
    let single = [
        ("Cargo.toml", pkg("solo", "")),
        ("tests/one.rs", "#[test]\nfn t() {}\n".to_string()),
    ];
    let d = tree_of(&single.iter().map(|(p, t)| (*p, t.as_str())).collect::<Vec<_>>());
    hold("c37-single", "C37", d.path());
    let manifest_only = [
        ("Cargo.toml", "[workspace]\nmembers = []\n".to_string()),
        ("a/Cargo.toml", "[workspace]\n".to_string()),
        ("b/Cargo.toml", "[package]\nname = \"b\"\n\n[workspace]\nmembers = []\n".to_string()),
        ("c/Cargo.toml", "[package]\r\nname = \"c\"\r\n".to_string()),
    ];
    let d = tree_of(&manifest_only.iter().map(|(p, t)| (*p, t.as_str())).collect::<Vec<_>>());
    hold("c37-manifests", "C37", d.path());
}

#[test]
fn c37_the_crate_coverage_query_decides_for_crates_and_the_text_rule_for_the_rest() {
    // The query says beta has no gated nextest although a text step names it: the query wins in crates/ (Rust-only: the seam is a config key).
    let files = workspace(&[("tools/paddock-dev/Cargo.toml", String::new()), ("dev", String::new())]);
    let d = tree(&files);
    let run = |names: &[&str]| {
        let mut opts = options("C37", d.path(), "fixture");
        opts.config = opts.config.with("crateCoverage", serde_json::json!(names));
        run_checks(&opts, &registry()).unwrap().json()
    };
    let said = run(&["beta"]);
    let found = said["findings"].as_array().unwrap();
    assert_eq!(found.len(), 1, "{said}");
    assert_eq!(found[0]["file"], "crates/beta/Cargo.toml");
    assert!(
        found[0]["message"]
            .as_str()
            .unwrap()
            .contains("beta is a workspace member that no workflow tests")
    );
    // Positive control: the query naming nobody passes.
    assert!(run(&[])["findings"].as_array().unwrap().is_empty());
}

#[test]
fn live_c37_tree_run_is_sound() {
    live_tree_sound("C37");
}

/// ER-33: a Cargo.toml the check lists but cannot read. The JavaScript check skipped the crate (`tree.read` is null), so a member no
/// workflow tests passed; the port reports "not measured".
#[cfg(unix)]
#[test]
fn c37_an_unreadable_manifest_is_not_measured_where_the_javascript_passed_over_it() {
    let files = workspace(&[]);
    let refs: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), t.as_str())).collect();
    crate::ported::blind_unreadable(
        "c37-blind-manifest",
        "C37",
        &refs,
        "crates/alpha/Cargo.toml",
        "JS: tree.read is null, the crate is skipped, clean",
    );
}
