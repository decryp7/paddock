//! Every `cargo deny` step takes its checks from `dev ci deny-flags` (`paddock_dev::deny_policy`): licences, bans and sources; advisories,
//! yanked crates included, are the nightly audit's alone (user decision 361, 2026-12-10; 227 before it). The deny.toml files keep
//! `yanked = "deny"` for that audit, and a step that skips the flags runs every check, which is only stricter (ER-33).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::path::{Path, PathBuf};

/// The expression every branch-capable step appends: nothing without the tool (strict), the tool's flags with it.
const EXPRESSION: &str = "${GITHUB_WORKSPACE:+$(\"${PADDOCK_DEV:-$GITHUB_WORKSPACE/dev}\" ci deny-flags)}";

/// The checks a workspace leg and a release gate run (user decision 361): advisories, yanked crates included, are the nightly `audit` job's.
const CHECKS: &str = "licenses bans sources";

/// Workflows that run only on a release or tag, where a yanked crate must stay an error, and so keep the plain command.
const RELEASE_ONLY: &[(&str, &str)] = &[
    (".gitea/workflows/publish.yml", "publishes the shared packages from a `v*` tag"),
    (".gitea/workflows/shell-demo-release.yml", "releases the Shell demo from its tag"),
    (
        ".gitea/workflows/workbench-demo-release.yml",
        "releases the Workbench demo from its tag",
    ),
];

fn root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

/// The `cargo deny ... check` lines of a file's text (comments left out) that lack the expression.
fn bare_deny_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#') && l.contains("cargo deny") && l.contains("check"))
        .filter(|l| !l.contains(EXPRESSION))
        .map(String::from)
        .collect()
}

fn files(dir: &Path, name: Option<&str>, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, name, out);
        } else if match name {
            Some(n) => p.file_name().is_some_and(|f| f == n),
            None => p.extension().is_some_and(|x| x == "yml"),
        } {
            out.push(p);
        }
    }
}

#[test]
fn every_branch_capable_deny_step_asks_the_run_kind() {
    let root = root();
    let mut all = Vec::new();
    files(&root.join(".gitea/workflows"), None, &mut all);
    files(&root.join(".gitea/actions"), Some("action.yml"), &mut all);
    all.push(root.join("crates/paddock.ci.json"));
    let mut seen = 0;
    let mut bare = Vec::new();
    for f in all {
        let rel = f.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
        let text = std::fs::read_to_string(&f).unwrap().replace("\\\"", "\"");
        let release_only = RELEASE_ONLY.iter().any(|(p, _)| *p == rel);
        seen += text
            .lines()
            .filter(|l| !l.trim_start().starts_with('#') && l.contains("cargo deny") && l.contains("check"))
            .count();
        if !release_only {
            bare.extend(bare_deny_lines(&text).into_iter().map(|l| format!("{rel}: {l}")));
        }
    }
    assert!(seen >= 7, "the scan found {seen} deny steps; it no longer sees them (ER-33)");
    assert!(
        bare.is_empty(),
        "a cargo deny step that can run on a branch lacks `{EXPRESSION}`, so a yanked crate stays an error there: {bare:#?}"
    );
}

#[test]
fn positive_control_the_scan_sees_a_step_without_the_expression() {
    assert_eq!(bare_deny_lines("run: cargo deny check").len(), 1);
    assert_eq!(bare_deny_lines(&format!("run: cargo deny check {EXPRESSION}")).len(), 0);
    assert_eq!(bare_deny_lines("# cargo deny check in a comment").len(), 0);
}

#[test]
fn every_release_only_workflow_exists_and_is_not_a_branch_workflow() {
    for (path, why) in RELEASE_ONLY {
        let text = std::fs::read_to_string(root().join(path)).unwrap_or_else(|e| panic!("{path} ({why}): {e}"));
        assert!(
            text.contains("tags:"),
            "{path} ({why}) is no longer started by a tag: give its deny step the flags"
        );
    }
}

#[test]
fn every_deny_toml_keeps_yanked_denied_so_a_strict_run_needs_no_flag() {
    let mut all = Vec::new();
    files(&root(), Some("deny.toml"), &mut all);
    let mut checked = 0;
    for f in all {
        let rel = f.strip_prefix(root()).unwrap().to_string_lossy().replace('\\', "/");
        if rel.starts_with("node_modules/") || rel.contains("/node_modules/") || rel.contains("/target/") {
            continue;
        }
        let t: toml::Table = std::fs::read_to_string(&f).unwrap().parse().unwrap();
        let yanked = t.get("advisories").and_then(|a| a.get("yanked")).and_then(toml::Value::as_str);
        assert_eq!(
            yanked,
            Some("deny"),
            "{rel}: `[advisories] yanked` must stay \"deny\" (the strict policy; branches add --warn yanked)"
        );
        checked += 1;
    }
    assert!(checked >= 10, "found {checked} deny.toml files");
}

/// What the expression expands to in bash with this environment (the real binary under test; its notice goes to standard error).
fn expand(vars: &[(&str, &str)]) -> String {
    let mut cmd = paddock_testkit::TestCommand::new("bash");
    cmd.args(["-c", &format!("echo {EXPRESSION}")]);
    for (k, v) in vars {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim_end().to_string()
}

#[test]
fn the_expression_expands_to_the_flags_of_the_runs_kind_and_nothing_without_a_workspace() {
    let root = root();
    let root = root.to_str().unwrap();
    // A job that does not export PADDOCK_DEV (the trial's three deny jobs): the checkout's ./dev answers; here the binary under test.
    let branch = [
        ("GITHUB_WORKSPACE", root),
        ("GITHUB_EVENT_NAME", "workflow_dispatch"),
        ("GITHUB_REF", "refs/heads/trial/x"),
    ];
    let with_tool: Vec<(&str, &str)> = branch.iter().copied().chain([("PADDOCK_DEV", crate::dev_bin::PATH)]).collect();
    assert_eq!(
        expand(&with_tool),
        CHECKS,
        "a branch leg leaves the advisories to the nightly audit"
    );
    let tag = [
        ("GITHUB_WORKSPACE", root),
        ("GITHUB_EVENT_NAME", "push"),
        ("GITHUB_REF", "refs/tags/dyno-v1.0.0"),
        ("PADDOCK_DEV", crate::dev_bin::PATH),
    ];
    assert_eq!(
        expand(&tag),
        CHECKS,
        "a tag run too: a release gate does not fail on an advisory (user decision 361)"
    );
    let nightly = [
        ("GITHUB_WORKSPACE", root),
        ("GITHUB_EVENT_NAME", "schedule"),
        ("GITHUB_REF", "refs/heads/main"),
        ("PADDOCK_DEV", crate::dev_bin::PATH),
    ];
    assert_eq!(
        expand(&nightly),
        CHECKS,
        "the nightly workspace legs too: the nightly `audit` job is the one place for advisories"
    );
    // Positive control: no workspace, no tool (a plain `cargo deny check`: every check, advisories too), and the tool is not asked.
    assert_eq!(expand(&[("PADDOCK_DEV", crate::dev_bin::PATH), ("GITHUB_REF", "refs/heads/x")]), "");
}

/// The `cargo deny ... check` lines of a file's text (comments left out) that run the advisories: neither the expression nor the named checks.
fn advisory_deny_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#') && l.contains("cargo deny") && l.contains("check"))
        .filter(|l| !l.contains(EXPRESSION) && !l.contains("check licenses bans sources"))
        .map(String::from)
        .collect()
}

/// Decision 361: no deny step of any workflow, branch or release, runs the `advisories` check: it takes the expression (the checks
/// above) or names them itself. The nightly `audit` job (`./dev audit nightly`) is the one place that fails on an advisory.
#[test]
fn no_deny_step_runs_the_advisories_check() {
    let root = root();
    let mut all = Vec::new();
    files(&root.join(".gitea/workflows"), None, &mut all);
    files(&root.join(".gitea/actions"), Some("action.yml"), &mut all);
    all.push(root.join("crates/paddock.ci.json"));
    let mut offending = Vec::new();
    for f in all {
        let rel = f.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
        let text = std::fs::read_to_string(&f).unwrap().replace("\\\"", "\"");
        offending.extend(advisory_deny_lines(&text).into_iter().map(|l| format!("{rel}: {l}")));
    }
    assert!(
        offending.is_empty(),
        "a deny step still runs every check, advisories included: {offending:#?}"
    );
}

#[test]
fn positive_control_the_scan_sees_a_deny_step_that_runs_the_advisories() {
    assert_eq!(advisory_deny_lines("run: cargo deny check").len(), 1);
    assert_eq!(advisory_deny_lines("run: cargo deny --workspace check advisories").len(), 1);
    assert_eq!(advisory_deny_lines(&format!("run: cargo deny check {EXPRESSION}")).len(), 0);
    assert_eq!(advisory_deny_lines("run: cargo deny check licenses bans sources").len(), 0);
    assert_eq!(advisory_deny_lines("# cargo deny check in a comment").len(), 0);
}
