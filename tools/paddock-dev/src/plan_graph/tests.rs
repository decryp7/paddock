//! The graph's selection mapped into the plan job's outputs (ADR 0117 §5, the wiring), with the controls of the brief: a plumbing
//! change plans the smoke set only, a test-only change only the affected targets and spec files, a foundation change no app, an
//! app code change that app in full, an unowned file everything.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::plan_ci::{MatrixOpts, matrix};
use crate::repo_model::code::TestDecl;
use crate::repo_model::decl::{ProjectDecl, Smoke};
use paddock_repo_graph::Graph;
use paddock_repo_graph::model::nodes::Model;
use paddock_repo_graph::model::{Alters, NodeReach, Reach};

fn app_contract() -> Value {
    json!({"dir": "apps/x", "cargo": "app/src-tauri", "os": ["ubuntu-latest", "macos-latest"],
           "prepare": ["npm run x:prepare"], "checks": ["node scripts/x-check.mjs"], "rustChecks": ["cargo deny check"]})
}

fn graph() -> RepoGraph {
    let mut host = crate::plan::Placements::default();
    host.insert(
        "apps/x".to_string(),
        crate::host_tests::Derived {
            packages: ["x-host".to_string()].into(),
            ..Default::default()
        },
    );
    RepoGraph {
        cargo: Graph::new(),
        npm: Graph::new(),
        apps: ["x".to_string(), "y".to_string()].into_iter().collect(),
        configs: [("x".to_string(), app_contract()), ("y".to_string(), app_contract())].into(),
        host,
        ..Default::default()
    }
}

/// What [`without_a_job`] says when ci.yml has a job for the project `pictures` with this `if:`, or none, and the app `y` has this contract.
/// `pictures` stands in no table of this tool, so only the jobs of ci.yml can say whether one tests it.
fn untested(no_job: Option<&str>, condition: Option<&str>, contract: Value) -> Vec<String> {
    let always = condition == Some("always()");
    let declared = paddock_ci_config::jobs::Declared {
        projects: [
            ("plan", vec!["everything"]),
            ("rust", vec!["crates", "c99"]),
            ("draw", vec!["pictures"]),
        ]
        .into_iter()
        .filter(|(job, _)| *job != "draw" || always)
        .map(|(job, projects)| (job.to_string(), projects.iter().map(ToString::to_string).collect()))
        .collect(),
        project_ids: ["pictures".to_string()].into(),
        ..Default::default()
    };
    let plain = "    runs-on: ubuntu-latest\n";
    let draw = condition.map(|c| format!("  draw:\n    if: {c}\n{plain}")).unwrap_or_default();
    let ci = paddock_ci_config::jobs::model(&format!("jobs:\n  plan:\n{plain}  rust:\n{plain}{draw}"), &declared).unwrap();
    // Two with a job, two whose reason stands in the table, and the one that is asked about.
    let projects: Vec<_> = ["crates", "c99", "icons", "ci-image", "pictures"]
        .map(|id| paddock_repo_graph::model::inputs::ProjectDecl {
            id: id.into(),
            folder: id.into(),
            no_job: no_job.filter(|_| id == "pictures").map(str::to_string),
        })
        .into();
    let mut g = graph();
    g.configs.insert("y".into(), contract);
    without_a_job(&projects, &g, &ci)
}

const WHY: Option<&str> = Some("nobody builds them");
const ASKS: Option<&str> = Some("needs.plan.outputs.pictures == 'true'");

#[track_caller]
fn says(got: &[String], start: &str, word: &str) {
    assert!(got.len() == 1 && got[0].starts_with(start) && got[0].contains(word), "{got:?}");
}

#[test]
fn a_project_that_no_job_tests_is_named_unless_it_says_why() {
    let app = || json!({"cargo": "."});
    says(&untested(None, None, app()), "the project pictures ", "no_job = ");
    assert_eq!(untested(WHY, None, app()), Vec::<String>::new());
    assert_eq!(
        untested(None, Some("always()"), app()),
        Vec::<String>::new(),
        "a job that always runs"
    );
}

/// The plan knows all of these, and that alone makes none of them tested: the job can go out of ci.yml, or come into it.
#[test]
fn a_project_that_the_plan_knows_is_asked_for_its_job_too() {
    let project = |id: &str| paddock_repo_graph::model::inputs::ProjectDecl {
        id: id.into(),
        folder: id.into(),
        no_job: None,
    };
    let ci = |project: &str| {
        let declared = paddock_ci_config::jobs::Declared {
            projects: [("only".to_string(), vec![project.to_string()])].into(),
            ..Default::default()
        };
        paddock_ci_config::jobs::model("jobs:\n  only:\n    runs-on: ubuntu-latest\n", &declared).unwrap()
    };
    let none = RepoGraph::default();
    assert_eq!(without_a_job(&[project("kit")], &none, &ci("kit")), Vec::<String>::new());
    says(
        &without_a_job(&[project("kit")], &none, &ci("crates")),
        "the project kit ",
        "has no CI job",
    );
    assert_eq!(without_a_job(&[project("icons")], &none, &ci("crates")), Vec::<String>::new());
    says(
        &without_a_job(&[project("icons")], &none, &ci("icons")),
        "the project icons ",
        "so its line of WITHOUT_A_JOB",
    );
}

#[test]
fn a_reason_for_no_job_that_is_no_longer_true_is_named() {
    for condition in [ASKS, Some("always()")] {
        says(
            &untested(WHY, condition, json!({"cargo": "."})),
            "the project pictures ",
            "the CI job draw, so its no_job",
        );
    }
}

#[test]
fn a_job_that_waits_for_an_output_that_the_plan_never_writes_is_named() {
    let got = untested(None, ASKS, json!({"cargo": "."}));
    says(&got, "the CI job draw ", "needs.plan.outputs.pictures, which the plan never writes");
}

#[test]
fn an_app_that_gives_ci_nothing_to_run_is_named_unless_it_says_why() {
    for (contract, word) in [
        (json!({"$comment": "docs only"}), "gives CI nothing to run"),
        (json!({"checks": [], "noJob": " "}), "gives CI nothing to run"),
        (json!({"noJob": true}), "gives CI nothing to run"),
        (json!({"noJob": "docs only", "cargo": "."}), "is not true any more"),
    ] {
        says(&untested(WHY, None, contract), "the app y ", word);
    }
    for contract in [
        json!({"workflow": "y.yml"}),
        json!({"cargo": "."}),
        json!({"prepare": ["true"]}),
        json!({"checks": ["true"]}),
        json!({"noJob": "docs only"}),
    ] {
        assert_eq!(untested(WHY, None, contract.clone()), Vec::<String>::new(), "{contract}");
    }
}

fn world() -> World {
    let mut decls = BTreeMap::new();
    let mut tests = TestDecl {
        project: "app:x".into(),
        dir: "apps/x".into(),
        ..TestDecl::default()
    };
    tests.runners.insert("vitest".into(), vec!["apps/x/app/src/**/*.spec.ts".into()]);
    tests
        .runners
        .insert("playwright".into(), vec!["apps/x/app/e2e/**/*.spec.ts".into()]);
    decls.insert(
        "app:x".to_string(),
        ProjectDecl {
            tests,
            smoke: Some(Smoke {
                phases: vec!["prepare".into(), "checks".into()],
                nextest: "package(=x-core)".into(),
            }),
            whole: false,
            reads: BTreeMap::new(),
        },
    );
    World {
        inputs: Default::default(),
        files: Vec::new(),
        model: Model::new(),
        smoke: ["app:x".to_string()].into(),
        whole: BTreeSet::new(),
        decls,
        errors: Vec::new(),
        test_reads: std::sync::Arc::default(),
    }
}

fn hit(reach: Reach, rust: bool, ui: bool) -> NodeReach {
    NodeReach {
        reach,
        kinds: [reach].into_iter().collect(),
        rust,
        ui,
        why: vec!["a reason".into()],
        alters: Some(Alters::Yes),
    }
}

fn lint() -> Vec<String> {
    vec!["fmt".into(), "lint".into()]
}

fn legs_of(plan: &Value, g: &RepoGraph) -> Vec<Value> {
    let legs = matrix(
        plan,
        g,
        MatrixOpts {
            narrow: false,
            full_os: false,
        },
    )
    .unwrap();
    narrow_app_legs(legs, plan, g).unwrap()
}

fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn a_plumbing_change_plans_the_smoke_set_only() {
    let mut r = Reached::default();
    r.nodes.insert("app:x".into(), hit(Reach::Plumbing, true, true));
    let (g, w) = (graph(), world());
    let p = plan(&r, &w, &g, &root(), &lint());
    assert_eq!(p["apps"], json!(["x"]));
    assert_eq!(p["graph"]["app:x"]["modes"], json!(["smoke"]));
    let legs = legs_of(&p, &g);
    let linux = legs.iter().find(|l| l["os"] == LINUX).unwrap();
    assert_eq!(linux["filter"], "package(=x-core)");
    assert_ne!(linux["checks"], "");
    assert_eq!(linux["rust_checks"], "", "a phase the smoke set does not name");
    assert!(linux.get("tests_only").is_none(), "a smoke run keeps the gates");
    assert_eq!(linux["graph_filter"], "true", "the graph's filterset fails on no test (P2-2)");
    assert!(
        legs.iter().any(|l| l["os"] == "macos-latest"),
        "a plumbing change runs on every OS the app declares"
    );
    assert_eq!(selection_output(&p)["app:x"]["phases"], json!(["checks", "prepare"]));
    assert_eq!(partial_projects(&p).0, BTreeSet::from(["app:x".to_string()]));
    // Control: without a declared smoke set the same reach runs the app in full.
    let mut w2 = world();
    w2.smoke.clear();
    let p2 = plan(&r, &w2, &g, &root(), &lint());
    assert!(p2["graph"].get("app:x").is_none() && p2["apps"] == json!(["x"]));
}

#[test]
fn a_test_only_change_passes_only_the_affected_targets_and_spec_files() {
    let mut r = Reached::default();
    r.nodes.insert("app:x".into(), hit(Reach::Test, true, true));
    r.targets.insert(
        "app:x".into(),
        ["nextest:x-core::it".to_string(), "vitest:apps/x/app".to_string()].into(),
    );
    r.test_files.insert(
        "app:x".into(),
        [
            "apps/x/app/src/a.spec.ts".to_string(),
            "apps/x/crates/core/tests/it/t.rs".to_string(),
        ]
        .into(),
    );
    let (mut g, w) = (graph(), world());
    // The checks are the phase that a spec file's runner stands in.
    g.configs.get_mut("x").unwrap()["checks"] = json!(["cd apps/x/app", "npx ng test --watch=false --coverage"]);
    let p = plan(&r, &w, &g, &root(), &lint());
    let d = &p["graph"]["app:x"];
    assert_eq!(d["modes"], json!(["affected"]));
    assert_eq!(d["nextest"], "binary_id(=x-core::it)");
    assert_eq!(
        d["narrow"]["files"],
        json!({"vitest": ["apps/x/app/src/a.spec.ts"]}),
        "Rust files go by target"
    );
    assert_eq!(
        d["narrow"]["phases"],
        json!(["checks", "prepare"]),
        "the phase whose runner has the file, and the preparation"
    );
    let legs = legs_of(&p, &g);
    assert_eq!(legs.len(), 1, "no macOS leg (x-core holds no host code): {legs:?}");
    // The gates (fmt, clippy) still run: no rerun semantics (review round 2 P2-1); the filterset goes through its own channel (P2-2).
    assert!(legs[0].get("tests_only").is_none(), "{:?}", legs[0]);
    assert_eq!(
        (
            legs[0]["graph_filter"].as_str(),
            legs[0]["filter"].as_str(),
            legs[0]["rust"].as_bool()
        ),
        (Some("true"), Some("binary_id(=x-core::it)"), Some(true))
    );
    assert_eq!(legs[0]["rust_checks"], "", "the Rust checks have no affected file");
    // Control: a reached target in a package with OS-specific code keeps the host leg.
    r.targets.get_mut("app:x").unwrap().insert("nextest:x-host".into());
    let p = plan(&r, &w, &g, &root(), &lint());
    assert!(legs_of(&p, &g).iter().any(|l| l["os"] == "macos-latest"));
    assert_eq!(partial_projects(&p).1, BTreeSet::from(["app:x".to_string()]));
}

#[test]
fn a_foundation_change_plans_no_app_and_an_app_change_plans_it_in_full() {
    let mut r = Reached::default();
    r.nodes.insert("paddock-dev".into(), hit(Reach::Code, true, false));
    r.nodes.insert("conformance".into(), hit(Reach::Code, true, true));
    r.nodes.insert("docs".into(), hit(Reach::Docs, false, false));
    let (g, w) = (graph(), world());
    let p = plan(&r, &w, &g, &root(), &lint());
    assert_eq!(p["apps"], json!([]));
    assert_eq!((p["paddockDev"].as_bool(), p["crates"].as_bool()), (Some(true), Some(false)));
    assert!(legs_of(&p, &g).is_empty(), "no app leg");
    // An app's code: that app in full, its Rust half as reached; the other app does not run.
    r.nodes.insert("app:x".into(), hit(Reach::Code, true, false));
    let p = plan(&r, &w, &g, &root(), &lint());
    assert_eq!((p["apps"].clone(), p["kinds"]["x"].clone()), (json!(["x"]), json!(["rust"])));
    assert!(p["graph"].get("app:x").is_none(), "full: not narrowed");
    let legs = legs_of(&p, &g);
    assert!(legs.iter().all(|l| l["filter"] == "" && l.get("tests_only").is_none()));
    assert!(selection_output(&p).as_object().unwrap().is_empty() && partial_projects(&p) == Default::default());
}

#[test]
fn an_unowned_file_plans_everything_in_full() {
    let mut r = Reached {
        everything: true,
        unowned: vec!["Mystery".into()],
        ..Reached::default()
    };
    for id in ["app:x", "app:y", "crates", "tools", "paddock-dev"] {
        r.nodes.insert(id.into(), NodeReach::full("fail closed"));
    }
    let (g, w) = (graph(), world());
    let p = plan(&r, &w, &g, &root(), &lint());
    assert_eq!(p["all"], true);
    assert_eq!(p["apps"], json!(["x", "y"]));
    assert!(p["graph"].as_object().unwrap().is_empty(), "nothing narrowed");
    assert_eq!(p["kinds"]["x"], json!(["rust"]));
}

#[test]
fn the_workspace_legs_run_the_selected_tests_and_a_selection_without_rust_tests_keeps_one_leg() {
    let legs: Vec<Value> = ["ubuntu-latest", "windows-latest", "macos-latest"]
        .iter()
        .map(|os| json!({"os": os, "test_packages": "", "test_filter": "", "test_skip": ""}))
        .collect();
    let mut g = graph();
    g.host.insert(
        "crates".into(),
        crate::host_tests::Derived {
            packages: ["paddock-proc".to_string()].into(),
            ..Default::default()
        },
    );
    // A smoke set: the Linux leg, its filterset in `test_filter` (the member channel: no test found fails, P2-2).
    let p = json!({"graph": {"crates": {"nextest": "package(=paddock-proc)", "affectedOnly": false, "targets": []}}});
    let out = narrow_workspace_legs(legs.clone(), &p, &g, "crates", "crates").unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(
        (out[0]["test_filter"].as_str(), out[0].get("filter")),
        (Some("package(=paddock-proc)"), None)
    );
    // Affected targets: a host leg only for a package with OS-specific code, testing that package.
    let p =
        json!({"graph": {"crates": {"nextest": "binary_id(=paddock-proc)", "affectedOnly": true, "targets": ["nextest:paddock-proc"]}}});
    let out = narrow_workspace_legs(legs.clone(), &p, &g, "crates", "crates").unwrap();
    assert_eq!(out.len(), 3, "paddock-proc holds OS code: every OS");
    assert_eq!(out[2]["test_packages"], "paddock-proc");
    let p = json!({"graph": {"crates": {"nextest": "binary_id(=paddock-a)", "affectedOnly": true, "targets": ["nextest:paddock-a"]}}});
    assert_eq!(
        narrow_workspace_legs(legs.clone(), &p, &g, "crates", "crates").unwrap().len(),
        1,
        "no host code: Linux only"
    );
    // No Rust test in the selection: the Linux leg keeps its gates and skips its tests, never a filter that selects none.
    let p = json!({"graph": {"crates": {"nextest": "", "affectedOnly": false, "targets": []}}});
    let out = narrow_workspace_legs(legs.clone(), &p, &g, "crates", "crates").unwrap();
    assert_eq!(
        (out.len(), out[0]["test_skip"].as_str(), out[0]["test_filter"].as_str()),
        (1, Some("true"), Some(""))
    );
    // Control: a project in full keeps its legs as they are.
    assert_eq!(
        narrow_workspace_legs(legs.clone(), &json!({"graph": {}}), &g, "crates", "crates").unwrap(),
        legs
    );
}

#[test]
fn a_test_only_change_keeps_the_lint_and_format_phases() {
    // Review round 2, P2-1: the reached project's lint and format phases run beside its affected tests.
    let (g, mut w) = (graph(), world());
    w.decls.insert("crates".into(), Default::default());
    let mut r = Reached::default();
    r.nodes.insert("crates".into(), hit(Reach::Test, true, false));
    r.targets.insert("crates".into(), ["nextest:paddock-proc".to_string()].into());
    let p = plan(&r, &w, &g, &root(), &lint());
    assert_eq!(
        p["graph"]["crates"]["narrow"]["phases"],
        json!(["fmt"]),
        "the crates contract's lint phase: {}",
        p["graph"]
    );
    // Control: without declared lint phases nothing of them is kept.
    let p = plan(&r, &w, &g, &root(), &[]);
    assert_eq!(p["graph"]["crates"]["narrow"]["phases"], json!([]));
}

/// A project is narrowed by its contract. One that cannot be read, or whose lines cannot be, gives no narrowing: the project runs whole.
#[test]
fn a_project_whose_contract_cannot_be_read_runs_whole() {
    let (g, mut w) = (graph(), world());
    let mut decl = ProjectDecl::default();
    decl.tests.runners.insert("vitest".into(), vec!["crates/**/*.spec.ts".into()]);
    w.decls.insert("crates".into(), decl);
    let mut r = Reached::default();
    r.nodes.insert("crates".into(), hit(Reach::Test, true, false));
    r.targets.insert("crates".into(), ["nextest:paddock-proc".to_string()].into());
    let of = |r: &Reached, text: &str| {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("crates")).unwrap();
        std::fs::write(d.path().join("crates/paddock.ci.json"), text).unwrap();
        let p = plan(r, &w, &g, d.path(), &lint());
        assert_eq!(p["crates"], true, "it runs");
        p["graph"].get("crates").cloned()
    };
    assert!(of(&r, r#"{"fmt": ["cargo fmt"]}"#).is_some(), "control: narrowed");
    assert_eq!(of(&r, "{"), None);
    // A line of one phase that cannot be read, beside the phase that has the file.
    r.test_files.insert("crates".into(), ["crates/a.spec.ts".to_string()].into());
    let unit = r#""unit": ["npx ng test --watch=false"]"#;
    assert!(of(&r, &format!("{{{unit}}}")).is_some(), "control: narrowed to the file");
    let (whole, said) = crate::log_text::heard(|| of(&r, &format!(r#"{{{unit}, "other": ["cd $HOME", "npx ng test --watch=false"]}}"#)));
    assert_eq!(whole, None);
    assert!(
        said.contains("crates runs whole: the lines of its phase `other` are not known"),
        "{said}"
    );
}

/// The declared scope of a landing (or push) whose need is its own diff, through the planner's own call
/// ([`declare_selected_legs`], as `plan_cmd` makes it) over the OS of the legs [`narrow_workspace_legs`] kept.
fn landing_declared(plan: &Value, ran_oses: &[&str]) -> crate::run_scope::Declared {
    use crate::run_scope::{Scope, ci_scope};
    let legs: Vec<Value> = ["ubuntu-latest", "windows-latest", "macos-latest"]
        .iter()
        .map(|os| json!({"os": os, "test_packages": "", "test_filter": "", "test_skip": ""}))
        .collect();
    let kept = narrow_workspace_legs(legs, plan, &graph(), "crates", "crates").unwrap();
    let oses: BTreeMap<&str, BTreeSet<String>> = [("crate", legs_oses(&kept))].into();
    let all: BTreeSet<String> = ["crates", "crate@ubuntu-latest", "crate@windows-latest", "crate@macos-latest"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (smoke, _) = partial_projects(plan);
    let ran_jobs: BTreeSet<String> = all
        .iter()
        .filter(|j| j.split_once('@').is_none_or(|(_, os)| ran_oses.contains(&os)))
        .cloned()
        .collect();
    let mut ran = Scope {
        jobs: ran_jobs,
        whole: true,
        smoke,
        ..Scope::default()
    };
    let mut need = Scope {
        jobs: all,
        whole: true,
        ..Scope::default()
    };
    declare_selected_legs(&mut ran, &mut need, true, true, &oses);
    ci_scope(ran, false, need, false)
}

#[test]
fn a_landing_that_smoke_tests_crates_needs_only_the_legs_its_selection_runs_and_one_that_changes_crates_needs_every_os() {
    // Train y (run 9243): the train did not touch crates, the landing plan gave crates a smoke set, its `crate` job ran on Linux
    // only, but the need asked for crate@macos-latest and crate@windows-latest too, so `lands()` could never hold.
    let smoke =
        json!({"graph": {"crates": {"nextest": "package(=paddock-proc)", "affectedOnly": false, "targets": [], "modes": ["smoke"]}}});
    let d = landing_declared(&smoke, &["ubuntu-latest"]);
    assert_eq!(d.lands(), Ok(()), "the smoke selection's own legs are what the landing needs");
    assert!(d.complete().is_err(), "a smoke run lands but is never complete");
    // Control: a train that changes crates runs them in full, so the landing needs every OS, and a run without the macOS leg fails.
    let full = json!({"graph": {}});
    assert_eq!(
        landing_declared(&full, &["ubuntu-latest", "windows-latest", "macos-latest"]).lands(),
        Ok(())
    );
    let missing = landing_declared(&full, &["ubuntu-latest", "windows-latest"]).lands();
    assert!(missing.as_ref().is_err_and(|e| e.contains("crate@macos-latest")), "{missing:?}");
    // Control: the whole tree's need (a member run, a tag, a whole dispatch) is never narrowed, whatever the selection kept.
    let oses: BTreeMap<&str, BTreeSet<String>> = [("crate", BTreeSet::from(["ubuntu-latest".to_string()]))].into();
    let mut need = crate::run_scope::Scope {
        jobs: BTreeSet::from(["crate@ubuntu-latest".to_string(), "crate@macos-latest".to_string()]),
        ..crate::run_scope::Scope::default()
    };
    let mut ran = need.clone();
    declare_selected_legs(&mut ran, &mut need, true, false, &oses);
    assert!(need.jobs.contains("crate@macos-latest") && !ran.jobs.contains("crate@macos-latest"));
}

/// A graph with two Cargo workspaces, for the grade fields.
fn cargo_graph() -> RepoGraph {
    use paddock_repo_graph::Node;
    let node = |name: &str, ws: &str| Node {
        name: name.into(),
        workspace: ws.into(),
        deps: Vec::new(),
    };
    let mut cargo = Graph::new();
    cargo.insert("crates/paddock-a", node("paddock-a", "crates"));
    cargo.insert("crates/paddock-b", node("paddock-b", "crates"));
    cargo.insert("apps/x/app/src-tauri", node("x-core", "apps/x"));
    RepoGraph { cargo, ..graph() }
}

#[test]
fn the_grade_fields_come_from_the_model_alone() {
    let mut r = Reached::default();
    let reason = |alters| NodeReach {
        alters,
        ..hit(Reach::Code, true, true)
    };
    r.nodes.insert("crates".into(), reason(Some(Alters::PerPackage)));
    r.nodes.insert("app:x".into(), reason(Some(Alters::No)));
    // Conformance is in every plan for a reason that alters: never graded by package, whatever its reached reasons say.
    r.nodes.insert("conformance".into(), reason(Some(Alters::No)));
    r.nodes.insert("ui".into(), reason(Some(Alters::Yes)));
    r.nodes.insert("tools".into(), reason(None));
    r.nodes.insert("docs".into(), hit(Reach::Docs, false, false));
    r.docs = true;
    r.grade_crates = ["crates/paddock-b".to_string(), "apps/x/app/src-tauri".to_string()].into();
    let (g, w) = (cargo_graph(), world());
    let p = plan(&r, &w, &g, &root(), &lint());
    // The packages a change can alter the tests of, by workspace; the plan's own `packages` is a different list (what runs).
    assert_eq!(p["gradePackages"], json!({"crates": ["paddock-b"], "apps/x": ["x-core"]}), "{p}");
    // The projects whose every reason beyond Cargo cannot alter a test, or only for the named packages; docs is no project.
    assert_eq!(p["packageGraded"], json!(["app:x", "crates"]), "{p}");
    assert_eq!(p["docs"], json!(true), "a documentation file changed");
    // Control: nothing graded, no docs node: the field is absent, gradePackages still answers, docs is false.
    let mut r = Reached::default();
    r.nodes.insert("ui".into(), reason(Some(Alters::Yes)));
    let p = plan(&r, &w, &g, &root(), &lint());
    assert!(p.get("packageGraded").is_none(), "{p}");
    assert_eq!((p["gradePackages"].clone(), p["docs"].clone()), (json!({}), json!(false)), "{p}");
}

/// The plan `--ci` answers when the model cannot be built: every project and app in full, in the shape of the graph's own plan for an
/// `everything` reach, so the matrix and the scope read it as they read that plan (fail closed).
#[test]
fn the_whole_plan_runs_every_project_and_app_in_full_and_gives_the_matrix_what_everything_gives_it() {
    let g = graph();
    let whole = whole(&g, "everything (a control)");
    assert_eq!(whole["all"], true);
    for (key, _) in project_keys() {
        assert_eq!(whole[key], true, "{key}");
    }
    assert_eq!(whole["apps"], json!(["x", "y"]));
    assert_eq!(whole["kinds"], json!({"x": ["rust"], "y": ["rust"]}));
    assert_eq!(whole["cargoOnly"], json!([]), "no project runs a subset of its packages");
    assert_eq!(whole["why"]["app:x"], json!(["everything (a control)"]));
    assert!(crate::plan::reaches_conformance(&whole), "the reason of conformance is its own");
    // The graph's own plan of an `everything` reach carries the same project flags, apps and halves.
    let mut reached = Reached {
        everything: true,
        ..Reached::default()
    };
    for id in [
        "crates",
        "kit",
        "conformance",
        "c99",
        "tools",
        "icons",
        "ci-image",
        "paddock-dev",
        "app:x",
        "app:y",
    ] {
        reached.nodes.insert(id.into(), NodeReach::full("everything"));
    }
    let planned = plan(&reached, &world(), &g, &root(), &lint());
    for key in [
        "all",
        "crates",
        "kit",
        "conformance",
        "c99",
        "tools",
        "icons",
        "ciImage",
        "paddockDev",
        "apps",
        "kinds",
    ] {
        assert_eq!(whole[key], planned[key], "{key}");
    }
    // Control: a plan that is not whole differs (the check can see a difference).
    assert_ne!(plan(&Reached::default(), &world(), &g, &root(), &lint())["all"], whole["all"]);
}

/// The plan a change to one crate's test files only gets (it narrows by test target): `crates` reached, `packages` empty.
fn crates_test_only_plan(binary: &str) -> Value {
    let mut r = Reached::default();
    r.nodes.insert("crates".into(), hit(Reach::Test, true, false));
    r.targets.insert("crates".into(), [format!("nextest:{binary}")].into());
    let (g, w) = (cargo_graph(), world());
    plan(&r, &w, &g, &root(), &lint())
}

/// ER-21, instance 2: the graph plans `"packages": {}` for a change to a crate's test files only, while it says `crates: true`. The
/// plan names the reached package in the narrowed record too, and the one accessor reads it from there.
#[test]
fn a_test_only_change_names_its_package_in_the_graph_record() {
    let p = crates_test_only_plan("paddock-a::it");
    assert_eq!((p["crates"].clone(), p["packages"].clone()), (json!(true), json!({})), "{p}");
    assert_eq!(p["graph"]["crates"]["targetPackages"], json!({"crates": ["paddock-a"]}), "{p}");
}

/// Decision 861 of 2026-12-21: the dev tool's whole row is a job of the counting run. `paddock-dev` declares `graph.whole`, so whatever
/// reaches it (a plumbing change that would be its smoke set, a test-only change that would be its affected targets, its code) plans the
/// project in full, and a change that reaches only an app does not plan it. Controls: without the declaration the same reaches narrow it
/// (the smoke set, the affected targets), so the full plan comes from the declaration and nothing else.
#[test]
fn a_project_that_declares_whole_runs_in_full_for_every_reach_and_one_nothing_reached_stays_out() {
    let whole_world = |declared: bool| {
        let mut w = world();
        let mut tests = TestDecl {
            project: "paddock-dev".into(),
            dir: "tools/paddock-dev".into(),
            ..TestDecl::default()
        };
        tests.runners.insert("nextest".into(), vec!["tools/paddock-dev/tests/**".into()]);
        w.decls.insert(
            "paddock-dev".into(),
            ProjectDecl {
                tests,
                smoke: (!declared).then(|| Smoke {
                    phases: Vec::new(),
                    nextest: "binary_id(paddock-dev::it) & test(/^contracts::/)".into(),
                }),
                whole: declared,
                reads: BTreeMap::new(),
            },
        );
        if declared {
            w.whole.insert("paddock-dev".into());
        } else {
            w.smoke.insert("paddock-dev".into());
        }
        w
    };
    let g = graph();
    let plan_of = |reach: Reach, w: &World| {
        let mut r = Reached::default();
        r.nodes.insert("paddock-dev".into(), hit(reach, true, false));
        if reach == Reach::Test {
            r.targets
                .insert("paddock-dev".into(), ["nextest:paddock-dev::it".to_string()].into());
        }
        plan(&r, w, &g, &root(), &lint())
    };
    for reach in [Reach::Plumbing, Reach::Test, Reach::Code] {
        let p = plan_of(reach, &whole_world(true));
        assert_eq!(p["paddockDev"], json!(true), "{reach:?}: {p}");
        assert!(
            p["graph"].get("paddock-dev").is_none(),
            "{reach:?}: the whole project has no narrowed record: {p}"
        );
    }
    // Controls: the same reaches narrow a project that does not declare `whole`.
    let smoke = plan_of(Reach::Plumbing, &whole_world(false));
    assert_eq!(smoke["graph"]["paddock-dev"]["modes"], json!(["smoke"]), "{smoke}");
    let affected = plan_of(Reach::Test, &whole_world(false));
    assert_eq!(affected["graph"]["paddock-dev"]["modes"], json!(["affected"]), "{affected}");
    // A change that reaches only an app does not plan the dev tool.
    let mut r = Reached::default();
    r.nodes.insert("app:x".into(), hit(Reach::Code, true, true));
    let app_only = plan(&r, &whole_world(true), &g, &root(), &lint());
    assert_eq!(app_only["paddockDev"], json!(false), "{app_only}");
}

/// `apply_whole` leaves a project nothing reached skipped (a docs reach is no reach) and clears every narrowing of one that was.
#[test]
fn apply_whole_only_widens_a_project_that_was_reached() {
    let mut sel = BTreeMap::from([
        (
            "a".to_string(),
            Selection {
                smoke: true,
                phases: ["checks".to_string()].into(),
                ..Selection::default()
            },
        ),
        ("b".to_string(), Selection::default()),
    ]);
    apply_whole(&mut sel, &["a".to_string(), "b".to_string()].into());
    assert!(sel["a"].full && !sel["a"].smoke && sel["a"].phases.is_empty() && sel["a"].affected.is_empty());
    assert!(sel["b"].skip(), "not reached stays out");
}
