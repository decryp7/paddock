//! A project the plan reaches in full names its Cargo workspaces in `packages` (ER-33, ER-21 third instance): a root file that
//! reaches a project and no crate (`dev`, a register under `docs/`) once planned `packages: {}`, which `plan::reached_workspaces`
//! read as "no workspace", so `./dev check --pre-push` skipped fmt, Clippy, lockfiles and tests and said "Safe to push".
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::plan::{Members, Request, planned_each, planned_on_graph, reached_workspaces, read_graph};
use paddock_repo_graph::GitHistory;

/// The fixture with one more declared input: `/dev` reaches `reaches` (no crate of its own), and `dev` is dirty (files mode).
fn plan_of_a_dev_change(reaches: &str) -> (serde_json::Value, Vec<String>) {
    let (_keep, root) = crate::golden::fixture_repo();
    let inputs = root.join("docs/repo-graph.toml");
    let mut text = std::fs::read_to_string(&inputs).unwrap();
    text.push_str(&format!(
        "\n[[input]]\nname = \"root-launcher\"\nfiles = [\"/dev\"]\nreaches = [{reaches}]\n"
    ));
    std::fs::write(&inputs, text).unwrap();
    std::fs::write(root.join("dev"), "#!/bin/sh\n").unwrap();
    crate::golden::git(&root, &["add", "-A"]);
    crate::golden::git(&root, &["commit", "-q", "-m", "declare dev"]);
    std::fs::write(root.join("dev"), "#!/bin/sh\n# changed\n").unwrap();
    let history = GitHistory::new(&root);
    let graph = read_graph(&root, &history).unwrap();
    let req = Request {
        files: vec!["dev".into()],
        all: false,
        explain: true,
        root: None,
        base: None,
        head: "HEAD".into(),
    };
    let plan = planned_on_graph(&root, &history, &req, &graph).unwrap();
    let mut workspaces: Vec<String> = graph.cargo.iter().map(|(_, n)| n.workspace.clone()).collect();
    workspaces.sort();
    workspaces.dedup();
    (plan, workspaces)
}

/// The failing shape: the plan reaches `crates` in full through a root file, names no package, and the reader said "nothing".
#[test]
fn graph_a_root_file_that_reaches_the_crates_project_reaches_its_workspace_in_full() {
    let (plan, _) = plan_of_a_dev_change("\"project:crates\"");
    assert_eq!(plan["crates"], true, "precondition: the plan reaches the crates project: {plan}");
    let reach = reached_workspaces(&plan);
    assert_eq!(reach.members("crates"), Some(Members::All), "plan: {plan}");
}

/// Every app's workspace too, when an input reaches the apps.
#[test]
fn graph_a_root_file_that_reaches_the_apps_reaches_each_app_workspace_in_full() {
    let (plan, workspaces) = plan_of_a_dev_change("\"apps\"");
    let apps = plan["apps"].as_array().unwrap();
    assert!(!apps.is_empty(), "precondition: the plan reaches apps: {plan}");
    let reach = reached_workspaces(&plan);
    let app_ws: Vec<&String> = workspaces.iter().filter(|w| w.starts_with("apps/")).collect();
    assert!(!app_ws.is_empty(), "precondition: the fixture has app workspaces");
    for ws in app_ws {
        assert_eq!(reach.members(ws), Some(Members::All), "{ws}: {plan}");
    }
}

/// Positive control: a change that reaches no project reaches no workspace (the reader still answers "nothing" there).
#[test]
fn graph_a_root_file_that_reaches_nothing_reaches_no_workspace() {
    let (plan, workspaces) = plan_of_a_dev_change("");
    let reach = reached_workspaces(&plan);
    for ws in workspaces {
        assert_eq!(reach.members(&ws), None, "{ws}: {plan}");
    }
}

/// Whether an `[[input]]` of docs/repo-graph.toml says that `file` reaches the paddock-dev project.
fn declared_for_paddock_dev(root: &std::path::Path, file: &str) -> bool {
    use paddock_repo_graph::model::inputs::Target;
    let inputs = paddock_dev::repo_inputs::load(root).unwrap();
    inputs
        .inputs_of(file)
        .iter()
        .any(|i| i.reaches.iter().any(|t| *t == Target::Project("paddock-dev".into())))
}

/// `import` (`./x` or `../x`) as the file `from` imports it, relative to the repository; `None` when it leaves the repository.
fn beside(from: &str, import: &str) -> Option<String> {
    let mut at: Vec<&str> = from.split('/').collect();
    at.pop();
    for part in import.split('/') {
        match part {
            "." => {}
            ".." => drop(at.pop()?),
            name => at.push(name),
        }
    }
    Some(at.join("/"))
}

/// The files outside `tools/paddock-dev` that a test reads from the real repository through `repo_root().join("<literal>")` or the
/// `repo().join("<literal>")` helper some test files define (`dev_tool_publish.rs` reads `conformance/ci/dev-tool-publish.sh` that way), derived from
/// the test sources (a hand list would drift, ER-42).
fn files_the_tests_read() -> Vec<String> {
    let root = crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let re = regex::Regex::new(r#"\b(?:repo_root|repo)\(\)\s*\.join\("([^"]+)"\)"#).unwrap();
    let import = regex::Regex::new(r"(?m)from '(\.{1,2}/[^']+)';$").unwrap();
    let mut out = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/it")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        // Written another way, a suite would not be seen below, and a change to it would plan no test.
        if path.ends_with("conformance_js_cases.rs") {
            let (all, seen) = (
                text.matches("run_suite(").count() - text.matches("fn run_suite(").count(),
                text.matches("run_suite(&repo().join(\"").count(),
            );
            assert!(
                all > 0 && all == seen,
                "{all} calls of run_suite, {seen} of them written `run_suite(&repo().join(\"...\")`"
            );
        }
        for c in re.captures_iter(&text) {
            let rel = c[1].to_string();
            // `<literal>` stands in this file's own comment, and Windows can't even look for that name.
            if !rel.contains('<') && paddock_testkit::path::is_file(root.join(&rel)) && !rel.starts_with("tools/paddock-dev/") {
                // A JavaScript suite that a test runs reads the modules of ours that it imports, too.
                if rel.ends_with(".mjs") {
                    let suite = std::fs::read_to_string(root.join(&rel)).unwrap();
                    out.extend(import.captures_iter(&suite).filter_map(|i| beside(&rel, &i[1])));
                }
                out.insert(rel);
            }
        }
    }
    out.into_iter().collect()
}

/// A change to `dev` (the launcher `wrapper.rs` copies) or to any other repository file a paddock-dev test reads reaches paddock-dev: the
/// planner answers `paddockDev` for it. Positive control: the derived list is not empty and holds `dev`.
#[test]
fn graph_every_file_a_paddock_dev_test_reads_reaches_paddock_dev() {
    let files = files_the_tests_read();
    assert!(
        files.iter().any(|f| f == "dev"),
        "positive control: the derivation sees the `dev` the wrapper tests copy: {files:?}"
    );
    assert!(
        files.iter().any(|f| f == "conformance/ci/dev-tool-publish.sh"),
        "positive control: the derivation sees the script `dev_tool_publish.rs` reads through its `repo_root()` helper: {files:?}"
    );
    for f in ["conformance/test/kept-clone.test.mjs", "conformance/test/helpers.mjs"] {
        assert!(
            files.iter().any(|x| x == f),
            "positive control: the derivation sees the suites that `conformance_js_cases.rs` runs, and what they import ({f}): {files:?}"
        );
    }
    let root = crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let history = GitHistory::new(&root);
    let graph = read_graph(&root, &history).unwrap();
    let mut missed = Vec::new();
    let mut refused: Vec<String> = Vec::new();
    // Files mode refuses a committed traced script (its reach is read from a commit range, `./dev plan <base>`): the job edges reach
    // paddock-dev for it, and the declared input `paddock-dev-reads` names the script folder besides. The rest are planned together, the
    // model built once (`planned_each`), not once per file (the nightly 11286: a model per file took 521 to 566 s on Windows, ER-12).
    let dirty = paddock_dev::plan_repo::dirty_paths(&root).unwrap();
    let mut asked: Vec<String> = Vec::new();
    for f in files.iter().filter(|f| !f.starts_with(".gitea/")) {
        if paddock_dev::plan_gitea::committed_unreadable(f, &dirty) {
            refused.push(f.clone());
        } else {
            asked.push(f.clone());
        }
    }
    let plans = planned_each(&root, &history, &graph, &asked).unwrap();
    for (f, plan) in asked.iter().zip(&plans) {
        if plan["paddockDev"] != true || reached_workspaces(plan).members("tools/paddock-dev").is_none() {
            missed.push(f.clone());
        }
    }
    assert!(missed.is_empty(), "a change to these files plans no paddock-dev tests: {missed:?}");
    let undeclared: Vec<&String> = refused.iter().filter(|f| !declared_for_paddock_dev(&root, f)).collect();
    assert!(
        undeclared.is_empty(),
        "a committed traced script a test reads is declared as a reader of paddock-dev (docs/repo-graph.toml, paddock-dev-reads): {undeclared:?}"
    );
}

/// Decision 861 of 2026-12-21 says the dev tool's whole row is the counting run's whenever the plan reaches `tools/paddock-dev` or `.gitea`.
/// Whether a `.gitea`-only change plans the `paddock-dev` job is the declared input `ci-files-planner` (docs/repo-graph.toml): every
/// workflow and every action reaches the project (the planner reads them, so its tests and goldens run), a markdown file under `.gitea`
/// does not. A committed `.gitea` file cannot be planned in files mode, so the test reads the declaration itself; the recorded plans of two
/// real `.gitea`-only landings (`./dev plan <base> <head>`: the ci.yml edit 4a9413ae75, the two demo release workflows aac0f0c9f2) both
/// answered `paddockDev: true`. Control: a file the declaration leaves out does not reach it.
#[test]
fn graph_a_gitea_only_change_reaches_the_paddock_dev_project() {
    let root = crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let reaches_dev = |f: &str| declared_for_paddock_dev(&root, f);
    for f in [
        ".gitea/workflows/ci.yml",
        ".gitea/workflows/run-test.yml",
        ".gitea/actions/build-folder/action.yml",
    ] {
        assert!(reaches_dev(f), "{f} must reach the paddock-dev project (input ci-files-planner)");
    }
    assert!(!reaches_dev(".gitea/README.md"), "control: prose under .gitea reaches nothing");
}

/// Decision 270 (2026-12-05, option B; ER-33, ER-52): every file a declared text audit reads reaches that audit in the plan (`textAudits`),
/// so an inactive app's test that reads it is named NOT MEASURED in CI and run by the gates. The audits come from the contracts through
/// the accessor, the files from their `reads` (a glob is planned through a file it matches). Positive control: the list is not empty and
/// holds Pitwall's elevated-registration test, the trigger of the decision (trial 9746 green, rule-54 run 9765 red).
#[test]
fn graph_every_file_a_text_audit_reads_plans_that_audit() {
    let root = crate::full_tree(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap());
    let history = GitHistory::new(&root);
    let graph = read_graph(&root, &history).unwrap();
    let audits = paddock_dev::text_audits::of_contracts(graph.configs.iter()).unwrap();
    assert!(
        audits
            .iter()
            .any(|a| a.app == "pitwall" && a.function() == "the_elevated_registration_touches_no_folder_the_user_controls"),
        "positive control: the declarations hold the trigger of decision 270: {audits:?}"
    );
    let mut missed = Vec::new();
    // The file each declared read is planned through, collected first; one plan for all of them (the model built once).
    let mut asked: Vec<(usize, String)> = Vec::new();
    for (i, a) in audits.iter().enumerate() {
        // A committed workflow cannot be planned in files mode (the model reads it from a commit range): the existing derivation of
        // the paddock-dev reads skips `.gitea/` the same way.
        for read in a.reads.iter().filter(|r| !r.starts_with(".gitea/")) {
            // A glob is planned through a file of the tree it matches (none matching is a stale declaration).
            let re = paddock_dev::gates::tree::glob_regex(read);
            let Some(file) = (if read.contains('*') {
                graph_files(&root).into_iter().find(|f| re.is_match(f))
            } else {
                Some(read.clone())
            }) else {
                missed.push(format!("{}: `{read}` matches no file", a.test));
                continue;
            };
            asked.push((i, file));
        }
    }
    let mut files: Vec<String> = asked.iter().map(|(_, f)| f.clone()).collect();
    files.sort();
    files.dedup();
    // `planned_each` gives the reach; the text audits are written into each plan as `planned_on_graph` does (the one place, `annotate`).
    let mut plans: std::collections::BTreeMap<String, serde_json::Value> = files
        .iter()
        .cloned()
        .zip(planned_each(&root, &history, &graph, &files).unwrap())
        .collect();
    for (file, plan) in &mut plans {
        paddock_dev::text_audits::annotate(plan, &graph, std::slice::from_ref(file)).unwrap();
    }
    for (i, file) in &asked {
        let a = &audits[*i];
        let named = paddock_dev::text_audits::from_plan(&plans[file])
            .iter()
            .any(|h| h.app == a.app && h.test == a.test && h.files.contains(file));
        if !named {
            missed.push(format!("{}: a change to {file} does not plan it", a.test));
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

/// Every tracked file of the repository, for the globs of a declaration.
fn graph_files(root: &std::path::Path) -> Vec<String> {
    let out = paddock_proc::command("git").args(["ls-files"]).current_dir(root).output().unwrap();
    String::from_utf8(out.stdout).unwrap().lines().map(str::to_string).collect()
}
