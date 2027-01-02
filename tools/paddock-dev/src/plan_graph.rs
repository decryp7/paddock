//! The repository graph decides the CI plan (ADR 0117 §5 and §8, the wiring): `./dev plan --ci` asks the graph's `selection` and
//! maps it into the outputs the jobs already read, so the jobs change by one passed-through value each.
//!
//! | Selection of a project | What the plan job writes |
//! |---|---|
//! | `full` | the project's flag (an app: its legs, with the Rust half when the change reaches it), as the plan job always wrote it |
//! | `smoke` | the flag; the declared smoke phases in `selection` (`./dev ci run` skips the others); the smoke filterset as the leg `filter` (apps: member semantics, the gates run) or the `crate`/`paddock-dev` leg `filter` |
//! | `affected` | the flag; a nextest filterset of the reached targets (`binary_id(=..)`) through the graph's own channel (`graph_filter`, `test_filter`: no test found fails), lint and format phases kept; the affected spec files per runner in `selection` (Vitest `--include`, Playwright and `node --test` file arguments); only the phases whose test runners have an affected file |
//! | `phases` | the flag; those contract phases in `selection` |
//! | `installers` | `--app <app>` answers `true` (rule 54); the app's smoke set or suite runs beside it as above |
//! | per OS | an app's or the crates' host legs run for `full` and `smoke`; for `affected` only when a reached target's package holds OS-specific code (the derived placement, `select_os`) |
//! | per package (G11) | a `full` project keeps the existing package filters (`package_filter`, a member run's reached packages) |
//!
//! A narrowed project is named in the `selection` output and in the run's declared scope (`ran.smoke`, `ran.affected`, ADR 0113
//! v2), so a smoke or affected run is never counted complete; `partial=true` tells the old report-only line the same.
//!
//! The one planner (user decision 178, 2026-11-30): `docs/repo-graph.toml` `[planner]` ([`crate::repo_inputs::planner`]) holds only the
//! lint phases; there is no switch back to the rule tables.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::ci_run::select::{Narrow, narrow_lines};
use crate::log_text::or_warn;
use crate::plan::RepoGraph;
use crate::plan_ci::LINUX;
use crate::repo_model::World;
use paddock_ci_config::jobs::{JobModel, PROJECT_OUTPUTS};
use paddock_env::{There, there};
use paddock_repo_graph::GraphError;
use paddock_repo_graph::model::glob;
use paddock_repo_graph::model::{Alters, Reached, Selection, selection};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The outputs the plan job writes only under the graph planner: the narrowed projects and whether the run is partial.
pub const OUTPUTS: [&str; 2] = ["selection", "partial"];

/// The projects that the plan knows and no job of ci.yml tests: the plan's key, the id, and why. The reasons move to `no_job` of
/// docs/repo-graph.toml with the change after the one that made that key: until it has landed, main's tool refuses the file with it.
const WITHOUT_A_JOB: [(&str, &str, &str); 2] = [
    (
        "icons",
        "icons",
        "pictures and their sources; each app that copies one is tested with its copy",
    ),
    (
        "ciImage",
        "ci-image",
        "ci-image.yml builds the image when somebody starts it, and the jobs of ci.yml run in it",
    ),
];

/// The plan's project keys and the project ids they stand for: those of ci.yml's outputs, and the two that no job tests.
pub fn project_keys() -> impl Iterator<Item = (&'static str, &'static str)> {
    let without = WITHOUT_A_JOB.iter().map(|(key, id, _)| (*key, *id));
    PROJECT_OUTPUTS.iter().map(|(_, id, key)| (*key, *id)).chain(without)
}

/// What no CI job tests and nobody gave a reason for. Of `projects`: one without a job in `model` (ci.yml) and without `no_job`, or with both. Of
/// the apps: one whose contract gives CI nothing to run and has no `noJob`, or has both. Empty: each of them is tested, or says why not.
pub fn without_a_job(projects: &[paddock_repo_graph::model::inputs::ProjectDecl], graph: &RepoGraph, model: &JobModel) -> Vec<String> {
    let declared = crate::repo_inputs::FILE;
    let untested = projects.iter().filter_map(|p| {
        // The plan writes an output for its own keys only: a job that asks for another one never runs.
        let output = format!("needs.plan.outputs.{}", p.id.replace('-', "_"));
        let mut jobs = model.jobs.iter().filter(|j| j.projects.contains(&p.id));
        let planned = project_keys().any(|(_, id)| id == p.id);
        let known = WITHOUT_A_JOB.iter().find(|(_, id, _)| *id == p.id);
        let place = match (&p.no_job, known) {
            (Some(_), _) => Some(format!("no_job in {declared}")),
            (None, Some(_)) => Some("line of WITHOUT_A_JOB in tools/paddock-dev/src/plan_graph.rs".to_string()),
            (None, None) => None,
        };
        match (place, jobs.next()) {
            (Some(place), Some(job)) if p.id.is_empty() => Some(format!(
                "the project {} has the CI job {}, so its {place} is not true any more. Take the line out",
                p.id, job.id
            )),
            (None, Some(job)) if p.id.is_empty() && job.condition.as_ref().is_some_and(|c| c.contains(&output)) => Some(format!(
                "the CI job {} of the project {} waits for {output}, which the plan never writes. Add the project to PROJECT_OUTPUTS in crates/paddock-ci-config/src/jobs.rs",
                job.id, p.id
            )),
            (None, None) if p.id.is_empty() => Some(format!(
                "the project {} of {declared} has no CI job. Give it one, or write why it has none: no_job = \"...\"",
                p.id
            )),
            _ => None,
        }
    });
    let apps = graph.apps.iter().filter_map(|a| {
        let contract = graph.config(a);
        let why = contract["noJob"].as_str().is_some_and(|w| !w.trim().is_empty());
        let file = format!("apps/{a}/paddock.ci.json");
        match (crate::active_apps::has_ci(contract), why) {
            (false, false) if a.is_empty() => Some(format!(
                "the app {a} gives CI nothing to run. Give it checks or a Cargo workspace in {file}, or write there why it has none: \"noJob\": \"...\""
            )),
            (true, true) => Some(format!("the app {a} has CI, so noJob in {file} is not true any more. Take the line out")),
            _ => None,
        }
    });
    untested.chain(apps).collect()
}

/// The contract fields of an app leg each phase fills (the leg key it blanks when the phase is not kept).
const APP_PHASES: [(&str, &str); 4] = [
    ("prepare", "prepare"),
    ("checks", "checks"),
    ("rustChecks", "rust_checks"),
    ("hostRustChecks", "host_rust_checks"),
];

/// The phases of a contract: its fields that hold a list of command lines.
fn phases_of(contract: &Value) -> Vec<(String, Vec<String>)> {
    contract
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| {
            let lines: Vec<String> = v
                .as_array()?
                .iter()
                .map(|l| l.as_str().map(str::to_string))
                .collect::<Option<_>>()?;
            (!lines.is_empty()).then(|| (k.clone(), lines))
        })
        .collect()
}

/// The nextest filterset of reached test targets (`nextest:<binary id>`); empty when none is a nextest target.
pub fn targets_filter(targets: &BTreeSet<String>) -> String {
    let parts: Vec<String> = targets
        .iter()
        .filter_map(|t| t.strip_prefix("nextest:"))
        .map(|b| format!("binary_id(={b})"))
        .collect();
    parts.join(" | ")
}

/// Two filtersets joined by `|` (an empty one adds nothing).
fn either(a: &str, b: &str) -> String {
    match (a.is_empty(), b.is_empty()) {
        (true, _) => b.to_string(),
        (_, true) => a.to_string(),
        _ => format!("({a}) | ({b})"),
    }
}

/// The affected test files of a project by runner (its contract's `graph.tests` globs); Rust files are selected by target, not file.
fn files_by_runner(reached: &Reached, world: &World, id: &str) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let Some(decl) = world.decls.get(id) else { return out };
    for f in reached.test_files.get(id).into_iter().flatten() {
        if let Some((runner, _)) = decl
            .tests
            .runners
            .iter()
            .find(|(_, globs)| globs.iter().any(|g| glob::matches(g, f)))
        {
            out.entry(runner.clone()).or_default().push(f.clone());
        }
    }
    out
}

/// What one narrowed project runs (`plan["graph"][id]`): the [`Narrow`] `./dev ci run` applies, the nextest filterset, whether only
/// tests run (no gates), and the modes the scope line names. `None`: it runs in full (an affected file no test runner line of its
/// contract can be given).
fn narrowed(id: &str, s: &Selection, reached: &Reached, world: &World, contract: &Value, lint: &[String]) -> Option<Value> {
    let smoke = world.decls.get(id).and_then(|d| d.smoke.clone()).filter(|_| s.smoke);
    let mut phases: BTreeSet<String> = s.phases.clone();
    if let Some(sm) = &smoke {
        phases.extend(sm.phases.iter().cloned());
    }
    let files = if s.affected.is_empty() {
        BTreeMap::new()
    } else {
        files_by_runner(reached, world, id)
    };
    // An affected run keeps the phases whose test runners have an affected file (the same narrowing `./dev ci run` applies), and
    // the app's preparation with them.
    if !files.is_empty() {
        let mut placed: BTreeSet<&str> = BTreeSet::new();
        for (phase, lines) in phases_of(contract) {
            let not_known = format!("dev plan: {id} runs whole: the lines of its phase `{phase}` are not known");
            let lines = crate::log_text::or_warn(crate::ci_run::expand(&lines), &not_known)?;
            for (runner, list) in &files {
                let one = BTreeMap::from([(runner.clone(), list.clone())]);
                if narrow_lines(&lines, &one).1 > 0 {
                    phases.insert(phase.clone());
                    placed.insert(runner.as_str());
                }
            }
        }
        // Never less than declared (§5): a runner whose files no line of the contract can be given runs the project whole.
        if files.keys().any(|r| !placed.contains(r.as_str())) {
            return None;
        }
        if contract.get("prepare").is_some() {
            phases.insert("prepare".into());
        }
    }
    // A test-only change keeps the project's lint and format phases (`[planner] lint_phases`, review round 2 P2-1): only the tests
    // narrow.
    if !s.affected.is_empty() {
        let declared: BTreeSet<String> = phases_of(contract).into_iter().map(|(p, _)| p).collect();
        phases.extend(lint.iter().filter(|p| declared.contains(*p)).cloned());
    }
    let nextest = either(
        smoke.as_ref().map(|s| s.nextest.as_str()).unwrap_or(""),
        &targets_filter(&s.affected),
    );
    let mut modes = Vec::new();
    if s.smoke {
        modes.push("smoke");
    }
    if !s.affected.is_empty() {
        modes.push("affected");
    }
    if !s.phases.is_empty() {
        modes.push("phases");
    }
    if s.installers {
        modes.push("installers");
    }
    let narrow = Narrow {
        phases: Some(phases),
        files,
    };
    Some(json!({
        "modes": modes,
        "narrow": narrow.json(),
        "nextest": nextest,
        "affectedOnly": !s.smoke && s.phases.is_empty() && !s.affected.is_empty(),
        "targets": s.affected,
    }))
}

/// The three plan fields only the rule tables made until the graph learned them (user decision 178 (a)), all from the model: `docs`
/// (a documentation file changed), `gradePackages` (the crates a change can alter the tests of, by workspace: what the FLAKY
/// grade reads, never the plan's `packages`) and `packageGraded` (the projects whose every reason beyond Cargo cannot alter a test, or
/// only the named packages': they run whole and the grade reads packages; absent when there is none). The one definition: the plan
/// and the parity replay take it.
pub fn grade_fields(reached: &Reached, graph: &RepoGraph) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("docs".into(), json!(reached.docs));
    let mut grade: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for c in &reached.grade_crates {
        if let Some(n) = graph.cargo.get(c) {
            grade.entry(n.workspace.clone()).or_default().push(n.name.clone());
        }
    }
    grade.values_mut().for_each(|v| v.sort());
    out.insert("gradePackages".into(), json!(grade));
    let graded: Vec<&String> = reached
        .nodes
        .iter()
        // Conformance runs in every plan for a reason that alters (`conformance always runs`, user decision 2026-11-12), so it is never
        // graded by package; docs is no project.
        .filter(|(id, n)| *id != "docs" && *id != "conformance" && matches!(n.alters, Some(Alters::No | Alters::PerPackage)))
        .map(|(id, _)| id)
        .collect();
    if !graded.is_empty() {
        out.insert("packageGraded".into(), json!(graded));
    }
    out
}

/// The Cargo workspace each project's CI runs as its own, with the project's id: a project whose declared folder (`[[project]]` of
/// `docs/repo-graph.toml`) is a workspace the graph holds, and each app's contract workspace (`cargo` of its `paddock.ci.json`). A nested
/// fixture, a fuzz or a research workspace has a job of its own or none. The one place that says which workspaces a project reached in
/// full stands for (no path is written here).
fn primary_workspaces(graph: &RepoGraph, projects: &[paddock_repo_graph::model::inputs::ProjectDecl]) -> Vec<(String, String)> {
    let held: BTreeSet<&str> = graph.cargo.iter().map(|(_, n)| n.workspace.as_str()).collect();
    let apps = graph
        .configs
        .iter()
        .map(|(a, c)| (format!("app:{a}"), crate::plan_ci::app_cargo_dir(c)));
    projects
        .iter()
        .map(|p| (p.id.clone(), p.folder.clone()))
        .chain(apps)
        .filter(|(_, ws)| held.contains(ws.as_str()))
        .collect()
}

/// The apps whose installers the change reaches, by app id: reach `code` (the app's code, a shared crate or a UI package it builds from:
/// the installers hold that code) or `release` (what they are made from), rule 54 (a0). Reach `gate` (a check a release job runs, such as
/// a conformance source), `plumbing`, `test` and `docs` are not the release path (user decision 2026-11-23). The counting run's `bundle` job builds them when the register wants them (user decision 784 (e)); a plan that
/// is everything has its own answer (`plan["all"]`), which the caller reads first.
pub fn installer_apps(reached: &Reached, _world: &World) -> BTreeSet<String> {
    use paddock_repo_graph::model::Reach;
    reached
        .nodes
        .iter()
        .filter(|(_, n)| n.kinds.iter().any(|k| matches!(k, Reach::Code | Reach::Release)))
        .filter_map(|(id, _)| id.strip_prefix("app:").map(str::to_string))
        .collect()
}

/// A project that declares `graph.whole` runs its whole suite whenever anything but docs reaches it: its smoke set, its affected targets
/// and its phase list are dropped (decision 861 of 2026-12-21). A project nothing reached stays skipped.
pub fn apply_whole(sel: &mut BTreeMap<String, Selection>, whole: &BTreeSet<String>) {
    for id in whole {
        if let Some(s) = sel.get_mut(id).filter(|s| !s.skip()) {
            s.full = true;
            s.smoke = false;
            s.affected.clear();
            s.phases.clear();
        }
    }
}

/// The graph's plan in the rule tables' JSON shape (`plan.rs` `affected`): the project flags, the apps and whether their Rust half runs, the reached
/// packages and the reasons, plus `graph` (each narrowed project's [`narrowed`] record) and `planner: "graph"`; `root` holds the root
/// projects' contracts. Every field comes from the model: the rule tables' plan is read for nothing.
pub fn plan(reached: &Reached, world: &World, graph: &RepoGraph, root: &Path, lint: &[String]) -> Value {
    let mut sel = selection(reached, &world.smoke);
    apply_whole(&mut sel, &world.whole);
    let runs = |id: &str| sel.get(id).is_some_and(|s| !s.skip());
    let mut out = Map::new();
    out.insert("all".into(), json!(reached.everything));
    for (key, id) in project_keys() {
        // The conformance job is in every plan, whatever changed (user decision 2026-11-12).
        out.insert(key.into(), json!(runs(id) || id == "conformance"));
    }
    let apps: Vec<&String> = graph.apps.iter().filter(|a| runs(&format!("app:{a}"))).collect();
    out.insert("apps".into(), json!(apps));
    // The apps whose installers the change reaches (rule 54, user decision 784 (e)): the counting run's `bundle` job builds the wanted ones.
    out.insert("installers".into(), json!(installer_apps(reached, world)));
    let mut kinds = Map::new();
    let mut detail = Map::new();
    for a in &apps {
        let id = format!("app:{a}");
        let s = &sel[&id];
        let n = reached.nodes.get(&id);
        let d = if s.full {
            None
        } else {
            narrowed(&id, s, reached, world, graph.config(a), lint)
        };
        let rust = match d {
            None => match n {
                // Reached, but not through Rust (`ui`): the app's checks run and its Rust gates do not. Reached and nobody said how: both run.
                Some(n) if !reached.everything && (n.rust || n.ui) => n.rust,
                _ => true,
            },
            Some(d) => {
                let kept = |p: &str| d["narrow"]["phases"].as_array().is_some_and(|l| l.iter().any(|x| x == p));
                let rust = !d["nextest"].as_str().unwrap_or("").is_empty() || kept("rustChecks") || kept("hostRustChecks");
                detail.insert(id.clone(), d);
                rust
            }
        };
        kinds.insert(a.to_string(), if rust { json!(["rust"]) } else { json!([]) });
    }
    for (_, id) in project_keys().filter(|(_, id)| *id != "conformance") {
        if let Some(s) = sel.get(id).filter(|s| !s.skip() && !s.full) {
            let contract = match there(crate::ci_run::contract::path_of(root, id).metadata()) {
                // Not every project has one: such a one is narrowed by its tests alone.
                There::No => Some(Value::Null),
                There::Yes(_) | There::NotKnown(_) => or_warn(
                    crate::ci_run::contract::load(root, id),
                    &format!("plan: what {id} could leave out is not known, so it runs whole"),
                ),
            };
            if let Some(d) = contract.and_then(|c| narrowed(id, s, reached, world, &c, lint)) {
                detail.insert(id.to_string(), d);
            }
        }
    }
    out.insert("kinds".into(), Value::Object(kinds));
    // G11: the reached packages of each workspace (a member run narrows a full project to them through `package_filter`).
    let mut packages: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for c in &reached.crates {
        if let Some(n) = graph.cargo.get(c) {
            packages.entry(n.workspace.clone()).or_default().push(n.name.clone());
        }
    }
    packages.values_mut().for_each(|v| {
        v.sort();
        v.dedup();
    });
    // Only a project reached through its crates alone may run a subset of its packages.
    let cargo_only: Vec<&String> = sel
        .iter()
        .filter(|(id, s)| s.full && !reached.whole.contains(*id) && !reached.everything)
        .map(|(id, _)| id)
        .collect();
    // A project that runs in full names each of its workspaces (ER-33): one reached by a root file, a register or a workflow has no
    // reached crate, and an absent workspace is read as "nothing reached" (`dev` once planned `packages: {}` and the push gate skipped
    // fmt, Clippy and the tests). An empty list is "the workspace in full"; a workspace that names packages keeps them.
    for (id, ws) in primary_workspaces(graph, &world.inputs.projects) {
        if runs(&id) && !detail.contains_key(&id) {
            packages.entry(ws).or_default();
        }
    }
    out.insert("packages".into(), json!(packages));
    out.insert("cargoOnly".into(), json!(cargo_only));
    let why: Map<String, Value> = reached.nodes.iter().map(|(id, n)| (id.clone(), json!(n.why))).collect();
    out.insert("why".into(), Value::Object(why));
    // The packages of the reached test targets, by workspace: a change to a crate's test files only names no package in `packages` (it
    // narrows by test target), and `plan::reached_workspaces` reads the reach from here (ER-21).
    for d in detail.values_mut() {
        let packages = target_packages(d, graph);
        if !packages.is_empty() {
            d["targetPackages"] = json!(packages);
        }
    }
    out.insert("graph".into(), Value::Object(detail));
    out.insert("planner".into(), json!("graph"));
    if !reached.comment_only.is_empty() {
        let named: Vec<String> = reached.comment_only.iter().map(|f| format!("comment-only change: {f}")).collect();
        out.insert("commentOnly".into(), json!(named));
    }
    out.extend(grade_fields(reached, graph));
    Value::Object(out)
}

/// The packages of the nextest targets in a narrowed record (`targets`: `nextest:<package>::<target>`), by Cargo workspace.
fn target_packages(d: &Value, graph: &RepoGraph) -> BTreeMap<String, Vec<String>> {
    let named: BTreeSet<&str> = d["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|t| t.strip_prefix("nextest:"))
        .map(|b| b.split("::").next().unwrap_or(b))
        .collect();
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (_, n) in graph.cargo.iter().filter(|(_, n)| named.contains(n.name.as_str())) {
        out.entry(n.workspace.clone()).or_default().push(n.name.clone());
    }
    out.values_mut().for_each(|v| {
        v.sort();
        v.dedup();
    });
    out
}

/// The plan that runs everything, made from the graph of the repository alone: what `--ci` answers when the repository model cannot be
/// built (fail closed, the cause in the log). The shape of [`plan`] for an `everything` reach: every project and every app with its Rust
/// half, no reached-package list (a project runs whole), no narrowed record, and `reason` as the reason of each project.
pub fn whole(graph: &RepoGraph, reason: &str) -> Value {
    let mut out = Map::new();
    out.insert("all".into(), json!(true));
    let mut why = Map::new();
    for (key, id) in project_keys() {
        out.insert(key.into(), json!(true));
        let mut reasons = vec![reason.to_string()];
        if id == "conformance" {
            reasons.push(crate::plan::CONFORMANCE_ALWAYS.to_string());
        }
        why.insert(id.to_string(), json!(reasons));
    }
    let apps: Vec<&String> = graph.apps.iter().collect();
    for a in &apps {
        why.insert(format!("app:{a}"), json!([reason]));
    }
    out.insert("docs".into(), json!(false));
    out.insert("apps".into(), json!(apps));
    // Everything is reached, the installers too.
    out.insert("installers".into(), json!(apps));
    let kinds: Map<String, Value> = apps.iter().map(|a| (a.to_string(), json!(["rust"]))).collect();
    out.insert("kinds".into(), Value::Object(kinds));
    // Everything is reached: every workspace is named, in full (an empty list), never left out (ER-33).
    let workspaces: BTreeMap<&str, Vec<String>> = graph.cargo.iter().map(|(_, n)| (n.workspace.as_str(), Vec::new())).collect();
    out.insert("packages".into(), json!(workspaces));
    out.insert("cargoOnly".into(), json!([]));
    out.insert("gradePackages".into(), json!({}));
    out.insert("why".into(), Value::Object(why));
    Value::Object(out)
}

/// The narrowed record of project `id` in a graph plan.
fn detail<'a>(plan: &'a Value, id: &str) -> Option<&'a Value> {
    plan["graph"].get(id)
}

/// The packages of the reached nextest targets of a narrowed project that hold OS-specific code (the derived placement of
/// `workspace`, `select_os`): its host legs run for them (review round 2 P2-3).
fn host_packages(d: &Value, graph: &RepoGraph, workspace: &str) -> Result<BTreeSet<String>, GraphError> {
    let derived = graph.derived(workspace)?;
    Ok(d["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|t| t.strip_prefix("nextest:"))
        .map(|b| b.split("::").next().unwrap_or(b).to_string())
        .filter(|p| derived.packages.contains(p))
        .collect())
}

/// The app legs of `matrix` narrowed by the graph's selection: phases blanked, the graph's filterset on the Rust step through its own
/// channel (`graph_filter`: no test found fails, review round 2 P2-2) with the gates kept (fmt, clippy: P2-1), a host leg for affected tests only when a reached target holds OS-specific code, and a leg left with
/// nothing to run dropped.
///
/// # Errors
///
/// When the placement of an app cannot be derived.
pub fn narrow_app_legs(legs: Vec<Value>, plan: &Value, graph: &RepoGraph) -> Result<Vec<Value>, GraphError> {
    legs.into_iter()
        .filter_map(|mut leg| {
            let app = leg["app"].as_str().unwrap_or("").to_string();
            let Some(d) = detail(plan, &format!("app:{app}")) else {
                return Some(Ok(leg));
            };
            let kept = |p: &str| d["narrow"]["phases"].as_array().is_some_and(|l| l.iter().any(|x| x == p));
            let affected_only = d["affectedOnly"].as_bool() == Some(true);
            // The app's folder is its leg's `dir` (from its contract), the key of its derived placement.
            let dir = leg["dir"].as_str().unwrap_or("").to_string();
            if leg["os"] != LINUX && affected_only {
                match host_packages(d, graph, &dir) {
                    Ok(p) if p.is_empty() => return None,
                    Ok(_) => {}
                    Err(e) => return Some(Err(e)),
                }
            }
            for (phase, key) in APP_PHASES {
                if !kept(phase) {
                    leg[key] = json!("");
                }
            }
            let nextest = d["nextest"].as_str().unwrap_or("");
            leg["rust"] = json!(!nextest.is_empty());
            leg["filter"] = json!(nextest);
            leg["graph_filter"] = json!(if nextest.is_empty() { "" } else { "true" });
            let idle = APP_PHASES.iter().all(|(_, key)| leg[*key].as_str().unwrap_or("").is_empty());
            if idle && nextest.is_empty() {
                return None;
            }
            Some(Ok(leg))
        })
        .collect()
}

/// The legs of a workspace's job ([`paddock_ci_config::jobs::WORKSPACE_JOBS`]) narrowed by the graph's selection of `id`: each leg's `test_filter` (the
/// member channel: no test found fails, review round 2 P2-2) also holds the graph's filterset, and the gates (clippy) still run (P2-1).
/// A host leg runs only for affected targets in packages with OS-specific code (`crates`, its packages narrowed to them; paddock-dev's
/// placement is by module, so its narrowed runs stay on Linux). A selection without Rust tests keeps the Linux leg for its gates and
/// skips its tests (`test_skip`), never a filter that selects nothing.
///
/// # Errors
///
/// When the placement of `workspace` cannot be derived.
pub fn narrow_workspace_legs(
    legs: Vec<Value>,
    plan: &Value,
    graph: &RepoGraph,
    id: &str,
    workspace: &str,
) -> Result<Vec<Value>, GraphError> {
    let Some(d) = detail(plan, id) else { return Ok(legs) };
    let nextest = d["nextest"].as_str().unwrap_or("").to_string();
    let hosts = if id == "crates" && d["affectedOnly"].as_bool() == Some(true) {
        host_packages(d, graph, workspace)?
    } else {
        BTreeSet::new()
    };
    Ok(legs
        .into_iter()
        .filter(|l| l["os"] == LINUX || !hosts.is_empty())
        .map(|mut l| {
            if nextest.is_empty() {
                l["test_skip"] = json!("true");
                return l;
            }
            let before = l["test_filter"].as_str().unwrap_or("").to_string();
            l["test_filter"] = json!(crate::host_tests::and_filters(&before, &nextest));
            if l["os"] != LINUX {
                l["test_packages"] = json!(hosts.iter().cloned().collect::<Vec<_>>().join(" "));
            }
            l
        })
        .collect())
}

/// The operating systems of `legs` (the `crate` or `paddock-dev` legs a plan emitted).
pub fn legs_oses(legs: &[Value]) -> BTreeSet<String> {
    legs.iter().filter_map(|l| l["os"].as_str().map(str::to_string)).collect()
}

/// The jobs of `jobs` on the legs the selection kept: a `crate@<os>` or `paddock-dev@<os>` job stays only when `oses` holds that OS
/// for its job (the legs [`narrow_workspace_legs`] left); every other job stays. The one definition of a narrowed run's legs (ER-22):
/// what the run declares it ran and what a push's or a landing's own diff needs both take it, so a landing whose selection ran a
/// project's smoke set on Linux only is not asked for that project's macOS and Windows legs (train y, run 9243).
pub fn on_selected_legs(jobs: &BTreeSet<String>, oses: &BTreeMap<&str, BTreeSet<String>>) -> BTreeSet<String> {
    jobs.iter()
        .filter(|j| match j.split_once('@') {
            Some((job, os)) => oses.get(job).is_none_or(|o| o.contains(os)),
            None => true,
        })
        .cloned()
        .collect()
}

/// What a ci.yml plan declares about the `crate` and `paddock-dev` legs (the planner's one call): when the run was narrowed
/// (`ran_narrowed`: graph mode, not a reused run) its `ran` jobs keep the legs the selection kept, and when the need is the run's own
/// plan (`need_narrowed`: graph mode, a push's or a landing's diff, not the whole tree) so do the `need` jobs, through
/// [`on_selected_legs`] over the same `oses`.
pub fn declare_selected_legs(
    ran: &mut crate::run_scope::Scope,
    need: &mut crate::run_scope::Scope,
    ran_narrowed: bool,
    need_narrowed: bool,
    oses: &BTreeMap<&str, BTreeSet<String>>,
) {
    if ran_narrowed {
        ran.jobs = on_selected_legs(&ran.jobs, oses);
    }
    if need_narrowed {
        need.jobs = on_selected_legs(&need.jobs, oses);
    }
}

/// The `selection` output: each narrowed project's [`Narrow`] (a project in full is not named).
pub fn selection_output(plan: &Value) -> Value {
    Value::Object(
        plan["graph"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(id, d)| (id.clone(), d["narrow"].clone()))
            .collect(),
    )
}

/// The projects a plan ran less than in full, by mode, for the declared scope: `(smoke, affected)`. A smoke or phases selection
/// is `smoke`; affected tests `affected`.
pub fn partial_projects(plan: &Value) -> (BTreeSet<String>, BTreeSet<String>) {
    let (mut smoke, mut affected) = (BTreeSet::new(), BTreeSet::new());
    for (id, d) in plan["graph"].as_object().into_iter().flatten() {
        let modes: Vec<&str> = d["modes"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if modes.iter().any(|m| *m == "smoke" || *m == "phases") {
            smoke.insert(id.clone());
        }
        if modes.contains(&"affected") {
            affected.insert(id.clone());
        }
    }
    (smoke, affected)
}

#[cfg(test)]
mod tests;
