//! Rule 54, user decision 784 (e): the counting CI run builds an app's installers when the change reaches what they are made from, and
//! when the planner cannot decide. These tests plan single files of the real tree through the repository graph and read the plan's
//! `installers` (and `all`), the two answers the `bundle` job's due-ness is made of (`plan_ci::bundle_record`). Each file an installer is
//! made from makes it due, and so does a change that reaches the app itself (its code, a shared crate, a UI package: the installers hold
//! that code, rule 54 (a0)); a change that reaches neither (the dev tool, docs) does not, which is the positive control that
//! the plan can say "not due" at all.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::plan::{RepoGraph, Request, planned_each, planned_on_graph, read_graph};
use paddock_repo_graph::GitHistory;
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Duration;

/// The plan of each file of `files` changed alone, on the graph the test already read: the repository model is built once for all of them
/// (`planned_each`), never once per file (the nightly 11286 went red on this: a model read per file took 521 s and 566 s on the Windows runner,
/// ER-12, ER-44). Keyed by the file.
fn plans_of(root: &std::path::Path, history: &GitHistory, graph: &RepoGraph, files: &[String]) -> BTreeMap<String, Value> {
    let plans = planned_each(root, history, graph, files).unwrap();
    assert_eq!(plans.len(), files.len(), "one plan per file");
    files.iter().cloned().zip(plans).collect()
}

/// What `plan_ci::bundle_record` reads: everything, or the app named among the installers (its code or what they are made from, never
/// a check a release job runs).
fn due(plan: &Value, app: &str) -> bool {
    plan["all"] == Value::Bool(true) || plan["installers"].as_array().unwrap().iter().any(|a| a == app)
}

fn tracked(root: &std::path::Path, prefix: &str) -> Vec<String> {
    let out = paddock_proc::command("git")
        .args(["ls-files", prefix])
        .current_dir(root)
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().lines().map(str::to_string).collect()
}

#[test]
fn graph_every_file_an_installer_is_made_from_or_holds_makes_it_due() {
    let root = crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let history = GitHistory::new(&root, Duration::from_secs(60));
    let graph = read_graph(&root, &history).unwrap();
    let capable = paddock_dev::plan_ci::bundle_capable(&graph);
    assert!(
        capable.len() >= 2,
        "positive control: the demos declare a bundle block: {capable:?}"
    );
    let mut wrong = Vec::new();
    // Every (app, file) pair first, then one plan for all the files.
    let mut asked: Vec<(String, String, bool)> = Vec::new();
    for app in &capable {
        let ws = format!("apps/{app}/src-tauri");
        let in_ws = |suffix: &str| format!("{ws}/{suffix}");
        let mut makes_due = vec![
            in_ws("tauri.conf.json"),
            in_ws("Cargo.toml"),
            in_ws("Cargo.lock"),
            in_ws("build.rs"),
        ];
        makes_due.extend(tracked(&root, &in_ws("icons/")).into_iter().take(1));
        let decl = paddock_dev::plan_ci::bundle_decl(graph.config(app), app).unwrap().unwrap();
        if !decl.sidecars.is_empty() {
            // A sidecar's manifest and source: the bundle carries the compiled agent (externalBin).
            let agent = tracked(&root, &in_ws("agent/"));
            assert!(
                !agent.is_empty(),
                "positive control: {app} declares sidecars {:?} and has an agent folder",
                decl.sidecars
            );
            makes_due.extend(
                agent
                    .into_iter()
                    .filter(|f| f.ends_with("Cargo.toml") || f.ends_with(".rs"))
                    .take(2),
            );
        }
        asked.extend(makes_due.into_iter().map(|f| (app.clone(), f, false)));
        // The app's own files besides its installers' inputs: its contract (the bundle block itself), its package manifest, its Tauri
        // capabilities, its code. The installers hold or are built by each, so each makes them due (review P1-2, P1-4).
        let mut own = vec![format!("apps/{app}/paddock.ci.json"), format!("apps/{app}/package.json")];
        own.extend(tracked(&root, &in_ws("capabilities/")).into_iter().take(1));
        own.extend(tracked(&root, &in_ws("src/")).into_iter().filter(|f| f.ends_with(".rs")).take(1));
        assert!(own.len() >= 4, "positive control: {app} has its own files to plan: {own:?}");
        asked.extend(own.into_iter().map(|f| (app.clone(), f, true)));
    }
    let mut files: Vec<String> = asked.iter().map(|(_, f, _)| f.clone()).collect();
    files.sort();
    files.dedup();
    let plans = plans_of(&root, &history, &graph, &files);
    for (app, file, own) in &asked {
        let plan = &plans[file];
        if !due(plan, app) {
            wrong.push(if *own {
                format!("{app}: a change to {file} does not make its installers due: {plan}")
            } else {
                format!("{app}: a change to {file} does not make its installers due")
            });
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The files that change what every installer is built with mark everything (the planner cannot decide: due, never "not due"):
/// the pinned Rust version and the build image. The root npm manifest and lockfile are, since they bring the bundler (`installer-npm-tree`).
#[test]
fn graph_the_toolchain_and_the_build_image_make_every_installer_due() {
    let root = crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let history = GitHistory::new(&root, Duration::from_secs(60));
    let graph = read_graph(&root, &history).unwrap();
    let capable = paddock_dev::plan_ci::bundle_capable(&graph);
    let files: Vec<String> = [
        "rust-toolchain.toml",
        "ci-image/VERSION",
        "ci-image/Dockerfile",
        "package.json",
        "package-lock.json",
        ".cargo/config.toml",
        ".nvmrc",
        "crates/Cargo.toml",
    ]
    .iter()
    .map(|f| f.to_string())
    .collect();
    let plans = plans_of(&root, &history, &graph, &files);
    for file in &files {
        let plan = &plans[file];
        for app in &capable {
            assert!(due(plan, app), "{app}: a change to {file} does not make its installers due: {plan}");
        }
    }
}

/// Review P1 of `fix/push-names-unresolved-imports`, again here: a planner that cannot read the model never answers "not due". A
/// change to a workflow the CI adapter cannot read makes the plan everything, which `plan_ci::bundle_record` reads as every wanted app
/// due. Positive control: the same commit with a readable workflow is not everything (a docs-only change plans no app).
#[test]
fn graph_a_model_that_cannot_be_read_makes_every_installer_due() {
    let plan_after = |ci_text: Option<&str>| {
        let (_keep, root) = crate::repo_graph_net::graph_fixture();
        if let Some(text) = ci_text {
            std::fs::write(root.join(".gitea/workflows/ci.yml"), text).unwrap();
        }
        std::fs::write(root.join("docs/note-for-bundle-test.md"), "# note\n").unwrap();
        crate::golden::git(&root, &["add", "-A"]);
        crate::golden::git(&root, &["commit", "-q", "-m", "change"]);
        let history = GitHistory::new(&root, Duration::from_secs(60));
        let graph = read_graph(&root, &history).unwrap();
        let req = Request {
            files: vec![],
            all: false,
            explain: true,
            root: None,
            base: Some("HEAD~1".into()),
            head: "HEAD".into(),
        };
        (planned_on_graph(&root, &history, &req, &graph).unwrap(), graph.apps.clone())
    };
    let (readable, _) = plan_after(None);
    assert_eq!(
        readable["all"],
        Value::Bool(false),
        "positive control: a docs-only change is not everything: {readable}"
    );
    assert!(readable["installers"].as_array().unwrap().is_empty(), "{readable}");
    let (broken, apps) = plan_after(Some("jobs: [\n"));
    assert_eq!(broken["all"], Value::Bool(true), "an unreadable workflow fails closed: {broken}");
    for app in &apps {
        assert!(due(&broken, app), "{app} is due when the model cannot be read: {broken}");
    }
}

/// The condition of the whole change (decision 784 (e)): the plan of a run of everything on the real tree holds the bundle legs of the demos:
/// every wanted app is due without a base and the `bundle` job runs. The nightly's call of ci.yml (a `schedule` run on main with `webkit` and
/// `os_full`) holds them exactly while the live set's `nightly_demos` is on (decision 907 of 2026-12-22).
#[test]
fn a_live_plan_of_everything_holds_the_demos_bundle_legs_and_the_nightlys_follows_the_set() {
    let root = crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let plan = |env: &[(&str, &str)]| {
        let dir = tempfile::tempdir().unwrap();
        let mut program = crate::dev_bin::command();
        program.arg("plan").arg("--ci").current_dir(&root);
        for (k, _) in paddock_dev::process_env::vars() {
            if k.starts_with("GITHUB_") || k.starts_with("PLAN_") || k == "PADDOCK_PLAN_SELECTION" {
                program.env_remove(k);
            }
        }
        program
            .env("GITHUB_OUTPUT", dir.path().join("out"))
            .env("GITHUB_REF", "refs/heads/main")
            .env("GITHUB_SHA", "0123456789abcdef0123456789abcdef01234567")
            .envs(env.iter().copied());
        let out = program.output().unwrap();
        let log = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert_eq!(out.status.code(), Some(0), "the plan job runs: {log}");
        let written = std::fs::read_to_string(dir.path().join("out")).unwrap();
        let get = |key: &str| written.lines().find_map(|l| l.strip_prefix(&format!("{key}="))).map(str::to_string);
        let legs: Vec<Value> = serde_json::from_str(&get("bundle_legs").expect("bundle_legs is an output")).unwrap();
        assert_eq!(get("any_bundle"), Some((!legs.is_empty()).to_string()), "{written}");
        legs
    };
    let nightly = plan(&[("GITHUB_EVENT_NAME", "schedule"), ("PLAN_FULL_OS", "true"), ("PLAN_WEBKIT", "true")]);
    let set = paddock_dev::active_apps::ActiveApps::load(&root).unwrap();
    let planned = |l: &Value| set.nightly_demos || set.active.contains(l["app"].as_str().unwrap());
    let legs = plan(&[("GITHUB_EVENT_NAME", "workflow_dispatch")]);
    assert!(!legs.is_empty());
    let wanted: Vec<Value> = legs.iter().filter(|l| planned(l)).cloned().collect();
    assert_eq!(nightly, wanted, "the nightly builds the installers of the apps it plans");
    // A Linux leg with no image would run in the runner's own environment (run 11149); the other systems take none.
    for l in &legs {
        let empty = l["image"].as_str().unwrap().is_empty();
        assert_eq!(l["os"] == "ubuntu-latest", !empty, "a leg's image is empty exactly off Linux: {l}");
        assert_eq!(l["registry"].as_str().unwrap().is_empty(), empty, "and so is its registry: {l}");
    }
    for app in ["shell-demo", "workbench-demo"] {
        let oses: Vec<&str> = legs.iter().filter(|l| l["app"] == app).map(|l| l["os"].as_str().unwrap()).collect();
        assert_eq!(
            oses,
            ["ubuntu-latest", "windows-latest", "macos-latest"],
            "{app}'s legs in a plan of everything: {legs:?}"
        );
        let linux = legs.iter().find(|l| l["app"] == app && l["os"] == "ubuntu-latest").unwrap();
        assert!(
            linux["image"].as_str().unwrap()
                == format!(
                    "paddock-ci:v{}",
                    std::fs::read_to_string(root.join("ci-image/VERSION")).unwrap().trim()
                ),
            "{app}: the Linux leg runs in the CI image of ci-image/VERSION, by name and tag alone: {linux}"
        );
        assert_eq!(
            linux["registry"].as_str().unwrap(),
            paddock_dev::ci_server::REAL.trim_start_matches("https://"),
            "{app}: the registry host is the tool's one constant"
        );
    }
}

/// Positive control of the test above: a text change that touches no npm file, no toolchain and no installer input leaves the demos'
/// installers not due, so "due" is a decision of the planner, not a constant.
#[test]
fn graph_a_change_that_touches_no_installer_input_leaves_the_installers_not_due() {
    let root = crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let history = GitHistory::new(&root, Duration::from_secs(60));
    let graph = read_graph(&root, &history).unwrap();
    // Neither the app nor anything its installers are made from: the docs and the dev tool. (A conformance source is not here: it is a release
    // path through the `keychain` action, see the next test.)
    let tool = tracked(&root, "tools/paddock-dev/src/")
        .into_iter()
        .find(|f| f.ends_with("/slots.rs"))
        .expect("the dev tool's own source");
    let files: Vec<String> = ["docs/rules.md", "README.md", tool.as_str()]
        .iter()
        .map(|f| f.to_string())
        .collect();
    let plans = plans_of(&root, &history, &graph, &files);
    for file in &files {
        let plan = &plans[file];
        for app in paddock_dev::plan_ci::bundle_capable(&graph) {
            assert!(
                !due(plan, &app),
                "{app}: a change to {file} must not make its installers due: {plan}"
            );
        }
    }
}

/// A conformance source is due, through the `keychain` action (decision of 2026-12-20: branch 784e keeps what main answers today). The path:
/// conformance/src/checks/*.mjs -> conformance/bin/paddock-conformance.mjs -> `.gitea/actions/keychain` (runs it with `--only C99`) -> step
/// `<app>-release.yml#keychain/1` -> job `<app>-release.yml#keychain` -> the app, as Release, because `keychain` is in `[ci] release_actions`
/// of docs/repo-graph.toml. A shared crate source the app builds from is due too (its code). Dropping `keychain` from `release_actions` would
/// make the conformance row "not due" (rule 54 (a0): a check a release job runs is not the installers); that is a branch of its own.
#[test]
fn graph_a_conformance_source_and_a_shared_crate_source_make_the_installers_due() {
    let root = crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let history = GitHistory::new(&root, Duration::from_secs(60));
    let graph = read_graph(&root, &history).unwrap();
    let check = tracked(&root, "conformance/src/")
        .into_iter()
        .find(|f| f.ends_with(".mjs"))
        .expect("a conformance source");
    let keychain = std::fs::read_to_string(root.join(".gitea/actions/keychain/action.yml")).unwrap();
    assert!(
        keychain.contains("paddock-conformance.mjs"),
        "positive control: the keychain action runs the conformance tool"
    );
    let capable = paddock_dev::plan_ci::bundle_capable(&graph);
    assert!(!capable.is_empty(), "positive control: the demos declare a bundle block");
    let sources: Vec<String> = capable
        .iter()
        .map(|app| {
            let manifest = std::fs::read_to_string(root.join(format!("apps/{app}/src-tauri/Cargo.toml"))).unwrap();
            let krate = manifest
                .lines()
                .find_map(|l| {
                    l.split_once("path = \"../../../crates/")
                        .map(|(_, r)| r.split('"').next().unwrap().to_string())
                })
                .unwrap_or_else(|| panic!("{app} builds from a shared crate"));
            format!("crates/{krate}/src/lib.rs")
        })
        .collect();
    let mut files = sources.clone();
    files.push(check.clone());
    files.sort();
    files.dedup();
    let plans = plans_of(&root, &history, &graph, &files);
    for (app, source) in capable.iter().zip(&sources) {
        let plan = &plans[&check];
        assert!(
            due(plan, app),
            "{app}: a change to {check} is a release path through the keychain action: {plan}"
        );
        assert!(tracked(&root, source).len() == 1, "positive control: {source} exists");
        assert!(due(&plans[source], app), "{app}: a change to {source} must make its installers due");
    }
}

/// The runner drops a job output that holds a value it masks (run 11180: `ignore output "bundle_legs" because it may contain a secret`;
/// the repository owner's name is one, and it was inside `image`), and the job that reads it then has an empty matrix. No output of the
/// plan job holds the owner's name: the planner never writes it, and ci.yml joins `github.repository_owner` into the container name itself.
/// The owner is read from the project's one repository constant, never written here. The rerun path takes its legs from the same
/// function (`plan_cmd`'s `bundle_all`), so the second test reads that function for every app that declares installers.
#[test]
fn no_output_of_the_nightlys_plan_holds_the_repository_owners_name() {
    let owner = paddock_dev::ci_server::REPO.split('/').next().unwrap();
    assert!(!owner.is_empty());
    let root = crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let mut program = crate::dev_bin::command();
    program.arg("plan").arg("--ci").current_dir(&root);
    for (k, _) in paddock_dev::process_env::vars() {
        if k.starts_with("GITHUB_") || k.starts_with("PLAN_") || k == "PADDOCK_PLAN_SELECTION" {
            program.env_remove(k);
        }
    }
    program
        .env("GITHUB_OUTPUT", dir.path().join("out"))
        .env("GITHUB_REPOSITORY_OWNER", owner)
        .env("GITHUB_EVENT_NAME", "schedule")
        .env("GITHUB_REF", "refs/heads/main")
        .env("GITHUB_SHA", "0123456789abcdef0123456789abcdef01234567")
        .env("PLAN_FULL_OS", "true")
        .env("PLAN_WEBKIT", "true");
    let out = program.output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let written = std::fs::read_to_string(dir.path().join("out")).unwrap();
    assert!(
        written.contains("bundle_legs="),
        "positive control: the output under test is there: {written}"
    );
    let holding: Vec<&str> = written
        .lines()
        .filter(|l| l.contains(owner))
        .map(|l| l.split('=').next().unwrap_or(""))
        .collect();
    assert!(
        holding.is_empty(),
        "these plan outputs hold the repository owner's name, which the runner drops as a secret: {holding:?}"
    );
}

#[test]
fn graph_no_installer_leg_of_any_app_holds_the_repository_owners_name() {
    let owner = paddock_dev::ci_server::REPO.split('/').next().unwrap();
    let root = crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let history = GitHistory::new(&root, Duration::from_secs(60));
    let graph = read_graph(&root, &history).unwrap();
    let every_app: std::collections::BTreeSet<String> = ["shell-demo", "workbench-demo"].map(String::from).into_iter().collect();
    let legs = paddock_dev::plan_ci::bundle_legs(&graph, &every_app).unwrap();
    assert!(!legs.is_empty(), "positive control: the demos declare installers");
    let text = serde_json::to_string(&legs).unwrap();
    assert!(
        !text.contains(owner),
        "the legs a rerun and a plan both write hold the owner: {text}"
    );
}
