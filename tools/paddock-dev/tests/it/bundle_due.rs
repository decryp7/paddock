//! Rule 54, user decision 784 (e): the counting CI run builds an app's installers when the change reaches what they are made from, and
//! when the planner cannot decide. These tests plan single files of the real tree through the repository graph and read the plan's
//! `installers` (and `all`), the two answers the `bundle` job's due-ness is made of (`plan_ci::bundle_record`). Each file an installer is
//! made from makes it due; a plain code change of the app does not (that is the suite's, rule 54 narrowed, 2026-11-23), which is the
//! positive control that the plan can say "not due" at all.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::plan::{Request, planned_on_graph, read_graph};
use paddock_repo_graph::GitHistory;
use serde_json::Value;
use std::time::Duration;

fn plan_of(root: &std::path::Path, file: &str) -> Value {
    let history = GitHistory::new(root, Duration::from_secs(60));
    let graph = read_graph(root, &history).unwrap();
    let req = Request {
        files: vec![file.to_string()],
        all: false,
        explain: true,
        root: None,
        base: None,
        head: "HEAD".into(),
    };
    planned_on_graph(root, &history, &req, &graph).unwrap()
}

/// What `plan_ci::bundle_record` reads: everything, or the app named among the installers.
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
fn graph_every_file_an_installer_is_made_from_makes_it_due_and_a_code_change_does_not() {
    let root = crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let history = GitHistory::new(&root, Duration::from_secs(60));
    let graph = read_graph(&root, &history).unwrap();
    let capable = paddock_dev::plan_ci::bundle_capable(&graph);
    assert!(
        capable.len() >= 2,
        "positive control: the demos declare a bundle block: {capable:?}"
    );
    let mut wrong = Vec::new();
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
        for file in makes_due {
            let plan = plan_of(&root, &file);
            if !due(&plan, app) {
                wrong.push(format!("{app}: a change to {file} does not make its installers due"));
            }
        }
        // A plain code change reaches the app's suite, never its installers.
        let code = tracked(&root, &in_ws("src/"))
            .into_iter()
            .find(|f| f.ends_with(".rs"))
            .expect("the app has a Rust source");
        let plan = plan_of(&root, &code);
        if plan["all"] == Value::Bool(true) || !plan["apps"].as_array().unwrap().iter().any(|a| a == app) || due(&plan, app) {
            wrong.push(format!(
                "{app}: a code change to {code} must run its suite and leave its installers not due: {plan}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The files that change what every installer is built with mark everything (the planner cannot decide: due, never "not due"):
/// the pinned Rust version, the root manifest, the build image's declaration.
#[test]
fn graph_the_toolchain_and_the_root_manifest_make_every_installer_due() {
    let root = crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let history = GitHistory::new(&root, Duration::from_secs(60));
    let graph = read_graph(&root, &history).unwrap();
    let capable = paddock_dev::plan_ci::bundle_capable(&graph);
    for file in ["rust-toolchain.toml", "package.json", "ci-image/VERSION"] {
        let plan = plan_of(&root, file);
        for app in &capable {
            assert!(
                due(&plan, app),
                "{app}: a change to {file} does not make its installers due: {plan}"
            );
        }
    }
}
