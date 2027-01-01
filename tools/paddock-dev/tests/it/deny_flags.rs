//! Every branch-capable `cargo deny` step takes its options from `dev ci deny-flags` (`paddock_dev::deny_policy`): an advisory or a yanked
//! version is a warning on a branch, a landing and the nightly legs, and an error on a tag or release run (user decisions 227, 361, 569).
//! The nightly `audit` job is the one that turns red for it. The deny.toml files keep `yanked = "deny"`, and a step that skips the flags
//! runs every check, which is only stricter (ER-33).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The expression every branch-capable step appends: nothing without the tool (strict), the tool's flags with it.
const EXPRESSION: &str = "${GITHUB_WORKSPACE:+$(\"${PADDOCK_DEV:-$GITHUB_WORKSPACE/dev}\" ci deny-flags)}";

/// What a branch or nightly run expands the expression to (user decision 569): every advisory lint warns; the inclusion graph is left
/// out of the log (35,000 lines of it slowed the server's last log upload).
const WARN_ALL: &str = "--hide-inclusion-graph --warn vulnerability --warn unmaintained --warn unsound --warn notice --warn yanked --warn advisory-not-detected";

/// What a run whose job `quick` audits every lockfile expands it to (roadmap 1815): cargo-deny is not asked about advisories, so it fetches no list.
const NO_ADVISORIES: &str = "--hide-inclusion-graph licenses bans sources";

/// The variable by which ci.yml tells a job so.
const BESIDE: &str = "PADDOCK_AUDIT_BESIDE";

/// Workflows that run only on a release or tag, where a yanked crate must stay an error, and so keep the plain command.
const RELEASE_ONLY: &[(&str, &str)] = &[(".gitea/workflows/publish.yml", "publishes the shared packages from a `v*` tag")];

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

/// Every file called `name` below `dir`.
fn files(dir: &Path, name: &str, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if paddock_testkit::path::is_dir(&p) {
            files(&p, name, out);
        } else if p.file_name().is_some_and(|f| f == name) {
            out.push(p);
        }
    }
}

/// The commands in the contract of every workspace whose lockfile the audit looks at, one per line. A `$comment` is no command.
fn contracts(root: &Path) -> Vec<(String, String)> {
    fn commands(of: &serde_json::Value, out: &mut String) {
        match of {
            serde_json::Value::String(text) => *out = format!("{out}{text}\n"),
            serde_json::Value::Array(all) => all.iter().for_each(|one| commands(one, out)),
            serde_json::Value::Object(all) => all
                .iter()
                .filter(|(key, _)| *key != "$comment")
                .for_each(|(_, one)| commands(one, out)),
            _ => {}
        }
    }
    let tracked = paddock_dev::git::Git::new(root)
        .paths(&["ls-files", "-z"])
        .expect("git names the files of the checkout");
    let mut all = Vec::new();
    for target in paddock_dev::audit::plan(&tracked) {
        let contract = paddock_testkit::path::text(&target.dir.join("paddock.ci.json"));
        if target.kind == paddock_dev::audit::Kind::Cargo && tracked.contains(&contract) {
            let read = serde_json::from_str(&std::fs::read_to_string(root.join(&contract)).unwrap()).unwrap();
            let mut text = String::new();
            commands(&read, &mut text);
            all.push((contract, text));
        }
    }
    all
}

#[test]
fn every_branch_capable_deny_step_asks_the_run_kind() {
    let root = root();
    let mut all = Vec::new();
    for (name, text) in paddock_dev::ci_files::yaml_below(&root.join(".gitea")).unwrap() {
        all.push((format!(".gitea/{name}"), text));
    }
    all.extend(contracts(&root));
    let mut seen = 0;
    let mut bare = Vec::new();
    for (rel, text) in all {
        let text = text.replace("\\\"", "\"");
        let release_only = RELEASE_ONLY.iter().any(|(p, _)| *p == rel);
        seen += text
            .lines()
            .filter(|l| !l.trim_start().starts_with('#') && l.contains("cargo deny") && l.contains("check"))
            .count();
        if !release_only {
            bare.extend(bare_deny_lines(&text).into_iter().map(|l| format!("{rel}: {l}")));
        }
    }
    // ci.yml, publish.yml, the apps' action and the contracts of crates and kit.
    assert!(seen >= 5, "the scan found {seen} deny steps; it no longer sees them (ER-33)");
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
fn every_deny_toml_keeps_yanked_denied_and_names_no_list_of_its_own() {
    let mut all = Vec::new();
    files(&root(), "deny.toml", &mut all);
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
        // `./dev audit` points git from cargo-deny's own address to its copy of the list; another address would go past the copy.
        for own in ["db-urls", "db-path"] {
            let named = t.get("advisories").and_then(|a| a.get(own));
            assert!(
                named.is_none(),
                "{rel}: `[advisories] {own}` is not ours to set; PADDOCK_ADVISORY_DB_URL names the list"
            );
        }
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
    // Only the one word leaves the advisories out; a run that says nothing, or anything else, goes on warning.
    for (said, want) in [("true", NO_ADVISORIES), ("false", WARN_ALL), ("", WARN_ALL), ("1", WARN_ALL)] {
        let vars: Vec<(&str, &str)> = with_tool.iter().copied().chain([(BESIDE, said)]).collect();
        assert_eq!(expand(&vars), want, "{BESIDE}={said:?}");
    }
    let tag: Vec<(&str, &str)> = tag.iter().copied().chain([(BESIDE, "true")]).collect();
    assert_eq!(
        expand(&tag),
        "--hide-inclusion-graph",
        "a tag stays strict whatever the variable says"
    );
    // Positive control: no workspace, no tool (a plain `cargo deny check`: every check, advisories too), and the tool is not asked.
    assert_eq!(expand(&[("PADDOCK_DEV", crate::dev_bin::PATH), ("GITHUB_REF", "refs/heads/x")]), "");
}

/// The jobs of a workflow that run a plain `cargo deny`: a step of their own, the contract phase of the crates or the kit, or the action app-gates.
fn jobs_with_a_plain_deny(jobs: &yaml_rust2::yaml::Hash) -> Vec<String> {
    let denies = |s: &yaml_rust2::Yaml| {
        s["run"]
            .as_str()
            .is_some_and(|r| r.contains("cargo deny") || r.contains("ci run crates deny") || r.contains("ci run kit deny"))
            || s["uses"].as_str().is_some_and(|u| u == "./.gitea/actions/app-gates")
    };
    jobs.iter()
        .filter(|(_, job)| job["steps"].as_vec().into_iter().flatten().any(denies))
        .map(|(id, _)| id.as_str().unwrap().to_string())
        .collect()
}

/// A plain deny leaves the advisories out only while the job `quick` asks about them for every lockfile. So each job with such a step says so with the
/// very condition of that job: a rerun of a run's failures that doesn't name `quick` keeps the warnings. No other workflow has that job, so none says it.
#[test]
fn a_job_leaves_the_advisories_out_exactly_when_the_audit_job_runs() {
    use yaml_rust2::{Yaml, YamlLoader};
    let mut said_in = Vec::new();
    for (name, text) in crate::workflow_steps::workflows() {
        if text.contains(BESIDE) {
            said_in.push(name.clone());
        }
        if name != "ci.yml" {
            continue;
        }
        let doc = &YamlLoader::load_from_str(&text).unwrap()[0];
        let Yaml::Hash(jobs) = &doc["jobs"] else {
            panic!("ci.yml has no jobs")
        };
        let quick = &doc["jobs"]["quick"];
        let audit = quick["steps"]
            .as_vec()
            .unwrap()
            .iter()
            .find(|s| s["run"].as_str().is_some_and(|r| r.contains("dev audit compare")))
            .expect("the job quick audits the lockfiles");
        assert_eq!(
            audit["name"].as_str(),
            Some(paddock_dev::ci_runs::infra::AUDIT_STEP),
            "the name by which a run's reader knows the step"
        );
        let runs = quick["if"]
            .as_str()
            .unwrap()
            .strip_prefix("${{ !cancelled() && ")
            .expect("the condition of quick starts with !cancelled()");
        let with_deny = jobs_with_a_plain_deny(jobs);
        assert_eq!(
            with_deny,
            ["app", "paddock-dev", "kit", "crates"],
            "the jobs of ci.yml that run cargo deny"
        );
        for id in with_deny {
            assert_eq!(
                doc["jobs"][id.as_str()]["env"][BESIDE].as_str(),
                Some(format!("${{{{ {runs}").as_str()),
                "the job {id} says whether quick runs"
            );
        }
    }
    assert_eq!(said_in, ["ci.yml"]);
}

/// The jobs of ci.yml that run a plain `cargo deny` and don't know whether the run is a release: they lack the variable of the step that plans it.
fn deny_without_the_release(ci: &str) -> Vec<String> {
    use paddock_dev::check::util::workflows::passed;
    let want = passed(ci, "plan", Some("Affected projects"), "PLAN_RELEASE").unwrap();
    assert!(want.is_some(), "the step that plans the run says whether it is a release");
    let doc = crate::workflow_steps::parse(ci);
    let jobs = jobs_with_a_plain_deny(doc["jobs"].as_hash().unwrap());
    assert!(jobs.len() >= 4, "{jobs:?}");
    jobs.into_iter()
        .filter(|job| passed(ci, job, None, "PLAN_RELEASE").unwrap() != want)
        .collect()
}

/// The calls of ci.yml in all that a pushed tag starts, in whatever file they stand: `file job`, and whether it says that it is a release.
fn calls_of_a_release(all: &BTreeMap<String, String>) -> Vec<(String, bool)> {
    use crate::workflow_steps::{called, parse, starts_on_a_tag};
    let started = all.iter().filter(|(name, text)| starts_on_a_tag(name, text));
    let mut left: Vec<String> = started.map(|(name, _)| name.clone()).collect();
    let (mut read, mut jobs, mut out) = (BTreeSet::new(), 0, Vec::new());
    while let Some(name) = left.pop() {
        if !read.insert(name.clone()) {
            continue;
        }
        let text = all.get(&name).unwrap_or_else(|| panic!("{name} is called and is not there"));
        for (id, job) in parse(text)["jobs"].as_hash().unwrap() {
            jobs += 1;
            let Some(callee) = called(job) else { continue };
            if callee == "ci.yml" {
                let strict = job["with"]["release"].as_bool() == Some(true);
                out.push((format!("{name} {}", id.as_str().unwrap()), strict));
            }
            left.push(callee.to_string());
        }
    }
    let looked = format!("{jobs} jobs in the {} of {} workflows that a tag reaches", read.len(), all.len());
    println!("looked at {looked}");
    assert!(!out.is_empty(), "no release calls ci.yml: {looked}");
    out
}

/// The rehearsal of a release asks as strictly as the tag's run, so a hole is red while there is still time (roadmap 2027).
#[test]
fn a_release_asks_strictly_in_each_job_with_a_deny() {
    let mut all: BTreeMap<String, String> = crate::workflow_steps::workflows().into_iter().collect();
    let ci = all["ci.yml"].clone();
    assert_eq!(deny_without_the_release(&ci), Vec::<String>::new());
    let lax = |all: &BTreeMap<String, String>| -> Vec<String> {
        let calls = calls_of_a_release(all).into_iter();
        calls.filter(|(_, strict)| !strict).map(|(job, _)| job).collect()
    };
    assert_eq!(lax(&all), Vec::<String>::new());
    // The controls: the release stands in another file and has lost its line there; the job of the kit has lost its own.
    crate::workflow_steps::move_the_release(&mut all, "release: true", "");
    assert_eq!(lax(&all), ["moved.yml gates"]);
    let (before, kit) = ci.split_at(ci.find("\n  kit:\n").unwrap());
    let line = kit.lines().find(|l| l.trim_start().starts_with("PLAN_RELEASE:")).unwrap();
    let broken = format!("{before}{}", kit.replacen(line, "", 1));
    assert_eq!(deny_without_the_release(&broken), ["kit"]);
}

/// What a plain deny line asks for before `check`: its scope.
fn scope_of(line: &str) -> Vec<String> {
    let (_, rest) = line.split_once("cargo deny ").unwrap();
    let (scope, _) = rest.split_once("check").unwrap();
    scope.split_whitespace().map(String::from).collect()
}

/// The audit takes the question about advisories over from the plain steps of ci.yml, so it may never see less than they do: it passes every option by
/// which they widen their look, reads the same deny.toml (it stands beside the lockfile, and neither names another), and looks at each folder they run in.
#[test]
fn the_audit_sees_all_that_the_plain_steps_leave_to_it() {
    let root = root();
    let mut lines = Vec::new();
    for f in [
        ".gitea/workflows/ci.yml",
        ".gitea/actions/app-gates/action.yml",
        "crates/paddock.ci.json",
        "kit/paddock.ci.json",
    ] {
        let text = std::fs::read_to_string(root.join(f)).unwrap().replace("\\\"", "\"");
        let plain: Vec<String> = text.lines().filter(|l| l.contains(EXPRESSION)).map(String::from).collect();
        assert_eq!(plain.len(), 1, "{f}: {plain:?}");
        lines.extend(plain);
    }
    for line in lines {
        for option in scope_of(&line) {
            assert!(
                paddock_dev::audit::DENY_SCOPE.contains(&option.as_str()),
                "the audit doesn't pass {option}, so it sees less than this step: {line}"
            );
        }
    }
    // The folders: the tool, the crates, the kit, and the Cargo workspace of each app that app-gates runs.
    let mut folders = vec!["tools/paddock-dev".to_string(), "crates".to_string(), "kit".to_string()];
    for e in std::fs::read_dir(root.join("apps")).unwrap().flatten() {
        let app = e.file_name().to_string_lossy().into_owned();
        let Ok(text) = std::fs::read_to_string(e.path().join("paddock.ci.json")) else {
            continue;
        };
        let contract: serde_json::Value = serde_json::from_str(&text).unwrap();
        match contract["cargo"].as_str() {
            Some(".") => folders.push(format!("apps/{app}")),
            Some(sub) => folders.push(format!("apps/{app}/{sub}")),
            None => {}
        }
    }
    // The tool, the crates, the kit and five apps: the two demos are gone (roadmap 1706).
    assert!(folders.len() >= 8, "{folders:?}");
    let files: Vec<String> = folders
        .iter()
        .flat_map(|f| ["Cargo.lock", "Cargo.toml", "deny.toml"].map(|n| format!("{f}/{n}")))
        .filter(|f| paddock_testkit::path::is_file(root.join(f)))
        .collect();
    let audited: Vec<String> = paddock_dev::audit::plan(&files)
        .into_iter()
        .map(|t| paddock_testkit::path::text(t.dir))
        .collect();
    for f in folders {
        assert!(
            audited.contains(&f),
            "a plain step runs in {f}, and the audit doesn't look there: {audited:?}"
        );
    }
}

/// Whether a workflow that a tag starts reaches a strict `cargo deny`: a step of its own (the plain command, or the expression, which
/// prints no flag on a tag ref) or `ci.yml`, called by it or by a workflow of `all` that it calls.
fn reaches_strict_deny(text: &str, all: &[(String, String)]) -> bool {
    let own = text
        .lines()
        .any(|l| !l.trim_start().starts_with('#') && l.contains("cargo deny") && l.contains("check"));
    let called = |line: &str| line.trim().strip_prefix("uses: ./.gitea/workflows/").map(String::from);
    own || text.lines().filter_map(called).any(|file| {
        let found = all.iter().find(|(name, _)| *name == file);
        file == "ci.yml" || found.is_some_and(|(_, text)| reaches_strict_deny(text, all))
    })
}

/// The jobs a job needs, directly and through others.
fn needs_closure(jobs: &yaml_rust2::yaml::Hash, job: &str) -> BTreeSet<String> {
    use yaml_rust2::Yaml;
    let mut seen = BTreeSet::new();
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
    let mut tag_workflows = 0;
    let all: Vec<_> = crate::workflow_steps::workflows().into_iter().collect();
    for (name, text) in &all {
        if !crate::workflow_steps::starts_on_a_tag(name, text) {
            continue;
        }
        tag_workflows += 1;
        assert!(
            reaches_strict_deny(text, &all),
            "{name} is started by a tag and reaches no strict cargo deny: an advisory would not block the tag (decision 569)"
        );
    }
    assert!(
        tag_workflows >= 2,
        "the scan found {tag_workflows} tag workflows; it no longer sees them (ER-33)"
    );
}

const PUBLISHER: &str = "jobs:\n  deny:\n    steps:\n      - run: cargo deny check\n  other:\n    steps:\n      - run: ls\n  release:\n    needs: [NEEDS]\n    IF\n    steps:\n      - run: node conformance/release/publish.mjs\n";

#[test]
fn positive_control_a_tag_workflow_without_a_deny_or_a_publisher_that_does_not_wait_is_seen() {
    assert!(!reaches_strict_deny("steps:\n  - run: cargo test", &[]));
    assert!(reaches_strict_deny("    uses: ./.gitea/workflows/ci.yml", &[]));
    assert!(!reaches_strict_deny("# cargo deny check in a comment", &[]));
    // Dyno's tag reaches it through the release that every app shares, and through nothing else there.
    let mut all: Vec<_> = crate::workflow_steps::workflows().into_iter().collect();
    let caller = all.iter().find(|(name, _)| name == "dyno-release.yml").unwrap().1.clone();
    assert!(reaches_strict_deny(&caller, &all));
    let shared = all.iter_mut().find(|(name, _)| name == "app-release.yml").unwrap();
    let gates = "uses: ./.gitea/workflows/ci.yml";
    assert_eq!(shared.1.matches(gates).count(), 1);
    shared.1 = shared.1.replace(gates, "uses: ./.gitea/workflows/run-page.yml");
    assert!(!reaches_strict_deny(&caller, &all));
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
