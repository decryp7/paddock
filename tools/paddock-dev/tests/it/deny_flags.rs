//! Every branch-capable `cargo deny` step takes its options from `dev ci deny-flags` (`paddock_dev::deny_policy`): an advisory or a yanked
//! version is a warning on a branch, a landing and the nightly legs, and an error on a tag or release run (user decisions 227, 361, 569).
//! The nightly `audit` job is the one that turns red for it. The deny.toml files keep `yanked = "deny"`, and a step that skips the flags
//! runs every check, which is only stricter (ER-33).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::path::{Path, PathBuf};

/// The expression every branch-capable step appends: nothing without the tool (strict), the tool's flags with it.
const EXPRESSION: &str = "${GITHUB_WORKSPACE:+$(\"${PADDOCK_DEV:-$GITHUB_WORKSPACE/dev}\" ci deny-flags)}";

/// What a branch or nightly run expands the expression to (user decision 569): every advisory lint warns; the inclusion graph is left
/// out of the log (35,000 lines of it slowed the server's last log upload).
const WARN_ALL: &str = "--hide-inclusion-graph --warn vulnerability --warn unmaintained --warn unsound --warn notice --warn yanked";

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
        // throttle-release.yml's `deny` job is the strict check of a throttle tag: its bare command is the point of it.
        let release_only = RELEASE_ONLY.iter().any(|(p, _)| *p == rel) || rel == ".gitea/workflows/throttle-release.yml";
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
        "a cargo deny step that can run on a branch lacks `{EXPRESSION}`, so an advisory stays an error there: {bare:#?}"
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
    assert_eq!(expand(&with_tool), WARN_ALL, "a branch leg warns on an advisory");
    let tag = [
        ("GITHUB_WORKSPACE", root),
        ("GITHUB_EVENT_NAME", "push"),
        ("GITHUB_REF", "refs/tags/dyno-v1.0.0"),
        ("PADDOCK_DEV", crate::dev_bin::PATH),
    ];
    assert_eq!(
        expand(&tag),
        "--hide-inclusion-graph",
        "a tag run stays strict (no --warn): an advisory blocks the tag (decision 569); only the log is shorter"
    );
    let nightly = [
        ("GITHUB_WORKSPACE", root),
        ("GITHUB_EVENT_NAME", "schedule"),
        ("GITHUB_REF", "refs/heads/main"),
        ("PADDOCK_DEV", crate::dev_bin::PATH),
    ];
    assert_eq!(
        expand(&nightly),
        WARN_ALL,
        "the nightly workspace legs warn: the nightly `audit` job is the one that turns red, not nine legs"
    );
    // Positive control: no workspace, no tool (a plain `cargo deny check`: every check, advisories too), and the tool is not asked.
    assert_eq!(expand(&[("PADDOCK_DEV", crate::dev_bin::PATH), ("GITHUB_REF", "refs/heads/x")]), "");
}

/// Whether a workflow that a tag starts reaches a strict `cargo deny`: a step of its own (the plain command, or the expression, which
/// prints no flag on a tag ref) or `ci.yml` (called by it).
fn reaches_strict_deny(text: &str) -> bool {
    let own = text
        .lines()
        .any(|l| !l.trim_start().starts_with('#') && l.contains("cargo deny") && l.contains("check"));
    own || text.lines().any(|l| l.contains("uses: ./.gitea/workflows/ci.yml"))
}

/// The jobs a job needs, directly and through others.
fn needs_closure(jobs: &yaml_rust2::yaml::Hash, job: &str) -> std::collections::BTreeSet<String> {
    use yaml_rust2::Yaml;
    let mut seen = std::collections::BTreeSet::new();
    let mut todo = vec![job.to_string()];
    while let Some(j) = todo.pop() {
        let n = &jobs[&Yaml::String(j)]["needs"];
        let list: Vec<String> = match n {
            Yaml::String(s) => vec![s.clone()],
            Yaml::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
            _ => vec![],
        };
        for d in list {
            if seen.insert(d.clone()) {
                todo.push(d);
            }
        }
    }
    seen
}

/// Whether the job that publishes (runs `publish.mjs`) needs a job with the strict deny, and takes no `if` that would run it after a
/// failed, skipped or cancelled need (`always()`, `!cancelled()`, `failure()`).
fn publisher_waits_for_deny(text: &str) -> bool {
    use yaml_rust2::{Yaml, YamlLoader};
    let doc = &YamlLoader::load_from_str(text).unwrap()[0];
    let Yaml::Hash(jobs) = &doc["jobs"] else { return false };
    jobs.iter().all(|(id, job)| {
        let id = id.as_str().unwrap();
        let publishes = job["steps"]
            .as_vec()
            .into_iter()
            .flatten()
            .any(|s| s["run"].as_str().is_some_and(|r| r.contains("publish.mjs")));
        if !publishes {
            return true;
        }
        let cond = job["if"].as_str().unwrap_or("");
        let waits = !["always()", "cancelled()", "failure()"].iter().any(|w| cond.contains(w));
        waits
            && needs_closure(jobs, id).iter().any(|n| {
                let steps = jobs[&Yaml::String(n.clone())]["steps"].as_vec().cloned().unwrap_or_default();
                steps.iter().any(|s| {
                    s["run"]
                        .as_str()
                        .is_some_and(|r| r.contains("cargo deny check") && !r.contains("--warn"))
                })
            })
    })
}

/// Decision 569: an advisory blocks a tag, whichever workflow the tag starts.
#[test]
fn every_workflow_a_tag_starts_reaches_a_strict_deny() {
    use yaml_rust2::YamlLoader;
    let mut tag_workflows = 0;
    for (name, text) in crate::workflow_steps::workflows() {
        let doc = &YamlLoader::load_from_str(&text).unwrap()[0];
        if doc["on"]["push"]["tags"].as_vec().is_none_or(|t| t.is_empty()) {
            continue;
        }
        tag_workflows += 1;
        assert!(
            reaches_strict_deny(&text),
            "{name} is started by a tag and reaches no strict cargo deny: an advisory would not block the tag (decision 569)"
        );
    }
    assert!(
        tag_workflows >= 8,
        "the scan found {tag_workflows} tag workflows; it no longer sees them (ER-33)"
    );
}

/// The throttle release publishes only after its strict deny job: it needs it, and a failed, skipped or cancelled `deny` stops it.
#[test]
fn the_throttle_release_publishes_only_after_its_strict_deny() {
    let text = crate::workflow_steps::workflows()
        .into_iter()
        .find(|(n, _)| n == "throttle-release.yml")
        .unwrap()
        .1;
    assert!(publisher_waits_for_deny(&text));
}

const PUBLISHER: &str = "jobs:\n  deny:\n    steps:\n      - run: cargo deny check\n  other:\n    steps:\n      - run: ls\n  release:\n    needs: [NEEDS]\n    IF\n    steps:\n      - run: node conformance/release/publish.mjs\n";

#[test]
fn positive_control_a_tag_workflow_without_a_deny_or_a_publisher_that_does_not_wait_is_seen() {
    assert!(!reaches_strict_deny("steps:\n  - run: cargo test"));
    assert!(reaches_strict_deny("    uses: ./.gitea/workflows/ci.yml"));
    assert!(!reaches_strict_deny("# cargo deny check in a comment"));
    let wf = |needs: &str, cond: &str| PUBLISHER.replace("NEEDS", needs).replace("IF", cond);
    assert!(publisher_waits_for_deny(&wf("deny", "")));
    assert!(
        !publisher_waits_for_deny(&wf("other", "")),
        "a publisher that does not need the deny job"
    );
    assert!(
        !publisher_waits_for_deny(&wf("deny", "if: ${{ always() }}")),
        "a publisher that runs after a skipped or failed deny"
    );
    assert!(!publisher_waits_for_deny(&wf("deny", "if: ${{ !cancelled() }}")));
}
