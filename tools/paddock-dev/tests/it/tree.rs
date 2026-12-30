//! The planner on this repository's real graph, and the plan read from git: the cases of the retired `scripts/affected.test.mjs`
//! (the ones about the plan itself) moved here so they outlive the script (ADR 0022 R4). The synthetic `.gitea` trees and the
//! pure parts (base choice, matrix legs, lock diff, command line) are unit tests of `plan`, `plan_gitea` and `plan_ci`.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::plan::{RepoGraph, Request, reaches_conformance, read_graph};
use paddock_dev::plan_ci::{LINUX, MatrixOpts, matrix, only_app};
use paddock_dev::repo_model::{World, build_world, reach_in};
use paddock_repo_graph::GitHistory;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

fn root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

// cached: the graph is read once per process (a OnceLock), whatever the number of calls
fn graph() -> &'static RepoGraph {
    static GRAPH: OnceLock<RepoGraph> = OnceLock::new();
    GRAPH.get_or_init(|| read_graph(&root(), &GitHistory::new(root())).unwrap())
}

/// The repository model of the working tree, built once per test (the model does not depend on what changed).
// cached: the model is built once per test thread (a thread-local cell), whatever the number of calls
fn world() -> &'static World {
    thread_local! {
        static WORLD: std::cell::OnceCell<&'static World> = const { std::cell::OnceCell::new() };
    }
    WORLD.with(|w| {
        *w.get_or_init(|| {
            let history = GitHistory::new(root());
            Box::leak(Box::new(build_world(&root(), &history, graph(), None).unwrap()))
        })
    })
}

/// The graph planner's plan with its reasons for `files` changed together (or `all`), on the real tree: the world is built once and
/// the reach is read per request, so a committed workflow is read as it is (a range of commits is not needed).
fn plan_of(files: &[&str], all: bool) -> Value {
    let req = Request {
        files: files.iter().map(|s| s.to_string()).collect(),
        all,
        explain: true,
        root: None,
        base: None,
        head: "HEAD".into(),
    };
    let changed = if all { Vec::new() } else { req.files.clone() };
    let reached = reach_in(world(), &root(), &req, &changed, graph());
    let planner = paddock_dev::repo_inputs::load_planner(&root()).unwrap();
    paddock_dev::plan_graph::plan(&reached, world(), graph(), &root(), &planner.lint_phases)
}

/// Whether the plan of a change to `path` marks `project` for a reason that names the file itself (an input it matches, its own
/// reach). The real tree's plans also carry reasons no file causes (a script reference the model cannot resolve widens every plan), so
/// "reaches" alone says nothing about one file.
/// Whether conformance is marked for a reason of the change (it is in every plan, user decision 2026-11-12).
fn because(p: &Value) -> bool {
    reaches_conformance(p)
}

fn names_file(plan: &Value, project: &str, path: &str) -> bool {
    plan["why"][project]
        .as_array()
        .is_some_and(|a| a.iter().filter_map(Value::as_str).any(|r| r.contains(path)))
}

fn run(files: &[&str]) -> Value {
    plan_of(files, false)
}

fn names(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect()
}

fn apps() -> Vec<String> {
    graph().apps.iter().cloned().collect()
}

fn list(v: &Value) -> Vec<&str> {
    v.as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect()
}

fn legs(plan: &Value, opts: MatrixOpts) -> Vec<Value> {
    matrix(plan, graph(), opts).unwrap()
}

#[test]
fn graph_a_shared_crate_marks_crates_and_every_app_whose_cargo_graph_reaches_it_rust_half_only() {
    let r = run(&["crates/paddock-jobs/src/lib.rs"]);
    assert_eq!(r["crates"], true);
    assert_eq!(
        r["ui"], true,
        "ui cause-codes.spec.ts scans the shared crates for health cause codes"
    );
    assert_eq!(
        names(&r["apps"]),
        ["debrief", "dyno", "pitcrew", "pitwall", "shell-demo", "spotter", "workbench-demo"]
    );
    assert_eq!(r["kinds"]["shell-demo"], json!(["rust"]));
    assert_eq!(r["kinds"]["debrief"], json!(["rust"]));
    assert!(list(&r["packages"]["crates"]).contains(&"paddock-jobs"));
    assert!(list(&r["packages"]["apps/shell-demo/src-tauri"]).contains(&"paddock-shell-demo"));
}

#[test]
fn graph_docs_mark_only_the_link_check() {
    // Built, not quoted: a contracts test fails on a quoted repo markdown path no DOC_INPUTS entry declares.
    let adr = format!("docs/adr/{}", "0014-monorepo-under-paddock.md");
    let d = run(&[adr.as_str(), "crates/paddock-jobs/README.md", "README.md", "diagrams/paddock.xml"]);
    // The README is read by C100, so it also reaches conformance and, through it, the apps' gates (wider than the retired rule tables).
    // (A crate's own README reaches its project, `crates`.)
    assert_eq!((d["ui"].clone(), d["docs"].clone()), (json!(false), json!(true)));
    let c = run(&["apps/shell-demo/CHANGELOG.md"]);
    assert!(list(&c["apps"]).contains(&"shell-demo"));
    let rules = run(&["docs/rules.md"]);
    assert_eq!(
        (rules["conformance"].clone(), rules["tools"].clone(), rules["docs"].clone()),
        (json!(true), json!(true), json!(false))
    );
}

#[test]
fn graph_an_apps_rust_source_can_emit_a_cause_code_so_it_marks_ui_and_the_storage_cases_mark_dynos_rust_half() {
    let r = run(&["apps/dyno/app/src-tauri/src/health.rs"]);
    assert_eq!(r["ui"], true);
    assert!(list(&r["apps"]).contains(&"dyno") && list(&r["kinds"]["dyno"]).contains(&"rust"));
    assert_ne!(
        run(&["apps/dyno/app/src-tauri/Cargo.toml"])["ui"],
        true,
        "only the Rust sources are scanned"
    );
    for f in [
        "crates/paddock-health/src/lib.rs",
        "apps/shell-demo/src-tauri/src/main.rs",
        "apps/dyno/crates/dyno-agent/src/server.rs",
    ] {
        assert_eq!(run(&[f])["ui"], true, "{f}");
    }
    for f in [
        "crates/paddock-health/src/tests.rs",
        "crates/paddock-health/tests/it.rs",
        "apps/dyno/crates/dyno-agent/benches/b.rs",
        "tools/paddock-dev/src/plan.rs",
    ] {
        assert_ne!(run(&[f])["ui"], true, "{f}");
    }
    let s = run(&["ui/projects/paddock-ui/format/src/storage-cases.json"]);
    assert!(list(&s["apps"]).contains(&"dyno") && s["ui"] == true && list(&s["kinds"]["dyno"]).contains(&"rust"));
}

// ----------------------------------------------------------------------------------------------- matrix on real apps

fn leg_rows(plan: &Value, opts: MatrixOpts, app: &str) -> Vec<Value> {
    legs(plan, opts).into_iter().filter(|l| l["app"] == app).collect()
}

#[test]
fn graph_everything_gives_every_app_both_halves_on_linux_and_the_summary_names_each_leg() {
    let plan = plan_of(&[], true);
    let all = legs(&plan, MatrixOpts::default());
    let expected: Vec<String> = graph()
        .apps
        .iter()
        .filter(|a| {
            let c = graph().config(a);
            c.get("workflow").is_none_or(|w| w.is_null()) && c.get("cargo").is_some_and(|x| !x.is_null() && x != "")
        })
        .cloned()
        .collect();
    let main_legs: Vec<(String, bool, bool)> = all
        .iter()
        .filter(|l| l["os"] == LINUX && l["e2e_shard"] == "")
        .map(|l| {
            (
                l["app"].as_str().unwrap().to_string(),
                l["rust"].as_bool().unwrap(),
                l["ui"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(main_legs, expected.iter().map(|a| (a.clone(), true, true)).collect::<Vec<_>>());
    let md = paddock_dev::plan_ci::summary(&plan, "everything", &all, &Default::default());
    for a in &expected {
        assert!(md.contains(&format!("| app {a} | rust + ui")), "{a}\n{md}");
    }
    for l in legs(
        &plan,
        MatrixOpts {
            narrow: true,
            webkit: false,
            ..MatrixOpts::default()
        },
    ) {
        assert_eq!(l["filter"], "", "everything never narrows");
    }
}

#[test]
fn graph_rust_checks_windows_clippy_and_last_packages_follow_the_apps_contract() {
    let pw = leg_rows(
        &run(&["apps/pitwall/crates/pitwall-core/src/lib.rs"]),
        MatrixOpts::default(),
        "pitwall",
    );
    let linux = pw.iter().find(|l| l["os"] == LINUX).unwrap();
    assert!(
        linux["rust_checks"]
            .as_str()
            .unwrap()
            .contains("cargo llvm-cov nextest -p pitwall-core")
    );
    assert_eq!(linux["rust"], true);
    for l in pw.iter().filter(|l| l["os"] != LINUX) {
        assert_eq!(l["rust_checks"], "", "host legs run the Rust gates only");
    }
    let win = |app: &str| -> Vec<String> {
        leg_rows(
            &run(&[&format!("apps/{app}/crates/{app}-core/src/lib.rs")]),
            MatrixOpts::default(),
            app,
        )
        .iter()
        .filter(|l| l["os"] == "windows-latest")
        .map(|l| l["windows_clippy"].as_str().unwrap().to_string())
        .collect()
    };
    assert!(win("pitwall").iter().all(|v| v == "true") && !win("pitwall").is_empty());
    assert!(win("pitcrew").iter().all(|v| v == "true") && !win("pitcrew").is_empty());
    let last: std::collections::BTreeSet<&str> = pw.iter().map(|l| l["last_packages"].as_str().unwrap()).collect();
    assert_eq!(last, ["pitwall-app"].into());
    assert!(
        leg_rows(
            &run(&["apps/pitcrew/crates/pitcrew-core/src/lib.rs"]),
            MatrixOpts::default(),
            "pitcrew"
        )
        .iter()
        .all(|l| l["last_packages"] == "")
    );
}

#[test]
fn graph_a_tags_gates_keep_one_app_both_halves_and_no_other_project() {
    let only = only_app(&plan_of(&[], true), "pitcrew");
    assert_eq!(only["apps"], json!(["pitcrew"]));
    assert_eq!(only["kinds"], json!({"pitcrew": ["rust", "ui"]}));
    for k in ["crates", "ui", "conformance", "tools", "icons", "all"] {
        assert_eq!(only[k], false, "{k}");
    }
    let rows: Vec<(String, bool, bool, String)> = legs(
        &only,
        MatrixOpts {
            narrow: true,
            webkit: false,
            ..MatrixOpts::default()
        },
    )
    .iter()
    .map(|l| {
        (
            l["os"].as_str().unwrap().into(),
            l["rust"].as_bool().unwrap(),
            l["ui"].as_bool().unwrap(),
            l["filter"].as_str().unwrap().into(),
        )
    })
    .collect();
    assert_eq!(
        rows,
        [
            ("ubuntu-latest".into(), true, true, "".into()),
            ("windows-latest".into(), true, false, "".into()),
            ("macos-latest".into(), true, false, "".into())
        ]
    );
}

// ------------------------------------------------------------------------------------- the workflows' contracts

#[test]
fn ci_yml_wires_the_plan_job_outputs_and_the_commits_job_asks_for_its_range() {
    let ci = std::fs::read_to_string(root().join(".gitea/workflows/ci.yml"))
        .unwrap()
        .replace("\r\n", "\n");
    let wf = paddock_dev::plan_gitea::workflow_jobs(&ci).unwrap();
    let plan_job = &wf.jobs.iter().find(|(k, _)| k == "plan").unwrap().1;
    let declared = regex::Regex::new(r"(?m)^ {6}([a-z0-9_]+): \$\{\{ steps\.plan\.outputs\.([a-z0-9_]+) \}\}").unwrap();
    // The graph planner also writes its narrowed projects (`selection`) and `partial` (plan_graph::OUTPUTS).
    let written: Vec<String> = paddock_dev::plan_ci::ci_outputs(&json!({}), &[])
        .into_iter()
        .map(|(k, _)| k)
        .chain(paddock_dev::plan_graph::OUTPUTS.iter().map(|k| k.to_string()))
        .collect();
    let declared: Vec<(String, String)> = declared
        .captures_iter(plan_job)
        .map(|c| (c[1].to_string(), c[2].to_string()))
        .collect();
    // A rerun of a run's failures (PLAN_SINCE_RUN) writes its own outputs besides these; a normal run leaves them empty. A
    // project boolean matters only when a job of this ci.yml reads it.
    let since_written: Vec<String> = since_outputs()
        .into_iter()
        .filter(|k| {
            let project = k.replace('_', "-");
            let is_project = paddock_dev::plan_gitea::CI_JOBS
                .iter()
                .any(|(_, ps)| ps.contains(&project.as_str()));
            !is_project
                || paddock_dev::plan_gitea::CI_JOBS
                    .iter()
                    .any(|(j, ps)| ps.contains(&project.as_str()) && wf.jobs.iter().any(|(k, _)| k == j))
        })
        .collect();
    for (name, step) in &declared {
        assert_eq!(name, step, "output {name} reads steps.plan.outputs.{step}");
        assert!(
            written.contains(step) || since_written.contains(step),
            "dev plan --ci writes {step}"
        );
    }
    // Outputs the plan job takes from another of its own steps (the ./dev it hands to the installer legs, `steps.devtool`): not written by
    // the planner, so they are names only.
    let own_step = regex::Regex::new(r"(?m)^ {6}([a-z0-9_]+): \$\{\{ .*steps\.devtool\.outputs\.[a-z0-9_]+.* \}\}").unwrap();
    let own: Vec<String> = own_step.captures_iter(plan_job).map(|c| c[1].to_string()).collect();
    let names: Vec<&String> = declared.iter().map(|(n, _)| n).chain(own.iter()).collect();
    for c in regex::Regex::new(r"needs\.plan\.outputs\.([a-z0-9_]+)").unwrap().captures_iter(&ci) {
        assert!(
            names.iter().any(|n| **n == c[1]),
            "ci.yml uses needs.plan.outputs.{}, which the plan job does not declare",
            &c[1]
        );
    }
    for w in &written {
        assert!(names.contains(&w), "dev plan --ci writes {w}, which the plan job does not declare");
    }
    if plan_job.contains("PLAN_SINCE_RUN") {
        for w in &since_written {
            assert!(
                names.contains(&w),
                "dev plan --ci --since-run writes {w}, which the plan job does not declare"
            );
        }
    }
    assert!(plan_job.contains("./dev plan --ci"), "the plan job calls dev plan");
}

/// Every output a since-run plan can write: one with a rerun of every job, the crate and paddock-dev legs known.
fn since_outputs() -> Vec<String> {
    use paddock_dev::plan_since::{Leg, Rerun, Scope, SincePlan};
    let reruns = paddock_dev::plan_gitea::CI_JOBS
        .iter()
        .map(|(j, _)| Rerun {
            id: 1,
            name: j.to_string(),
            key: Some(j.to_string()),
            leg: Leg {
                os: Some("ubuntu-latest".into()),
                ..Leg::default()
            },
            scope: Scope::Job("x".into()),
            vitest: vec![],
        })
        .collect();
    let plan = SincePlan {
        run: 1,
        workflow: "ci.yml".into(),
        head: String::new(),
        reruns,
        not_rerun: 0,
        everything: None,
        full_ran: false,
        expected: Default::default(),
    };
    plan.ci_outputs(&[], &mut |_| {}).into_iter().map(|(k, _)| k).collect()
}

/// The longest Linux job starts first and the short checks share one job (user, 2026-11-25): Gitea gives a runner the waiting job
/// with the oldest `updated` time, then the lowest id, and the ids follow the order of ci.yml's jobs, so `paddock-dev` is the first
/// job after the plan and the short `quick` job (C99, audit, heavy tool) is the last. The job of the run's page stands in front of them and starts
/// after all of them: its line is the first of the summary.
#[test]
fn the_longest_linux_job_is_first_after_the_plan_and_the_short_checks_are_one_job_last() {
    let ci = std::fs::read_to_string(root().join(".gitea/workflows/ci.yml"))
        .unwrap()
        .replace("\r\n", "\n");
    let wf = paddock_dev::plan_gitea::workflow_jobs(&ci).unwrap();
    let keys: Vec<&str> = wf.jobs.iter().map(|(k, _)| k.as_str()).collect();
    assert!(keys.len() >= 10, "a positive control: ci.yml's jobs were read: {keys:?}");
    assert_eq!(keys[..3], ["run-page", "plan", "paddock-dev"], "{keys:?}");
    assert_eq!(keys.last(), Some(&"quick"), "{keys:?}");
    // The secret scan stays a job of its own that no plan output can switch off (scripts/gitleaks-config.test.mjs).
    assert!(keys.contains(&"gitleaks"), "{keys:?}");
    for gone in ["c99", "heavy", "audit"] {
        assert!(
            !keys.contains(&gone),
            "{gone} is a step of the quick job, not a job of its own: {keys:?}"
        );
    }
}

/// A rerun of a run's failures must be able to run every job that failed and none that passed: every job of ci.yml is in the
/// planner's job table (or a rerun of it plans everything), and every job but the plan asks `rerun_jobs` for itself.
#[test]
fn every_ci_yml_job_is_in_the_job_table_and_asks_rerun_jobs() {
    let ci = std::fs::read_to_string(root().join(".gitea/workflows/ci.yml"))
        .unwrap()
        .replace("\r\n", "\n");
    let wf = paddock_dev::plan_gitea::workflow_jobs(&ci).unwrap();
    // The job of the run's page is never rerun by name: it runs again with every rerun (tests/it/workflow_steps.rs holds its form).
    for (key, text) in wf.jobs.iter().filter(|(key, _)| key != "run-page") {
        assert!(
            paddock_dev::plan_gitea::CI_JOBS.iter().any(|(j, _)| j == key),
            "ci.yml job {key} is not in plan_gitea::CI_JOBS (and tests/golden/ci-jobs.json)"
        );
        if key == "plan" {
            continue;
        }
        // An optional job (`continue-on-error: true` on the job: the early Windows build of ./dev, ADR 0126) starts
        // with the plan, reads none of its outputs and is never rerun by name: no plan, no rerun gate, and it must stay that way.
        if text.contains("\n    continue-on-error: true\n") {
            assert!(
                !text.contains("needs:"),
                "an optional job {key} needs nothing, so that it starts with the plan"
            );
            continue;
        }
        let gate = format!("contains(fromJSON(needs.plan.outputs.rerun_jobs || '[\"{key}\"]'), '{key}')");
        assert!(text.contains("needs: [plan]"), "job {key} needs the plan");
        let cond = text
            .lines()
            .find(|l| l.starts_with("    if: "))
            .unwrap_or_else(|| panic!("job {key} has no if"));
        assert!(cond.contains(&gate), "job {key}: its if asks rerun_jobs ({gate})");
    }
    // The matrices read their legs from the plan step, which writes every OS itself when it plans no rerun of them.
    for (job, output) in [("crate", "crate_legs"), ("paddock-dev", "paddock_dev_legs")] {
        let text = &wf.jobs.iter().find(|(k, _)| k == job).unwrap().1;
        assert!(
            text.contains(&format!("include: ${{{{ fromJSON(needs.plan.outputs.{output}) }}}}")),
            "{job}"
        );
    }
    let plan = &wf.jobs.iter().find(|(k, _)| k == "plan").unwrap().1;
    // `dev plan --ci` writes every leg itself (plan_ci::OS_LEGS): ci.yml keeps no copy of the OS list and no fallback (ADR 0123 §4).
    assert!(!plan.contains("PLAN_OS_LEGS"), "ci.yml's plan job keeps no OS leg list");
    assert!(!plan.contains("crate_legs="), "ci.yml's plan job writes no leg output");
}

#[test]
fn graph_ci_yml_passes_every_field_of_a_matrix_leg_to_app_gates() {
    let ci = std::fs::read_to_string(root().join(".gitea/workflows/ci.yml"))
        .unwrap()
        .replace("\r\n", "\n");
    let gates = std::fs::read_to_string(root().join(".gitea/actions/app-gates/action.yml"))
        .unwrap()
        .replace("\r\n", "\n");
    let leg = legs(&plan_of(&[], true), MatrixOpts::default()).remove(0);
    let job = &ci[ci.find("\n  app:\n").unwrap()..];
    for key in leg.as_object().unwrap().keys().filter(|k| *k != "dir") {
        let re = regex::Regex::new(&format!(r"\$\{{\{{ matrix\.{key}( \|\| '[^']*')? \}}\}}")).unwrap();
        assert!(re.is_match(job), "ci.yml passes matrix.{key}");
    }
    for input in [
        "app",
        "cargo",
        "nextest-config",
        "prepare",
        "checks",
        "ui-checks",
        "rust",
        "ui",
        "filter",
    ] {
        assert!(gates.contains(&format!("\n  {input}:\n")), "{input}");
    }
    assert!(job.contains("include: ${{ fromJSON(needs.plan.outputs.apps) }}"));
    // A since-run leg narrowed to its failed tests adds `tests_only` (plan_since.rs), which app-gates must take.
    if gates.contains("\n  tests-only:\n") {
        assert!(
            job.contains("tests-only: ${{ matrix.tests_only }}"),
            "ci.yml passes matrix.tests_only"
        );
    }
}

/// Every step ci.yml's entries of `plan_since::TEST_STEPS` name is a step of that job, read through the workflow accessor
/// (`plan_gitea::workflow_jobs`), so a renamed step cannot leave the graders and the narrowed rerun reading a name that no longer runs.
/// Positive control: a name that is not a step of the job is not found.
#[test]
fn ci_yml_test_steps_are_steps_of_their_jobs() {
    use paddock_dev::plan_since::TEST_STEPS;
    let text = std::fs::read_to_string(root().join(".gitea/workflows/ci.yml"))
        .unwrap()
        .replace("\r\n", "\n");
    let wf = paddock_dev::plan_gitea::workflow_jobs(&text).expect("ci.yml splits into jobs");
    let has = |job: &str, step: &str| {
        wf.jobs
            .iter()
            .find(|(k, _)| k == job)
            .unwrap_or_else(|| panic!("ci.yml has no job {job}"))
            .1
            .lines()
            .any(|l| l.trim_start().strip_prefix("- name: ").is_some_and(|n| n.trim() == step))
    };
    let mut seen = 0;
    for (_, job, steps, ..) in TEST_STEPS.iter().filter(|t| t.0 == "ci.yml") {
        for s in *steps {
            if s.starts_with("Run ./.gitea/actions/") {
                continue; // a `uses:` step: the API names it after the action
            }
            assert!(has(job, s), "ci.yml job {job} has no step named {s:?}");
            seen += 1;
        }
    }
    assert!(seen >= 3, "the entries were read: {seen}");
    assert!(!has("crates", "Coverage (renamed)"));
}

/// The steps of a job's text (`plan_gitea::workflow_jobs`): each step's name (its `name:`, or `Run <uses or run>` as the API names
/// it), its `if:` and its `run:` line.
fn job_steps(body: &str) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = Vec::new();
    for l in body.lines() {
        let t = l.trim_start();
        let indent = l.len() - t.len();
        if indent == 6 && t.starts_with("- ") {
            out.push((String::new(), String::new(), String::new()));
        }
        let Some(step) = out.last_mut() else { continue };
        let t = t.strip_prefix("- ").unwrap_or(t);
        if let Some(n) = t.strip_prefix("name: ") {
            step.0 = n.trim().to_string();
        } else if let Some(u) = t.strip_prefix("uses: ").filter(|_| step.0.is_empty()) {
            step.0 = format!("Run {}", u.split_whitespace().next().unwrap_or(u));
        } else if let Some(c) = t.strip_prefix("if: ") {
            step.1 = c.trim().to_string();
        } else if let Some(r) = t.strip_prefix("run: ") {
            step.2 = r.trim().to_string();
            if step.0.is_empty() {
                step.0 = format!("Run {}", step.2);
            }
        }
    }
    out
}

/// Every step after a `TEST_STEPS` test step of a ci.yml job runs after a failed test step too (`!cancelled()`, `always()` or
/// `failure()` in its `if:`): a test-only failure is graded (`ci verdict`), so a check after it must not be skipped by it (run 9001
/// skipped the crates job's `cargo deny`). Positive control: the deny step without its `if:` is found.
#[test]
fn ci_yml_steps_after_a_test_step_run_after_a_test_failure() {
    use paddock_dev::plan_since::TEST_STEPS;
    let text = std::fs::read_to_string(root().join(".gitea/workflows/ci.yml"))
        .unwrap()
        .replace("\r\n", "\n");
    let unguarded = |text: &str| -> Vec<String> {
        let wf = paddock_dev::plan_gitea::workflow_jobs(text).expect("ci.yml splits into jobs");
        let mut bad = Vec::new();
        for (_, job, steps, ..) in TEST_STEPS.iter().filter(|t| t.0 == "ci.yml") {
            let body = &wf.jobs.iter().find(|(k, _)| k == job).unwrap_or_else(|| panic!("no job {job}")).1;
            let all = job_steps(body);
            let first = all
                .iter()
                .position(|(n, ..)| steps.contains(&n.as_str()))
                .unwrap_or_else(|| panic!("job {job} has none of its test steps {steps:?}"));
            for (name, cond, _) in &all[first + 1..] {
                if !steps.contains(&name.as_str()) && !["!cancelled()", "always()", "failure()"].iter().any(|g| cond.contains(g)) {
                    bad.push(format!("{job}: {name}"));
                }
            }
        }
        bad
    };
    assert_eq!(unguarded(&text), Vec::<String>::new(), "steps a failed test step would skip");
    let cut = text.replacen(
        "      - name: Dependency policy (cargo deny)\n        if: ${{ !cancelled() && env.PADDOCK_JOB_ABORTED != '1' }}\n",
        "      - name: Dependency policy (cargo deny)\n",
        1,
    );
    assert_ne!(cut, text, "the control found the deny step");
    assert_eq!(unguarded(&cut), vec!["crates: Dependency policy (cargo deny)".to_string()]);
}

/// The commands a `StepFilter::Whole` step must have run after its tests are commands of that step's own phase (the step's
/// `./dev ci run <project> <phase>` line, read through `ci_run::contract::phase_lines`), after its nextest command: a moved or
/// renamed floor fails here, not as a run that can never be graded.
#[test]
fn whole_test_steps_name_commands_of_their_own_phase_after_the_tests() {
    use paddock_dev::plan_since::{StepFilter, TEST_STEPS};
    let text = std::fs::read_to_string(root().join(".gitea/workflows/ci.yml"))
        .unwrap()
        .replace("\r\n", "\n");
    let wf = paddock_dev::plan_gitea::workflow_jobs(&text).expect("ci.yml splits into jobs");
    let mut seen = 0;
    for (_, job, steps, _, filter) in TEST_STEPS.iter().filter(|t| t.0 == "ci.yml") {
        let StepFilter::Whole { after } = filter else { continue };
        let body = &wf.jobs.iter().find(|(k, _)| k == job).unwrap().1;
        let run = job_steps(body)
            .into_iter()
            .find(|(n, ..)| steps.contains(&n.as_str()))
            .map(|(.., r)| r)
            .unwrap();
        let mut words = run
            .strip_prefix("./dev ci run ")
            .unwrap_or_else(|| panic!("{job}: {run}"))
            .split_whitespace();
        let (project, phase) = (words.next().unwrap(), words.next().unwrap());
        let contract = paddock_dev::ci_run::contract::load(&root(), project).unwrap();
        let lines = paddock_dev::ci_run::contract::phase_lines(&contract, project, phase).unwrap();
        let tests = lines.iter().position(|l| l.contains("nextest")).expect("the phase runs nextest");
        for a in *after {
            assert!(
                lines[tests + 1..].iter().any(|l| l.starts_with(a)),
                "{job}: `{a}` is no command of {project} {phase} after its tests: {lines:?}"
            );
            seen += 1;
        }
        // Positive control: a command before the tests is not accepted.
        assert!(!lines[tests + 1..].iter().any(|l| l.starts_with("cd crates")));
    }
    assert!(seen >= 1, "a Whole step was read");
}

/// A rerun of a debrief.yml run's failures (its `since_run` input): the planner can split the file into jobs and read their
/// names and needs, every job but the plan and the tag-only and schedule-only ones asks `rerun_jobs` for itself, the plan job
/// declares every output the planner writes, and the steps the planner narrows are the file's.
#[test]
fn debrief_yml_takes_a_rerun_of_its_failures() {
    use paddock_dev::plan_since::{APP_WORKFLOWS, TEST_STEPS, VITEST_STEPS, job_needs, name_templates};
    let text = std::fs::read_to_string(root().join(".gitea/workflows/debrief.yml"))
        .unwrap()
        .replace("\r\n", "\n");
    let wf = paddock_dev::plan_gitea::workflow_jobs(&text).expect("debrief.yml splits into jobs (no YAML-anchor look-alikes)");
    let templates = name_templates(&text);
    let needs = job_needs(&text).unwrap();
    let app = APP_WORKFLOWS.iter().find(|a| a.file == "debrief.yml").unwrap();
    for (key, body) in &wf.jobs {
        assert!(templates.iter().any(|(k, _)| k == key), "{key} has a name");
        // The page's job makes the page of a rerun too; workflow_steps.rs holds its `if`.
        if ["plan", "run-page"].contains(&key.as_str()) || app.never_manual.contains(&key.as_str()) {
            continue;
        }
        let gate = format!("contains(fromJSON(needs.plan.outputs.rerun_jobs || '[\"{key}\"]'), '{key}')");
        let cond = body
            .lines()
            .find(|l| l.starts_with("    if: "))
            .unwrap_or_else(|| panic!("job {key} has no if"));
        assert!(cond.contains(&gate), "job {key}: its if asks rerun_jobs ({gate})");
        assert!(
            needs.iter().any(|(k, n)| k == key && n.iter().any(|x| x == "plan")),
            "job {key} needs the plan"
        );
    }
    // Not `full_changes`: it names the browser job of older runs (plan_since::APP_WORKFLOWS).
    for k in app.full_only.iter().chain(app.never_manual) {
        assert!(
            wf.jobs.iter().any(|(j, _)| j == k),
            "APP_WORKFLOWS names {k}, which debrief.yml does not have"
        );
    }
    let plan = &wf.jobs.iter().find(|(k, _)| k == "plan").unwrap().1;
    for out in ["rerun_jobs", "rust_test_filter", "rust_test_macos_filter", "frontend_include"] {
        assert!(
            plan.contains(&format!("      {out}: ${{{{ steps.plan.outputs.{out} }}}}")),
            "plan output {out}"
        );
    }
    assert!(plan.contains("PLAN_SINCE_RUN: ${{ github.event.inputs.since_run }}"));
    // The mode line a rerun reads (plan_since::read_full) prints the `full` output's own expression.
    let full = plan
        .lines()
        .find_map(|l| l.strip_prefix("      full: "))
        .expect("the plan job's full output");
    assert!(
        plan.contains(&format!("          PLAN_MODE_FULL: {full}\n")),
        "PLAN_MODE_FULL is the full output's expression"
    );
    assert!(plan.contains(&format!("echo \"{}$PLAN_MODE_FULL\"", paddock_dev::plan_since::MODE_LINE)));
    for (w, job, steps, ..) in TEST_STEPS.iter().filter(|t| t.0 == "debrief.yml") {
        let body = &wf.jobs.iter().find(|(k, _)| k == job).unwrap_or_else(|| panic!("{w} {job}")).1;
        for s in *steps {
            assert!(body.contains(&format!("- name: {s}\n")), "{job} has the step {s}");
        }
        let output = format!("needs.plan.outputs.{}_filter", job.replace('-', "_"));
        assert!(
            body.contains(&format!("RERUN_FILTER: ${{{{ {output} }}}}")),
            "{job} passes its filter"
        );
    }
    for (_, job, steps) in VITEST_STEPS.iter().filter(|t| t.0 == "debrief.yml") {
        let body = &wf.jobs.iter().find(|(k, _)| k == job).unwrap().1;
        for s in *steps {
            assert!(body.contains(&format!("- name: {s}\n")), "{job} has the step {s}");
        }
        assert!(body.contains(&format!(
            "RERUN_INCLUDE: ${{{{ needs.plan.outputs.{}_include }}}}",
            job.replace('-', "_")
        )));
    }
}

/// Every scheduled workflow asks whether a train is in CI before it runs anything (the schedule-skip action, or the plan
/// action, which runs the same command), and no green mark is written for a run that was skipped.
#[test]
fn every_scheduled_workflow_skips_while_a_train_is_in_ci_and_never_marks_a_skipped_run() {
    let mut scheduled = std::collections::BTreeSet::new();
    for (name, text) in crate::workflow_steps::workflows() {
        let events = paddock_dev::gates::ci::workflow_events(&name, &text).unwrap_or_else(|e| panic!("{name}: {e}"));
        if !events.contains("schedule") {
            continue;
        }
        scheduled.insert(name.trim_end_matches(".yml").to_string());
        assert!(
            text.contains(&format!(
                "uses: ./.gitea/actions/schedule-skip\n        with:\n          workflow: {name}\n"
            )) || text.contains(&format!("          schedule-workflow: {name}\n")),
            "{name} does not ask whether a train is in CI, under its own name"
        );
        for line in text
            .lines()
            .filter(|l| l.starts_with("    if: ") && l.contains("success()") && l.contains("schedule"))
        {
            assert!(
                line.contains(".outputs.run == 'true'"),
                "{name}: a mark job ({line}) must also ask that the run was not skipped"
            );
        }
    }
    // The schedules table of docs/ci-schedules.md names exactly the workflows that have a `schedule:` trigger: neither side holds a
    // hand-typed number (ER-42), so adding or deleting one is a change of the file and of its row only.
    let doc = std::fs::read_to_string(root().join("docs/ci-schedules.md"))
        .unwrap()
        .replace("\r\n", "\n");
    let listed: std::collections::BTreeSet<String> = doc
        .lines()
        .skip_while(|l| !l.starts_with("| Workflow | Cron (UTC)"))
        .skip(2)
        .take_while(|l| l.starts_with('|'))
        .filter_map(|l| l.trim_start_matches('|').split('|').next())
        .map(|c| c.trim().to_string())
        .collect();
    assert!(!listed.is_empty(), "the schedules table of docs/ci-schedules.md was found");
    assert_eq!(
        scheduled, listed,
        "the workflows with a schedule trigger, and the rows of docs/ci-schedules.md"
    );
    let plan = std::fs::read_to_string(root().join(".gitea/actions/plan/action.yml")).unwrap();
    assert!(plan.contains("ci schedule-skip"));
    let action = std::fs::read_to_string(root().join(".gitea/actions/schedule-skip/action.yml")).unwrap();
    assert!(action.contains("ci schedule-skip") && action.contains("fail open"));
}

#[test]
fn graph_every_c100_input_glob_marks_conformance_on_the_real_tree_and_an_ordinary_file_does_not() {
    let globs: Vec<&str> = paddock_dev::gates::inputs::GLOBS
        .iter()
        .copied()
        .filter(|g| !g.starts_with(".gitea/"))
        .collect();
    assert!(globs.len() > 15, "a positive control: the glob list is not empty");
    for g in globs {
        let f = g.replace("**/", "").replace("/**", "/x").replace('*', "x");
        assert!(because(&run(&[&f])), "{g} ({f}) marks conformance");
    }
    // (A crate source reaches conformance in the graph: C99 reads every Rust source, a declared additive input.)
    assert!(!because(&run(&["docs/plans/x.md"])));
}

/// Pair P3 (ADR 0022 amendment 2026-11-19), moved here from `contracts` with the rule tables (user decision 178, 2026-11-30): the
/// checks only the Rust host has run in the `paddock` phase of conformance's contract through `./dev conformance`, and that phase is the
/// conformance job's: a retired side takes its trigger with it (the JS runner ran them on every plan), so each input a check reads,
/// every file of its control tree, must run the conformance job in the real tree's plan.
#[test]
fn graph_the_checks_the_rust_host_runs_in_ci_are_in_the_plan_for_every_input_they_read() {
    let root = root();
    let lines = paddock_dev::ci_run::contract::phase_lines(
        &paddock_dev::ci_run::contract::load(&root, "conformance").unwrap(),
        "conformance",
        "paddock",
    )
    .unwrap();
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("./dev conformance ") && l.contains("$PADDOCK_CONFORMANCE_RUST_ARGS")),
        "the paddock phase runs the Rust host: {lines:?}"
    );
    let args = paddock_dev::ci_run::contract::conformance_rust_args_at(&root).unwrap();
    let ids: Vec<&str> = args[args.iter().position(|a| a == "--only").unwrap() + 1].split(',').collect();
    assert!(ids.len() >= 8, "the Rust-only checks (pair P3 and later): {ids:?}");
    let registry = paddock_dev::check::registry();
    let mut inputs = std::collections::BTreeSet::new();
    for id in &ids {
        let check = registry
            .iter()
            .find(|c| c.id() == *id)
            .unwrap_or_else(|| panic!("{id} is in `conformance.rust` and not in the Rust registry"));
        inputs.extend(check.control().files.iter().map(|(p, _)| (*p).to_string()));
    }
    assert!(inputs.len() >= 20, "the controls name the inputs the checks read: {inputs:?}");
    for path in &inputs {
        let plan = plan_of(&[path.as_str()], false);
        // Conformance is in every plan ("conformance always runs", user decision 2026-11-12): the flag is set for a change to an input a
        // check reads, whatever else the plan says. `reaches_conformance` is not asked: it excludes that very reason.
        assert_eq!(
            plan["conformance"], true,
            "a change to {path} (read by a check of the Rust host) must run the conformance job: {}",
            plan["why"]["conformance"]
        );
    }
}

/// The declared inputs among `files`, by the real tree's plan: a file is declared when a project beyond the docs themselves has a
/// reason that names it (a docs-only change reaches the link check only).
fn declared_inputs(files: &[&str]) -> Vec<String> {
    files
        .iter()
        .filter(|f| {
            let plan = plan_of(&[**f], false);
            plan["why"]
                .as_object()
                .is_some_and(|w| w.keys().any(|k| k != "docs" && names_file(&plan, k, f)))
        })
        .map(|f| f.to_string())
        .collect()
}

/// A markdown file that code or tests read is a declared input of the planner (docs/repo-graph.toml): its change reaches the project
/// that reads it, not only the link check. Moved from `contracts` with the rule tables' `DOC_INPUTS` (user decision 178).
#[test]
fn graph_every_markdown_file_that_code_reads_is_a_declared_input() {
    let read = crate::contracts::markdown_that_code_reads(&root());
    assert!(
        read.contains("apps/shell-demo/CHANGELOG.md"),
        "the grep finds the shell demo What's New"
    );
    // Conformance runs in every plan, so a file only a conformance check reads needs no input of its own: C24 reads the REVIEWED.md
    // of the diagrams (the retired rule tables' `Marks::Reviewed` marked the project that is in every plan anyway).
    let files: Vec<&str> = read
        .iter()
        .map(String::as_str)
        .filter(|f| !f.ends_with("/images/REVIEWED.md"))
        .collect();
    let declared = declared_inputs(&files);
    let undeclared: Vec<&&str> = files.iter().filter(|f| !declared.iter().any(|d| d == **f)).collect();
    assert!(
        undeclared.is_empty(),
        "markdown that code reads but no declared input of docs/repo-graph.toml reaches a project: {undeclared:?}"
    );
    for f in ["docs/rules.md", "docs/blocks/first-launch.md", "docs/blocks/readme-skeleton.md"] {
        assert_eq!(declared_inputs(&[f]), [f], "{f}");
    }
    // Positive control: a markdown file nothing declares is named by no project.
    assert!(declared_inputs(&["docs/plans/x.md"]).is_empty());
}

// ---- re-ported from the rule tables' real-tree cases (user decision 178), asserted on the graph's plan ----

#[test]
fn graph_a_crate_nothing_else_uses_marks_only_crates_and_an_app_crate_only_its_app() {
    let g = graph();
    let leaf = g
        .cargo
        .iter()
        .find(|(d, n)| {
            n.workspace == "crates" && d.starts_with("crates/paddock-") && !g.cargo.iter().any(|(_, o)| o.deps.iter().any(|x| x == d))
        })
        .map(|(d, _)| d.to_string())
        .expect("a leaf crate exists");
    let r = run(&[&format!("{leaf}/src/lib.rs")]);
    assert_eq!(r["crates"], true);
    for a in list(&r["apps"]) {
        assert!(
            r["packages"].get(format!("apps/{a}/src-tauri")).is_some() || !r["packages"][format!("apps/{a}/app/src-tauri")].is_null(),
            "{a}"
        );
    }
    let r = run(&["apps/shell-demo/src-tauri/agent/src/main.rs"]);
    assert_eq!(
        (r["apps"].clone(), r["crates"].clone(), r["ui"].clone()),
        (json!(["shell-demo"]), json!(false), json!(true))
    );
    assert_eq!(
        r["packages"]["apps/shell-demo/src-tauri"],
        json!(["paddock-shell-demo", "shell-demo-agent"])
    );
}

#[test]
fn graph_a_generated_ui_file_marks_the_crate_that_checks_it_or_every_crate_when_none_does() {
    let r = run(&["ui/projects/paddock-ui/shell/generated/dialogs.ts"]);
    assert!(r["crates"] == true && r["ui"] == true);
    assert!(list(&r["packages"]["crates"]).contains(&"paddock-dialogs"));
    let unknown = run(&["ui/projects/paddock-ui/shell/generated/no-such-file.json"]);
    assert_eq!(unknown["crates"], true);
    assert!(unknown["packages"]["crates"].as_array().unwrap().len() > 5);
    // The graph treats every file of a `generated` folder as a crate test's output, the hand-written ones too (wider than the retired
    // rule tables, which exempted `public-api.ts` and `ng-package.json`).
    assert_eq!(run(&["ui/projects/paddock-ui/shell/src/public-api.ts"])["crates"], false);
}

#[test]
fn graph_a_per_machine_apps_installer_files_run_c91_and_the_shared_crates_sync_test() {
    for f in [
        "apps/dyno/app/src-tauri/tauri.conf.json",
        "apps/dyno/app/src-tauri/tauri.windows.conf.json",
        "apps/dyno/app/src-tauri/windows/per-machine.json",
        "apps/dyno/app/src-tauri/windows/installer-hooks.nsh",
        "apps/dyno/app/src-tauri/windows/paddock-per-machine.generated.nsh",
    ] {
        let r = run(&[f]);
        assert!(r["conformance"] == true && r["crates"] == true, "{f}");
        // The graph also reaches the apps whose gates run the shared crates' tests (wider than the retired rule tables' `["dyno"]`).
        assert!(list(&r["apps"]).contains(&"dyno"), "{f}");
    }
    let include = run(&["crates/paddock-setup/nsis/paddock-per-machine.nsh"]);
    assert!(include["conformance"] == true && include["crates"] == true);
    let non = run(&["apps/debrief/app/src-tauri/tauri.conf.json"]);
    assert!(non["conformance"] == true, "a per-user app's installer file marks conformance");
}

#[test]
fn graph_a_pull_request_narrows_nextest_to_the_reached_crates() {
    let lib = leg_rows(
        &run(&["apps/shell-demo/src-tauri/src/lib.rs"]),
        MatrixOpts {
            narrow: true,
            webkit: false,
            ..MatrixOpts::default()
        },
        "shell-demo",
    );
    assert_eq!(lib[0]["filter"], "package(=paddock-shell-demo)");
    let agent = leg_rows(
        &run(&["apps/shell-demo/src-tauri/agent/src/main.rs"]),
        MatrixOpts {
            narrow: true,
            webkit: false,
            ..MatrixOpts::default()
        },
        "shell-demo",
    );
    assert_eq!(agent[0]["filter"], "");
    let leg = &legs(&run(&["apps/shell-demo/src-tauri/src/lib.rs"]), MatrixOpts::default())[0];
    assert_eq!(leg["cargo"], "apps/shell-demo/src-tauri");
    assert_eq!(leg["nextest_config"], "crates/.config/nextest-demos.toml");
    assert!(leg["prepare"].as_str().unwrap().contains("npm run shell-demo:build -w ui"));
}

/// The demos left CI (23 December 2026): a shared crate that only a demo's app uses keeps its own tests, in the `crates` project,
/// whatever the demo's state. `paddock-workbench` has no user among the apps but the workbench demo.
#[test]
fn graph_a_crate_only_a_demo_uses_still_runs_its_own_tests() {
    let r = run(&["crates/paddock-workbench/src/lib.rs"]);
    assert_eq!(r["crates"], true, "the crate's own tests run in the crates project: {r}");
    assert!(
        r["packages"]["crates"]
            .as_array()
            .is_none_or(|a| a.iter().any(|p| p == "paddock-workbench")),
        "and a narrowed run holds the crate itself: {}",
        r["packages"]
    );
}

/// A command renamed where Rust reads it must run the specs that hold the page to the name (decision 938 of 2026-12-23): Debrief's
/// dialog contracts are a data file inside `src-tauri`, so a change to it used to run the Rust half only. A rename in a Rust source
/// reaches the page through its generated file (a Rust test fails until it is regenerated), and `ui` reads every Rust source.
#[test]
fn graph_a_renamed_command_runs_the_specs_that_hold_it() {
    let r = run(&["apps/debrief/app/src-tauri/dialog-contracts.json"]);
    assert_eq!(r["kinds"]["debrief"], json!(["rust", "ui"]), "the dialog contract file: {r}");
    let r = run(&["apps/debrief/crates/debrief-plugin-api/units-cases.json"]);
    assert_eq!(r["kinds"]["debrief"], json!(["rust", "ui"]), "the unit cases both sides read: {r}");
    let r = run(&[
        "apps/dyno/app/src-tauri/src/lib.rs",
        "apps/dyno/app/src/app/generated/app-commands.ts",
    ]);
    assert_eq!(r["kinds"]["dyno"], json!(["rust", "ui"]), "a table and its generated names: {r}");
    let r = run(&["crates/paddock-shell/src/lib.rs"]);
    assert_eq!(r["ui"], true, "a shared crate's command table: {r}");
}

#[test]
fn graph_a_ui_change_marks_the_tauri_shells_that_embed_a_ui_build_both_halves() {
    let r = run(&["ui/projects/paddock-ui/shell/src/public-api.ts"]);
    assert_eq!(r["ui"], true);
    // Debrief maps @decryp7/paddock-ui and @decryp7/paddock-e2e to ui/dist in its tsconfig (package 0.4 of the 1.2 plan), as
    // Spotter and Dyno do, so its UI half is marked too (the retired affected.test.mjs said the same).
    assert_eq!(
        names(&r["apps"]),
        ["debrief", "dyno", "pitcrew", "pitwall", "shell-demo", "spotter", "workbench-demo"]
    );
    assert_eq!(r["kinds"]["debrief"], json!(["ui"]));
    assert_eq!(r["kinds"]["spotter"], json!(["ui"]));
    assert_eq!(r["kinds"]["dyno"], json!(["ui"]));
    // The graph marks the UI half of the shell demo only: its Rust tests do not read the UI build (the retired rule tables said both).
    assert_eq!(r["kinds"]["shell-demo"], json!(["ui"]));
}

#[test]
fn graph_an_apps_cargo_toml_and_capabilities_run_conformance_other_app_files_do_not() {
    for f in [
        "apps/shell-demo/src-tauri/capabilities/dialog.json",
        "apps/shell-demo/src-tauri/Cargo.toml",
        "apps/debrief/app/src-tauri/capabilities/dialog.json",
    ] {
        let r = run(&[f]);
        assert_eq!(r["conformance"], true, "{f}");
        // Other apps' gates run C48 on it too in the graph's plan (wider than the rule tables' single app).
        assert!(list(&r["apps"]).contains(&f.split('/').nth(1).unwrap()), "{f}");
    }
    assert_eq!(
        run(&["apps/shell-demo/src-tauri/src/lib.rs"])["conformance"],
        true,
        "planned all the same: conformance always runs"
    );
    // C100 (./dev gates check) reads every README.
    assert_eq!(run(&["apps/shell-demo/README.md"])["conformance"], true);
}

#[test]
fn graph_an_apps_notices_block_names_its_product_and_manifests_and_runs_on_the_linux_legs_only() {
    for (name, config) in &graph().configs {
        if let Some(n) = config.get("notices").filter(|n| !n.is_null()) {
            assert!(
                n["name"].is_string() && n["manifests"].is_array(),
                "{name}: notices needs a name and its Cargo manifests"
            );
        }
    }
    assert!(
        graph().config("pitwall")["notices"].is_object(),
        "Pitwall has a notices block (1.1)"
    );
    let pw = leg_rows(
        &run(&["apps/pitwall/crates/pitwall-core/src/lib.rs"]),
        MatrixOpts::default(),
        "pitwall",
    );
    assert!(pw.len() > 1, "Pitwall has host legs too");
    for l in &pw {
        assert_eq!(l["notices"], if l["os"] == LINUX { "true" } else { "false" }, "{}", l["os"]);
    }
    let action = std::fs::read_to_string(root().join(".gitea/actions/app-gates/action.yml")).unwrap();
    assert!(
        action.contains("scripts/notices.sh\" \"$APP\" --check"),
        "app-gates runs the shared check"
    );
}

#[test]
fn graph_debrief_pacenotes_and_sighter_keep_their_own_shape() {
    let core = run(&["apps/debrief/crates/debrief-core/src/lib.rs"]);
    assert_eq!(
        (core["apps"].clone(), core["kinds"]["debrief"].clone(), core["crates"].clone()),
        (json!(["debrief"]), json!(["rust"]), json!(false))
    );
    assert!(list(&core["packages"]["apps/debrief"]).contains(&"debrief-app"));
    assert!(list(&run(&["apps/debrief/app/src/main.ts"])["kinds"]["debrief"]).contains(&"ui"));
    let proc = run(&["crates/paddock-proc/src/lib.rs"]);
    assert!(
        list(&proc["apps"]).contains(&"debrief"),
        "debrief-store-worker uses paddock-proc by path"
    );
    assert_eq!(proc["kinds"]["debrief"], json!(["rust"]));
    assert_eq!(run(&["apps/debrief/docs/ai/sql-views.md"])["apps"], json!(["debrief"]));
    assert_eq!(run(&["apps/debrief/docs/adr/0001-x.md"])["docs"], true);
    let all = plan_of(&[], true);
    for a in ["pacenotes", "sighter"] {
        assert!(graph().apps.contains(a), "{a} has its paddock.ci.json");
        assert!(!legs(&all, MatrixOpts::default()).iter().any(|l| l["app"] == a), "{a} is no leg");
        let d = run(&[&format!("apps/{a}/docs/x.md")]);
        assert_eq!((d["apps"].clone(), d["docs"].clone()), (json!([]), json!(true)));
    }
    let pitcrew = run(&[".gitea/workflows/pitcrew-release.yml"]);
    assert_eq!(
        (
            pitcrew["apps"].clone(),
            pitcrew["crates"].clone(),
            pitcrew["ui"].clone(),
            pitcrew["all"].clone()
        ),
        (json!(["pitcrew"]), json!(false), json!(false), json!(false))
    );
}

#[test]
fn graph_global_inputs_mark_everything_an_unknown_root_file_too_and_editor_metadata_nothing() {
    for f in ["rust-toolchain.toml", "package.json", ".npmrc", "tsconfig/base.json"] {
        let r = run(&[f]);
        // `all` is the unowned-file flag: a global input reaches every project without it.
        for k in ["crates", "ui", "conformance", "tools"] {
            assert_eq!(r[k], true, "{f} {k}");
        }
        assert_eq!(names(&r["apps"]), apps(), "{f}");
    }
    assert_eq!(run(&["Makefile"])["all"], true);
    for files in [
        vec![".gitignore", "ui/.gitignore", ".editorconfig"],
        vec![".gitea/ISSUE_TEMPLATE/bug.yaml", ".gitea/ISSUE_TEMPLATE/config.yaml"],
    ] {
        let m = run(&files);
        assert_eq!((m["all"].clone(), m["docs"].clone()), (json!(false), json!(false)));
    }
}

#[test]
fn graph_icons_conformance_scripts_ci_image_and_the_developer_tool_mark_what_they_feed() {
    assert_eq!(run(&["icons/shell-demo/shell-demo-macos-1024.png"])["apps"], json!(["shell-demo"]));
    // Apps without a CI workflow yet (pacenotes, sighter) are not planned: every app that has one is.
    for f in ["icons/tools/build.mjs", "conformance/src/checks/C07-release-preflight.mjs"] {
        let got = names(&run(&[f])["apps"]);
        assert!(got.len() >= 5 && got.iter().all(|a| apps().contains(a)), "{f}: {got:?}");
    }
    assert_eq!(run(&["conformance/test/core.test.mjs"])["apps"], json!([]));
    let s = run(&["scripts/new-app.mjs"]);
    assert_eq!(
        (s["tools"].clone(), s["ui"].clone(), s["crates"].clone()),
        (json!(true), json!(true), json!(false))
    );
    let i = run(&["ci-image/Dockerfile"]);
    assert_eq!((i["ciImage"].clone(), i["ui"].clone()), (json!(true), json!(true)));
    let own = run(&["tools/paddock-dev/src/lib.rs"]);
    assert_eq!(
        (
            own["paddockDev"].clone(),
            own["tools"].clone(),
            own["crates"].clone(),
            own["apps"].clone()
        ),
        (json!(true), json!(false), json!(false), json!([]))
    );
    for f in ["dev", "dev.cmd"] {
        let r = run(&[f]);
        assert_eq!((r["paddockDev"].clone(), r["all"].clone()), (json!(true), json!(false)), "{f}");
    }
    assert_eq!(
        run(&["crates/paddock-slots/src/lib.rs"])["paddockDev"],
        true,
        "a path dependency of the tool reaches it"
    );
    assert_eq!(run(&["crates/paddock-cli/src/lib.rs"])["paddockDev"], true);
    assert_eq!(run(&[".cargo/config.toml"])["paddockDev"], true, "global inputs reach it");
    assert_eq!(run(&["tools/bootstrap.sh"])["paddockDev"], false);
}

#[test]
fn graph_scripts_mark_tools_and_ui_never_an_app_and_the_rust_inputs_only_the_rust_builds() {
    for f in ["scripts/new-app.mjs", "scripts/new-app.test.mjs"] {
        let r = run(&[f]);
        assert_eq!(
            (
                r["all"].clone(),
                r["apps"].clone(),
                r["crates"].clone(),
                r["tools"].clone(),
                r["ui"].clone(),
                r["paddockDev"].clone()
            ),
            (json!(false), json!([]), json!(false), json!(true), json!(true), json!(false)),
            "{f}"
        );
    }
    let t = run(&["rust-toolchain.toml"]);
    assert!(t["ui"] == true && t["crates"] == true);
    let cargo_apps: Vec<String> = graph()
        .apps
        .iter()
        .filter(|a| graph().config(a).get("cargo").is_some_and(|c| !c.is_null() && c != ""))
        .cloned()
        .collect();
    for f in [".cargo/config.toml", "lint/clippy.toml"] {
        let r = run(&[f]);
        assert_eq!(
            (
                r["all"].clone(),
                r["ui"].clone(),
                r["crates"].clone(),
                r["paddockDev"].clone(),
                json!(because(&r))
            ),
            (json!(false), json!(false), json!(true), json!(true), json!(false)),
            "{f}"
        );
        assert_eq!(names(&r["apps"]), cargo_apps, "{f}");
        for a in &cargo_apps {
            assert_eq!(r["kinds"][a], json!(["rust"]), "{f} {a}");
        }
    }
}

#[test]
fn graph_pitcrew_has_a_host_leg_per_os_with_the_rust_gates_only_and_a_ui_only_change_adds_none() {
    let rust = leg_rows(
        &run(&["apps/pitcrew/crates/pitcrew-core/src/lib.rs"]),
        MatrixOpts::default(),
        "pitcrew",
    );
    let rows: Vec<(String, bool, bool)> = rust
        .iter()
        .map(|l| {
            (
                l["os"].as_str().unwrap().to_string(),
                l["rust"].as_bool().unwrap(),
                l["ui"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("ubuntu-latest".to_string(), true, false),
            ("windows-latest".to_string(), true, false),
            ("macos-latest".to_string(), true, false)
        ]
    );
    for host in rust.iter().filter(|l| l["os"] != LINUX) {
        for k in ["prepare", "checks", "ui_checks", "angular_dir"] {
            assert_eq!(host[k], "", "the host legs carry no commands: {k}");
        }
    }
    assert!(
        rust.iter()
            .all(|l| l["cargo"] == "apps/pitcrew" && l["process_patterns"].as_str().unwrap().contains("fake_runner"))
    );
    let ui = leg_rows(&run(&["apps/pitcrew/app/src/main.ts"]), MatrixOpts::default(), "pitcrew");
    assert_eq!(ui.len(), 1);
    assert_eq!(ui[0]["angular_dir"], "apps/pitcrew/app");
    assert!(ui[0]["ui_checks"].as_str().unwrap().contains("ng build"));
}

// ---------------------------------------------------------------------------------------------------------------------
// The whole-tree test class (132) runs in the landing run that gates main (`plan_whole_tree`). The case behind
// it: landing run 11113 (2026-12-20) was red on four `graph_` tests and did run them, because a computed import in a spec widened its
// plan to everything (docs/lessons.md); it was caught by that accident only. These tests close the case without the accident; it was
// found by reading, not by a landing that escaped.

/// The nextest filterset of the whole-tree class: one clause per declared cost class (`test_cost::Class`, the one definition).
fn whole_tree_class_clauses() -> Vec<String> {
    paddock_dev::test_cost::Class::ALL.iter().map(|c| c.filter()).collect()
}

#[test]
fn graph_a_landing_run_adds_the_whole_tree_class_to_the_real_plan_of_a_docs_line_a_scss_file_and_an_app_file() {
    // (a) one line in docs/, (b) one .scss in ui/, (c) one app's .ts (shapes like run 11113's change): none reaches paddock-dev itself.
    // docs/rules.md does: a test reads the numbers of its rules.
    for f in [
        "docs/ci-schedules.md",
        "ui/projects/paddock-ui/scss/_tokens.scss",
        "apps/spotter/app/src/test-setup.ts",
    ] {
        let mut r = run(&[f]);
        assert!(
            !r["paddockDev"].as_bool().unwrap_or(false),
            "{f} reaches no paddock-dev file by itself"
        );
        let mut trial = r.clone();
        assert!(paddock_dev::plan_whole_tree::add_to_landing_plan(&mut trial, &[f.to_string()], false).is_none());
        assert_eq!(trial["paddockDev"], r["paddockDev"], "{f}: a trial or branch run adds nothing");
        assert!(paddock_dev::plan_whole_tree::add_to_landing_plan(&mut r, &[f.to_string()], true).is_some());
        assert_eq!(r["paddockDev"], true, "{f}");
        let nextest = r["graph"]["paddock-dev"]["nextest"].as_str().unwrap_or("");
        for clause in whole_tree_class_clauses() {
            assert!(nextest.contains(&clause), "{f}: {nextest:?}");
        }
        let leg = legs(&r, MatrixOpts::default());
        assert!(leg.iter().all(|l| l["app"].is_null() || l["app"] != "paddock-dev"), "{f}: {leg:?}");
    }
    // (d) only prose no audit reads: nothing is added.
    let mut p = run(&["docs/adr/0014-monorepo-under-paddock.md"]);
    let before = p.clone();
    assert!(paddock_dev::plan_whole_tree::add_to_landing_plan(&mut p, &["docs/adr/0014-monorepo-under-paddock.md".into()], true).is_some());
    assert_eq!(p, before);
}

/// `live_` is not in the class on purpose: those tests judge a conformance check over the tree, and the conformance job runs the same
/// checks in every plan (the conformance project is always planned, `plan_graph::plan`), so a red there shows in a job that always runs. Measured in run 11170: 11 to 17
/// tests, 85 to 122 s a Linux leg.
const NOT_IN_THE_CLASS: &str = "live_";

/// A function found by [`functions`]: its name, whether `#[test]` stands on it and its body.
struct Func {
    name: String,
    test: bool,
    body: String,
}

/// The functions of a Rust file's text, read from its code alone: strings, chars and comments are blanked first. Blind spots, named: a macro
/// that generates tests is not seen, and a helper in another file or behind two calls is not followed.
fn functions(text: &str) -> Vec<Func> {
    let code = paddock_dev::check::lex::rust::mask(text);
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = code[from..].find("fn ").map(|i| from + i) {
        let head = at + "fn ".len();
        from = head;
        let within_a_word = code[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_');
        let name: String = code[head..].chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        if within_a_word || name.is_empty() {
            continue;
        }
        let Some(body) = body_after(&code, head) else { continue };
        // What stands between the end of the item before and the `fn` is this function's own: its attributes and its visibility.
        let own = &code[code[..at].rfind([';', '{', '}']).map_or(0, |i| i + 1)..at];
        from = body.end;
        out.push(Func {
            name,
            test: own.contains("#[test]"),
            body: code[body].to_string(),
        });
    }
    out
}

/// The braces that hold the body of the function whose name begins at `head`; `None` for one that is only declared (`fn a();`).
fn body_after(code: &str, head: usize) -> Option<std::ops::Range<usize>> {
    let (mut open, mut depth) = (None, 0usize);
    for (i, c) in code[head..].char_indices().map(|(i, c)| (head + i, c)) {
        match c {
            '{' if depth == 0 => {
                open = Some(i);
                depth = 1;
            }
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth = depth.checked_sub(1)?;
                if let (0, Some(open)) = (depth, open) {
                    return Some(open..i + 1);
                }
            }
            ';' if depth == 0 => return None,
            _ => {}
        }
    }
    None
}

/// Whether `body` calls the free function `name` (`name(` not preceded by an identifier character, `::` or `.`: `Command::new(` is not a
/// call of a helper called `new`).
fn calls(body: &str, name: &str) -> bool {
    let needle = format!("{name}(");
    body.match_indices(&needle).any(|(i, _)| {
        body[..i]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == ':' || c == '.'))
    })
}

/// The tests of one file's text that read the real tree's model and are named for no class: a test whose body (or the body of a helper
/// of the same file it calls) both builds the model (`read_graph(`, `build_world(`, `build_world_in_part(`) and names the real tree's root.
fn unclassed_whole_tree_tests(text: &str) -> Vec<String> {
    const READERS: [&str; 3] = ["read_graph(", "build_world(", "build_world_in_part("];
    const ROOTS: [&str; 3] = ["root()", "repo_root()", "full_tree("];
    let reads = |body: &str| READERS.iter().any(|r| body.contains(r)) && ROOTS.iter().any(|r| body.contains(r));
    let fns = functions(text);
    let helpers: Vec<&str> = fns.iter().filter(|f| !f.test && reads(&f.body)).map(|f| f.name.as_str()).collect();
    fns.iter()
        .filter(|f| f.test && paddock_dev::test_cost::declared(&f.name).is_none() && !f.name.starts_with(NOT_IN_THE_CLASS))
        .filter(|f| reads(&f.body) || helpers.iter().any(|h| calls(&f.body, h)))
        .map(|f| f.name.clone())
        .collect()
}

#[test]
fn tree_a_test_that_reads_the_real_tree_model_is_named_for_the_whole_tree_class() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for dir in ["src", "tests/it"] {
        let mut stack = vec![manifest.join(dir)];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if paddock_testkit::path::is_dir(&p) {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    files.push(p);
                }
            }
        }
    }
    let mut found = Vec::new();
    for f in &files {
        for name in unclassed_whole_tree_tests(&std::fs::read_to_string(f).unwrap()) {
            found.push((f.strip_prefix(manifest).unwrap().display().to_string(), name));
        }
    }
    assert!(
        found.is_empty(),
        "a test that builds the repository model of the real tree must start with `graph_` or `tree_` (src/test_cost.rs), because the \
         whole-tree class runs in the landing run that gates main (132); no exception list exists: {found:?}"
    );
}

#[test]
fn tree_the_whole_tree_audit_sees_a_planted_test_and_a_helper_of_one_level_and_ignores_the_class() {
    // The positive control (ER-33): the signal is hidden by a class name and found without it.
    let planted = "#[test]\nfn plan_reads_everything() {\n    let g = read_graph(&root(), &h).unwrap();\n}\n";
    assert_eq!(unclassed_whole_tree_tests(planted), ["plan_reads_everything"]);
    assert!(unclassed_whole_tree_tests(&planted.replace("plan_reads_everything", "graph_plan_reads_everything")).is_empty());
    assert!(unclassed_whole_tree_tests(&planted.replace("plan_reads_everything", "tree_plan_reads_everything")).is_empty());
    let helper = "fn world() {\n    build_world(&repo_root(), &h);\n}\n#[test]\nfn uses_it() {\n    world();\n}\n";
    assert_eq!(unclassed_whole_tree_tests(helper), ["uses_it"]);
    let method = "fn new() {\n    read_graph(&root(), &h);\n}\n#[test]\nfn builds_a_command() {\n    Command::new(\"git\");\n}\n";
    assert!(
        unclassed_whole_tree_tests(method).is_empty(),
        "a path call of another `new` is not the helper"
    );
    let fixture = "#[test]\nfn reads_a_fixture() {\n    let g = read_graph(d.path(), &h).unwrap();\n}\n";
    assert!(
        unclassed_whole_tree_tests(fixture).is_empty(),
        "a fixture repository is not the real tree"
    );
    assert!(unclassed_whole_tree_tests(&planted.replace("plan_reads_everything", "live_plan")).is_empty());
}

/// The scan reads code, not text: with one brace in a string the body used to run on and take the next function with it, so that function's
/// name and its `#[test]` were never seen.
#[test]
fn the_function_scan_is_not_led_astray_by_a_string_a_comment_or_a_declaration() {
    let seen = |text: &str| functions(text).into_iter().map(|f| (f.name, f.test)).collect::<Vec<_>>();
    let both = [("first".to_string(), true), ("second".to_string(), true)];
    for inside in [
        "let a = \"{\";",
        "let a = '{';",
        "let a = r#\"}\"#;",
        "// a brace {",
        "let a = \"fn no() {\";",
    ] {
        let text = format!("#[test]\nfn first() {{\n    {inside}\n}}\n\n#[test]\nfn second() {{\n    g();\n}}\n");
        assert_eq!(seen(&text), both, "{inside}");
    }
    // A method without a body has none, and the function behind it keeps its own.
    let declared = "trait T {\n    fn a(&self, x: [u8; 2]);\n}\n#[test]\nfn b() {}\n";
    assert_eq!(seen(declared), [("b".to_string(), true)]);
    // `#[test]` may stand above any number of other attributes, and one of the function before is not this one's.
    let far = "#[test]\n#[cfg(unix)]\n#[ignore]\n#[allow(dead_code)]\nfn a() {}\nfn b() {}\n";
    assert_eq!(seen(far), [("a".to_string(), true), ("b".to_string(), false)]);
}

#[test]
fn tree_every_named_whole_tree_walker_is_a_test_that_exists() {
    // A renamed or deleted walker would leave a `test(=name)` clause that selects nothing (the class filter then says nothing, ER-33).
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    for name in paddock_dev::plan_whole_tree::WALKERS {
        let parts: Vec<&str> = name.split("::").collect();
        assert_eq!(
            parts.len(),
            2,
            "{name}: a walker is `<tests/it file>::<test fn>`; a deeper path would be only half checked"
        );
        let (module, test) = (parts[0], parts[1]);
        let text = std::fs::read_to_string(manifest.join("tests/it").join(format!("{module}.rs"))).unwrap();
        let found = functions(&text).iter().any(|f| f.test && f.name == test);
        assert!(
            found,
            "{name}: no #[test] fn {test} in tests/it/{module}.rs; fix WALKERS (plan_whole_tree)"
        );
    }
}
