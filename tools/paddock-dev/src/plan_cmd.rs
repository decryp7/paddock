// ci-runs-reader: plan: the base of a diff is the last green push run of main (what to test, not whether to release)
//! `dev plan`: the command line of the CI planner, formerly the entry points of the retired `scripts/affected.mjs`:
//!
//! ```text
//! dev plan <base> [<head>]       the plan as JSON on stdout
//! dev plan --files a,b,c         the same for an explicit list of changed files
//! dev plan --all                 everything
//! dev plan --ci                  CI: picks the base from the event, writes GITHUB_OUTPUT and GITHUB_STEP_SUMMARY
//! dev plan --ci --app <app>      `true` or `false` on stdout: whether the change reaches that app
//! dev plan --since-run <run>     what of a finished CI run reruns: its failed jobs, or only their failed tests (JSON)
//! options: --explain
//! ```
//!
//! `--ci` with `PLAN_SINCE_RUN` set (ci.yml's `since_run` input) writes the outputs of such a rerun instead: only the failed
//! jobs run, a narrowed one only its failed tests ([`crate::plan_since`]). The run is read with `PLAN_TOKEN` or `GITEA_TOKEN`.
//! `--ci --app <app>` with `PLAN_SINCE_RUN` (the `since_run` input of an app's own workflow, `debrief.yml`) does the same for
//! a run of that workflow: `true` on stdout and the rerun's outputs ([`SincePlan::app_outputs`]) in `GITHUB_OUTPUT`;
//! `PLAN_FULL` (`true` for a full manual run) must be set when the earlier run was full and a full-run job reruns.
//!
//! Log lines of `--ci` go to standard error (the script printed them to standard output unless `--app` was given); the job log
//! shows both streams.

use crate::git::git_text;
use crate::host_tests::HostTests;
use crate::http::Http;
use crate::plan::{Request, planned, planned_with_graph};
use crate::plan_ci::{
    BaseInput, MatrixOpts, USAGE, choose_base, ci_outputs, coverage_run, full_os, matrix, member_run, only_app, package_filters,
    parse_args, summary, wants_webkit, workspace_legs,
};
use crate::plan_since::{APP_WORKFLOWS, GiteaRuns, SincePlan};
use crate::run_scope::{ExpectedMap, PlannedLegs, Scope, ci_scope, expected_of, load_model, scope_of};
use crate::wait::CurlHttp;
use paddock_cli::{CliError, Report};
use paddock_repo_graph::GitHistory;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(120);

/// A planner failure. In a workflow (`GITHUB_ACTIONS`) an `::error::` annotation with the cause and the next step goes first (ER-27).
fn fail(message: impl Into<String>) -> CliError {
    let message = message.into();
    if std::env::var("GITHUB_ACTIONS").is_ok_and(|v| v == "true") {
        eprintln!(
            "::error::dev plan: {message}. Run `./dev plan` with the same arguments and environment locally to see it again; the usage is in the log below."
        );
    }
    CliError::failure(format!("affected: {message}\n{USAGE}"))
}

/// The base of a push to main: the last first-parent commit whose outcome is complete and green, with or without fix items, by the one
/// definition of green (`ci_runs::green::find_base`, ADR 0117 WP-4: the same reader as `ci verdict`, `ci reuse` and the landing
/// queue). The runs are read once, in pages, and matched to commits in memory. An unreadable list warns and plans everything.
pub fn green_base(
    http: &mut dyn Http,
    env: &dyn Fn(&str) -> Option<String>,
    root: &Path,
    warn: &mut dyn FnMut(&str),
) -> Result<Option<(String, u64)>, String> {
    use crate::ci_runs::client::Client;
    let server = crate::ci_server::resolve(None, env)?;
    let repo = env("GITHUB_REPOSITORY").unwrap_or_else(|| crate::ci_server::REPO.into());
    let token = env("PLAN_TOKEN").unwrap_or_default();
    let mut client = Client::new(http, &server, &repo, &token);
    let before = crate::ci_runs::green::push_before(env);
    green_base_in(&mut client, root, "HEAD", before.as_deref(), warn)
}

/// How many commits of main's first-parent line are newer than `base` (0 when git cannot say).
fn commits_behind(root: &Path, base: &str) -> u64 {
    git_text(root, &["rev-list", "--first-parent", "--count", &format!("{base}..origin/main")])
        .and_then(|n| n.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

/// The stale-base warning in a landing run's own plan log (decision 884 follow-up): the base this run uses and git's count of the commits of
/// main newer than it, no second search (the dispatch's output names the refused landings, and a search here could answer another base).
fn landing_stale_note(root: &Path, base: &str, warn: &mut dyn FnMut(&str)) {
    let behind = commits_behind(root, base);
    if behind > 0 {
        warn(&format!(
            "::warning::the landing base is {}, {behind} commit(s) of main behind its newest: the diff and the jobs of this run grow until the base moves; \
             the dispatch's output names the newer landings it refused and why",
            crate::git::short(base)
        ));
    }
}

/// [`green_base`] over a client already made; `before` is main's tip before the push (the push event's); the candidates are main's own
/// line to `head` ([`crate::ci_runs::green::main_line`]), as `ci reuse` reads them.
pub(crate) fn green_base_in(
    client: &mut crate::ci_runs::client::Client,
    root: &Path,
    head: &str,
    before: Option<&str>,
    warn: &mut dyn FnMut(&str),
) -> Result<Option<(String, u64)>, String> {
    green_base_over(client, root, head, false, before, warn)
}

/// The base over main's own line to `head` ([`green::main_line`]): the newest commit the one definition of green accepts. A push to main
/// asks it before its head (`include_head` false, `before` its event's); a train's landing dispatch from main's tip, tip included
/// (`ci_runs::landing`, ADR 0117 WP-8).
pub(crate) fn green_base_over(
    client: &mut crate::ci_runs::client::Client,
    root: &Path,
    head: &str,
    include_head: bool,
    before: Option<&str>,
    warn: &mut dyn FnMut(&str),
) -> Result<Option<(String, u64)>, String> {
    use crate::ci_runs::{green, verdict};
    let scope = verdict::scope_decisive("ci.yml");
    // The run list is read once for the whole search; the base is the newest commit of main that a complete run or a green landing run of
    // its own diff accepts (decision 884 of 2026-12-22, `green::find_landing_base_in`: the one search a landing and a push to main take).
    let found = green::Runs::read(client, "ci.yml").map(|runs| {
        let first_parent = green::main_line(root, head, include_head, before, &runs.main_tips());
        green::find_landing_base_over(client, &runs, root, &first_parent, scope)
    });
    match found {
        Ok(search) => {
            say_base(&search, warn);
            Ok(search.base.map(|b| (b.sha, b.run)))
        }
        Err(e) => {
            warn(&format!(
                "::warning::the CI runs of main could not be read ({e}); this run tests everything"
            ));
            Err(e)
        }
    }
}

/// What the plan and the dispatch print about a base search: the base found (or none), and the stale-base warning when it is not main's
/// newest commit (decision 884 of 2026-12-22). One place, so the dispatch's output, `./dev land`'s console and the plan log say the same.
fn say_base(search: &crate::ci_runs::green::BaseSearch, warn: &mut dyn FnMut(&str)) {
    match &search.base {
        Some(b) => warn(&format!(
            "landing base: main's commit {} ({}, run {}); {} newer commit(s) of main refused",
            crate::git::short(&b.sha),
            b.kind().words(),
            b.run,
            search.refused.len()
        )),
        None => warn("landing base: no commit of main has a run that can be a base"),
    }
    if let Some(w) = search.stale_warning() {
        warn(&w);
    }
}

fn append(path: &str, text: &str) -> Result<(), CliError> {
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .map_err(|e| CliError::failure(format!("{path} cannot be opened for appending: {e}.")))?;
    f.write_all(text.as_bytes())
        .map_err(|e| CliError::failure(format!("{path} cannot be written: {e}.")))
}

fn env_var(k: &str) -> Option<String> {
    std::env::var(k).ok()
}

/// `dev plan`: `args` are the arguments after `plan`.
pub fn command(args: &[String], root: Option<PathBuf>) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(root.as_deref())?;
    let env = env_var;
    // A sparse checkout makes the planner read a tree with folders missing and answer for it; say so first (local runs only).
    if let Some(line) = crate::gates::edge::sparse_problem(&root) {
        return Err(CliError::failure(line));
    }
    if args.first().is_some_and(|a| a == "--hash") {
        return hash(&root, args.get(1).map(String::as_str));
    }
    let a = parse_args(args).map_err(fail)?;
    if let Some(id) = a.since_run {
        let plan = read_since_run(&root, &env, id).map_err(fail)?;
        let v = plan.to_json();
        return Ok(Report::new(v.clone(), serde_json::to_string_pretty(&v).unwrap_or_default()));
    }
    if a.ci {
        return ci(&root, &env, a.app.as_deref());
    }
    if a.files.is_none() && a.base.is_none() && !a.all {
        return Err(fail("no base, --files or --all given"));
    }
    let history = GitHistory::new(&root, TIMEOUT);
    let req = Request {
        files: a.files.unwrap_or_default(),
        all: a.all,
        explain: a.explain,
        root: None,
        base: a.base,
        head: a.head,
    };
    // The plain plan answers as the plan job does (user decision 161, 2026-11-29), through the one planner entry (decision 178).
    let plan = planned(&root, &history, &req).map_err(|e| fail(e.to_string()))?;
    Ok(Report::new(plan.clone(), plan.to_string()))
}

/// `dev plan --hash <node>[,<node>...]`: the input hash of model nodes (ADR 0117 §5, WP-7), one bulk read for all of them.
fn hash(root: &Path, nodes: Option<&str>) -> Result<Report, CliError> {
    let nodes: Vec<String> = nodes
        .ok_or_else(|| fail("--hash needs node ids, comma separated (for example crate:crates/paddock-proc)".to_string()))?
        .split(',')
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .collect();
    let history = GitHistory::new(root, TIMEOUT);
    let graph = crate::plan::read_graph(root, &history).map_err(|e| fail(e.to_string()))?;
    let world = crate::repo_model::build_world(root, &history, &graph, None).map_err(fail)?;
    let text = |f: &str| std::fs::read_to_string(root.join(f)).ok();
    let tree = crate::repo_model::hash::Tree {
        files: &world.files,
        text: &text,
    };
    let vars: Vec<(String, String)> = crate::process_env::vars().collect();
    let ctx = crate::repo_model::hash::HashEnv {
        env: &env_var,
        vars: &vars,
        os: std::env::consts::OS,
    };
    let hashes = crate::repo_model::hash::node_hashes(&crate::input_hash::Real, &ctx, root, &world, &tree, &nodes)?;
    let lines: Vec<String> = hashes
        .values()
        .map(|h| format!("{} {}{}", h.hash, h.node, if h.dirty { " (uncommitted changes)" } else { "" }))
        .collect();
    let data: serde_json::Map<String, serde_json::Value> = hashes
        .values()
        .map(|h| (h.node.clone(), serde_json::json!({"hash": h.hash, "dirty": h.dirty})))
        .collect();
    Ok(Report::new(serde_json::Value::Object(data), lines.join("\n")))
}

/// The apps a landing run switches on: the ones its plan reaches (every app when the plan is everything), when the run's role is landing
/// ([`crate::ci_runs::role`]) and it has a landing base. Anything else (a trial, a member run, no landing base) switches none on.
fn landing_reached_apps(
    role: crate::ci_runs::role::Role,
    landing_base: &str,
    planned: &serde_json::Value,
    apps: &std::collections::BTreeSet<String>,
) -> Vec<String> {
    if role != crate::ci_runs::role::Role::Landing || landing_base.trim().is_empty() {
        return Vec::new();
    }
    if planned["all"] == serde_json::Value::Bool(true) {
        return apps.iter().cloned().collect();
    }
    planned["apps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_str())
        .filter(|a| apps.contains(*a))
        .map(str::to_string)
        .collect()
}

/// The apps whose installers the counting run owes (rule 54, user decision 784 (e)): the register's wish at `root` among the apps that
/// declare a `bundle` block. A tree without the register wants every such app (the side that builds more); a register that does not
/// parse stops the plan (ER-33).
fn bundles_wanted(root: &Path, graph: &crate::plan::RepoGraph) -> Result<BTreeSet<String>, String> {
    let capable = crate::plan_ci::bundle_capable(graph);
    let path = root.join(crate::ci_runs::rule54::REGISTER);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(capable),
        Err(e) => return Err(format!("{} could not be read: {e}", path.display())),
    };
    Ok(crate::ci_runs::rule54::Register::parse(&text)?.bundles_wanted(&capable))
}

/// The phase of rule 54's register in the checkout `root` (decision 431's one switch), for the landing run's switch. A tree without the
/// register has no phase (382's switch, the side that tests more); a register that does not parse stops the plan (ER-33).
fn landing_phase(root: &Path) -> Result<Option<crate::ci_runs::rule54::Phase>, String> {
    let path = root.join(crate::ci_runs::rule54::REGISTER);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{} could not be read: {e}", path.display())),
    };
    Ok(crate::ci_runs::rule54::Register::parse(&text)?.phase)
}

/// The apps a landing run switches on under `phase` (user decision 508): only the phase's apps while one is set, every reached app when
/// none is (decision 382); and the reached apps it leaves to their scheduled run, each with why (`contracts` are the graph's).
fn phase_landing_apps(
    reached: Vec<String>,
    phase: Option<&crate::ci_runs::rule54::Phase>,
    contracts: &BTreeMap<String, Value>,
) -> (Vec<String>, Vec<(String, String)>) {
    let Some(p) = phase else { return (reached, Vec::new()) };
    let (kept, left): (Vec<String>, Vec<String>) = reached.into_iter().partition(|a| p.apps.contains(a));
    let why = |a: &str| {
        format!(
            "phase {} (user decisions {} and 508): a landing run tests only the active apps and {}; while inactive, this app is tested by {}",
            p.name,
            p.decision,
            p.apps.iter().cloned().collect::<Vec<_>>().join(", "),
            crate::active_apps::tested_by(Some(contracts.get(a).unwrap_or(&Value::Null)))
        )
    };
    (kept, left.into_iter().map(|a| (a.clone(), why(&a))).collect())
}

/// Whether the clone at `root` is a partial one (`filter: blob:none`: every commit and listing, only HEAD's file contents).
fn is_partial_clone(root: &Path) -> bool {
    git_text(root, &["config", "--get", "remote.origin.promisor"]).is_some_and(|v| v.trim() == "true")
}

/// The plan of a blobless checkout (user decisions 792a): the planner reads the base's version of every file the change touched, which a
/// partial clone lacks and cannot fetch by itself (the checkout keeps no login in `.git/config`). One request through the same reader
/// the other jobs use (`ci old-versions`, with the job's own token in that call's environment only) brings them, and a version that is
/// still missing is one `::error::` line, never a plan over less than it reads (ER-33). A full clone, which has every blob, asks nothing.
fn prefetch_old_versions(root: &Path, env: &dyn Fn(&str) -> Option<String>, base: &str) -> Result<(), CliError> {
    if !is_partial_clone(root) {
        return Ok(());
    }
    let mut vars: std::collections::HashMap<String, String> = crate::process_env::vars().collect();
    if let Some(token) = env("PLAN_TOKEN").filter(|t| !t.is_empty()) {
        vars.entry("GITEA_TOKEN".to_string()).or_insert(token);
    }
    let started = std::time::Instant::now();
    let mut err = std::io::stderr();
    crate::ci_old_versions::fetch(&vars, base, &mut err).map_err(|(cause, next)| fail(format!("{cause} {next}")))?;
    crate::log_text::eline(&format!(
        "plan: the older file versions of base {base} are local (blobless clone, {:.1} s)",
        started.elapsed().as_secs_f64()
    ));
    Ok(())
}

/// CI: the plan for this event. Without `app`, the ci.yml job outputs and summary; with `app` (an app's own workflow),
/// `true` or `false` on stdout for whether the change reaches that app.
fn ci(root: &Path, env: &dyn Fn(&str) -> Option<String>, app: Option<&str>) -> Result<Report, CliError> {
    if let Some(run) = env("PLAN_SINCE_RUN").filter(|r| !r.trim().is_empty()) {
        return match app {
            None => since_ci(root, env, run.trim()),
            Some(app) => since_app(root, env, app, run.trim()),
        };
    }
    let log = |l: &str| crate::log_text::eline(l);
    let merge_base = |b: &str| git_text(root, &["merge-base", "HEAD", &format!("origin/{b}")]).map(|s| s.trim().to_string());
    let event = env("GITHUB_EVENT_NAME").unwrap_or_default();
    let reference = env("GITHUB_REF").unwrap_or_default();
    let plan_app = env("PLAN_APP").filter(|a| !a.is_empty());
    // A landing run (ADR 0117 WP-8): a dispatch whose role is landing ([`crate::ci_runs::role::of_env`]: `./dev ci dispatch --landing`
    // declares it in the run's token) with a landing base and no member base. A `landing_base` typed on any other dispatch is not a base
    // (decision 884 follow-up: [`choose_base`] says everything), so it makes no landing run either.
    let declared = crate::ci_runs::role::of_env(env) == crate::ci_runs::role::Role::Landing;
    let landing = declared
        && event == "workflow_dispatch"
        && env("PLAN_BASE").unwrap_or_default().trim().is_empty()
        && !env("PLAN_LANDING_BASE").unwrap_or_default().trim().is_empty();
    let mut http = CurlHttp;
    let green = if event == "push" && reference == "refs/heads/main" {
        // A workflow command is read from standard output; with `--app` standard output is the answer, so it goes to the log.
        Some(green_base(&mut http, env, root, &mut |w| {
            if app.is_some() { log(w) } else { println!("{w}") }
        }))
    } else {
        None
    };
    if landing && let Some(b) = env("PLAN_LANDING_BASE").map(|b| b.trim().to_string()).filter(|b| !b.is_empty()) {
        landing_stale_note(root, &b, &mut |w| log(w));
    }
    let (base, reason) = choose_base(&BaseInput {
        event: &event,
        reference: &reference,
        input_base: &env("PLAN_BASE").unwrap_or_default(),
        landing_base: &env("PLAN_LANDING_BASE").unwrap_or_default(),
        landing: declared,
        base_ref: &env("GITHUB_BASE_REF").unwrap_or_default(),
        green: green.as_ref(),
        merge_base: &merge_base,
    });
    if base.as_deref().is_some_and(|b| b.starts_with('-')) {
        return Err(fail(format!(
            "the base {:?} is not a revision (it starts with '-')",
            base.unwrap_or_default()
        )));
    }
    if plan_app.is_none()
        && let Some(b) = base.as_deref()
    {
        prefetch_old_versions(root, env, b)?;
    }
    let history = GitHistory::new(root, TIMEOUT);
    let asked_for = Request {
        files: Vec::new(),
        all: plan_app.is_some() || base.is_none(),
        explain: true,
        root: None,
        base: if plan_app.is_some() { None } else { base.clone() },
        head: "HEAD".into(),
    };
    // Every step below reads the same two commits (the model, the changed files, the record).
    let req = crate::repo_model::pinned(root, &asked_for);
    let graph = crate::plan::read_graph(root, &history).map_err(|e| fail(e.to_string()))?;
    // One planner (user decision 178, 2026-11-30): the graph's selection; docs/repo-graph.toml [planner] holds the lint phases.
    let planner = crate::repo_inputs::load_planner(root).map_err(fail)?;
    let reach_model = graph_reach(root, &history, &req, &graph);
    let planned = match &reach_model {
        Ok((world, reached)) => {
            let mut plan = crate::plan_graph::plan(reached, world, &graph, root, &planner.lint_phases);
            // The text audits of the changed files (crate::text_audits): named NOT MEASURED below for an inactive app.
            let changed = crate::repo_model::changed_files(&history, &req).map_err(fail)?;
            crate::text_audits::annotate(&mut plan, &graph, &changed).map_err(fail)?;
            // The whole-tree test class gates main in the landing run only (rule 132).
            if let Some(line) = crate::plan_whole_tree::add_to_landing_plan(&mut plan, &changed, landing && plan_app.is_none()) {
                log(&format!("::notice::{line}"));
            }
            plan
        }
        // The model could not be built: every project in full (fail closed), said in the log.
        Err(e) => {
            log(&format!(
                "::notice::the repository graph could not be read ({e}); this run plans everything. Next: fix the cause and run the plan again"
            ));
            crate::plan_graph::whole(&graph, "everything (the repository graph could not be read)")
        }
    };
    if let Some(p) = &plan_app
        && !graph.apps.contains(p)
    {
        return Err(fail(format!("unknown app {p} (no apps/{p}/paddock.ci.json)")));
    }
    // The active apps (crate::active_apps, docs/ci-active-apps.toml): train and branch CI plan the foundation and the apps the set
    // names; the nightly plans the same, and the demo apps while the set's `nightly_demos` is on (decisions 892 and 907 of 2026-12-22); the
    // inactive apps run once a week through a call of ci.yml that names the app. An app's own gates (PLAN_APP) and an app's own workflow on a tag of it or in its full run
    // (`own_full_run`: debrief.yml's weekly run) run that app.
    let set = crate::active_apps::ActiveApps::load(root).map_err(fail)?;
    set.check_known(&graph.apps).map_err(fail)?;
    let full_check = crate::active_apps::full_check(env);
    let mut asked: Vec<&str> = plan_app.as_deref().into_iter().collect();
    if reference.starts_with("refs/tags/") || crate::active_apps::own_full_run(env) {
        asked.extend(app);
    }
    // A train's landing run tests the inactive apps the train reaches (user decision 382, rule 54 (a3)): the counting run is on the exact
    // commit that lands, so rule 54 builds only their installers. Any other run leaves the set alone.
    let landing_apps = if plan_app.is_none() {
        landing_reached_apps(
            crate::ci_runs::role::of_env(&env),
            &env("PLAN_LANDING_BASE").unwrap_or_default(),
            &planned,
            &graph.apps,
        )
    } else {
        Vec::new()
    };
    // While the foundation phase is set (decision 431's one switch, docs/ci-rule54.toml), the landing run switches on only the phase's
    // apps (the demos): the products are the weekly run's while inactive (user decision 508, 2026-12-17). Ending the phase brings 382's switch back.
    let phase = landing_phase(root).map_err(fail)?;
    let (landing_apps, left_out) = phase_landing_apps(landing_apps, phase.as_ref(), &graph.configs);
    for (a, why) in left_out.iter().filter(|(a, _)| !set.active.contains(a)) {
        log(&format!("::notice::landing run: {a} is not switched on: {why}"));
    }
    for a in landing_apps.iter().filter(|a| !set.active.contains(*a)) {
        log(&format!(
            "::notice::landing run: {a} is switched on (the train reaches it and docs/ci-active-apps.toml does not name it): its legs run on this commit, so rule 54 builds only its installers (decision 382)"
        ));
    }
    asked.extend(landing_apps.iter().map(String::as_str));
    let beside = crate::active_apps::planned_beside_active(&set, env, crate::plan_ci::bundle_capable(&graph));
    let inactive = crate::active_apps::inactive(&set, &graph.apps, &beside, &asked);
    let mut plan = match &plan_app {
        Some(p) => only_app(&planned, p),
        None => planned.clone(),
    };
    if plan_app.is_none()
        && !full_check
        && let Some(b) = req.base.as_deref()
    {
        let base_active = crate::active_apps::active_at(&graph.apps, &|p: &str| {
            paddock_repo_graph::History::file_at(&history, b, p).map_err(|e| e.to_string())
        })
        .map_err(fail)?;
        for a in crate::active_apps::resume(&mut plan, &base_active, &inactive, &graph.apps) {
            log(&format!(
                "resumed: {a} is active here and was not at the base {}; it is planned in full",
                asked_for.base.as_deref().unwrap_or(b)
            ));
        }
    }
    crate::active_apps::apply(&mut plan, &inactive);
    let plan = plan;
    let narrow = (event == "pull_request" && plan_app.is_none())
        || member_run(
            &event,
            &env("PLAN_BASE").unwrap_or_default(),
            &env("PLAN_SINCE_RUN").unwrap_or_default(),
            plan_app.as_deref(),
        );
    let legs = matrix(
        &plan,
        &graph,
        MatrixOpts {
            narrow,
            webkit: wants_webkit(env),
            full_os: full_os(env),
        },
    )
    .map_err(fail)?;
    let legs = crate::plan_graph::narrow_app_legs(legs, &plan, &graph).map_err(|e| fail(e.to_string()))?;
    // The plan record (ADR 0117 D13): what this run's plan runs; never fails the plan.
    if plan_app.is_none() {
        let selected = crate::plan_graph::escape_selected(&plan, &legs, &crate::plan_ci::os_legs());
        let mut reach = |commit: &str| -> Result<(paddock_repo_graph::model::Reached, Vec<(String, String)>), String> {
            if let Ok((world, reached)) = &reach_model {
                return Ok((reached.clone(), crate::repo_model::projects(&world.inputs, &graph)));
            }
            let world = crate::repo_model::build_world(root, &history, &graph, Some(commit))?;
            let changed = crate::repo_model::changed_files(&history, &req)?;
            let reached = crate::repo_model::reach_in(&world, root, &req, &changed, &graph);
            Ok((reached, crate::repo_model::projects(&world.inputs, &graph)))
        };
        crate::escape_ci::cmd::save_ci(root, &req, selected, &mut reach, &mut |l| log(l));
    }
    match &plan_app {
        Some(p) => log(&format!("base: only {p}, every leg (a tag's gates)")),
        None => log(&format!("base: {reason}")),
    }
    // The one line that says which role the run was read as (ci_runs::role, the one reader): a landing that is read as another role
    // switches off the records, the publish, the landing scope and the yielding, and this line is where that shows first.
    log(&crate::ci_runs::role::describe(
        &event,
        &reference,
        env(crate::ci_runs::role::DISPATCH_ID_ENV).as_deref(),
    ));
    log("planner: graph");
    // A workflow command is read from standard output; with `--app` standard output is the answer, so there it goes to the log (the
    // app's job summary says it).
    if let Some(l) = crate::active_apps::line(&inactive, &graph.configs) {
        if app.is_some() {
            log(&l)
        } else {
            crate::log_text::oline(&format!("::notice::{l}"))
        }
    }
    // The tests of an inactive app that read the changed files as text (crate::text_audits): CI runs nothing of that app, so each is
    // NOT MEASURED here (ER-33); the member gate and the push gate run them (row `text-audits`).
    for hit in crate::text_audits::from_plan(&plan).iter().filter(|h| inactive.contains(&h.app)) {
        let line = crate::text_audits::not_measured_line(&hit.app, &hit.test, &hit.files, graph.config(&hit.app));
        if app.is_some() {
            log(&line)
        } else {
            crate::log_text::oline(&format!("::notice::{line}"))
        }
    }
    log(&serde_json::to_string_pretty(&plan).unwrap_or_default());
    if let Some(app) = app {
        if !graph.apps.contains(app) {
            return Err(fail(format!("unknown app {app} (no apps/{app}/paddock.ci.json)")));
        }
        let runs_it = plan["apps"].as_array().is_some_and(|a| a.iter().any(|x| x == app));
        let off = inactive.contains(app);
        if off {
            // User decision 193 (2026-11-30, ER-33): Gitea marks this run green because its plan job passed; it measured nothing.
            log(&format!(
                "::notice::{app}: NOT MEASURED: inactive ({} `active` does not name it), so this run runs none of its jobs and its green mark is the plan job only; the app is tested by {}",
                crate::active_apps::FILE,
                crate::active_apps::tested_by(Some(graph.config(app)))
            ));
        }
        let kinds: Vec<&str> = plan["kinds"][app]
            .as_array()
            .map(|k| k.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        log(&if runs_it {
            format!("{app}: affected ({})", kinds.join(", "))
        } else {
            format!("{app}: not affected by this change")
        });
        if let Some(path) = env("GITHUB_STEP_SUMMARY") {
            let verdict = if off {
                format!(
                    "NOT MEASURED: nothing ran, the green mark of this run is its plan job only ({} `active` does not name this app; it is tested by {}).",
                    crate::active_apps::FILE,
                    crate::active_apps::tested_by(Some(graph.config(app)))
                )
            } else if runs_it {
                "Affected: every job runs.".to_string()
            } else {
                "Not affected: nothing to run.".to_string()
            };
            append(&path, &format!("### {app}\n\nBase: {reason}\n\n{verdict}\n"))?;
        }
        // OS-scoped tests: the packages and filterset of the app's macOS leg of its own workflow (debrief.yml's `rust tests (macOS)`), from
        // its `hostTests`; empty when it declares none, so the job tests everything as before. A rerun writes its own filter instead.
        if let Some(path) = env("GITHUB_OUTPUT") {
            let host = crate::host_tests::read(
                graph.config(app),
                &format!("apps/{app}/paddock.ci.json"),
                &graph.derived(&format!("apps/{app}")).map_err(|e| fail(e.to_string()))?,
            )
            .map_err(fail)?;
            // A nightly or a tag run tests every package here too (`full_os` without PLAN_APP: the app's own workflow asks for it by name).
            let full = env("PLAN_FULL_OS").is_some_and(|v| v == "true")
                || env("PLAN_FULL").is_some_and(|v| v == "true")
                || env("GITHUB_EVENT_NAME").as_deref() == Some("schedule")
                || env("GITHUB_REF").is_some_and(|r| r.starts_with("refs/tags/"));
            let scope = host.filter(|_| !full).map(|h| h.scope("macos-latest")).unwrap_or_default();
            append(
                &path,
                &format!(
                    "host_packages_macos={}\nhost_filter_macos={}\ninactive={off}\n",
                    scope.packages.join(" "),
                    scope.filter
                ),
            )?;
            // The graph's selection of an app with its own workflow (debrief.yml): affected tests run alone, and the run says it was
            // partial so its old report-only line and its declared scope never count it complete.
            if runs_it {
                let dir = format!("apps/{app}");
                let narrowed = plan["graph"].get(format!("app:{app}")).is_some();
                let mut extra = crate::plan_graph::app_workflow_outputs(&plan, app, &graph, &dir)
                    .map_err(|e| fail(e.to_string()))?
                    .unwrap_or_default();
                // A narrowed selection this workflow cannot carry runs it in full; only the affected tests it carries are partial.
                extra.push(("partial".into(), (narrowed && !extra.is_empty()).to_string()));
                append(&path, &extra.iter().map(|(k, v)| format!("{k}={v}\n")).collect::<String>())?;
            }
        }
        return Ok(Report::new(serde_json::json!({ "affected": runs_it }), runs_it.to_string()));
    }
    let mut plan = plan;
    plan["filters"] = package_filters(&plan, &graph, narrow);
    plan["webkit"] = serde_json::json!(wants_webkit(env));
    let mut outputs = ci_outputs(&plan, &legs);
    // The installers this run owes (rule 54, user decision 784 (e)): which apps the register wants built, which of them this run's change
    // makes due, their legs and the record the scope line carries. A reused run plans nothing and records nothing.
    let reuse_run = env("PLAN_REUSE").as_deref() == Some("true");
    let installers: BTreeSet<String> = planned["installers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_str().map(str::to_string))
        .collect();
    let none_because = if narrow {
        Some("a member run builds no installers: the landing run of the final head builds them")
    } else if reference.starts_with("refs/tags/") {
        Some("a tag run of ci.yml builds no installers: the app's own release workflow does")
    } else if plan_app.is_some() || env("PLAN_RELEASE").is_some_and(|v| !v.is_empty()) {
        Some("an app's own gates (a release workflow's call of ci.yml) build no demo installers: the counting landing run does")
    } else {
        None
    };
    let mut wanted = bundles_wanted(root, &graph).map_err(fail)?;
    // A full check (the nightly) that is no landing builds installers only for the apps it plans: with the demos out of the nightly, theirs too.
    let unplanned = if full_check && !landing {
        crate::active_apps::take_unplanned(&mut wanted, &inactive)
    } else {
        None
    };
    let none_because = none_because.or(unplanned.as_deref());
    let (bundle_record, due) = crate::plan_ci::bundle_record(&crate::plan_ci::BundleAsk {
        wanted: &wanted,
        everything: planned["all"] == Value::Bool(true),
        installers: &installers,
        none_because,
        head: &req.head,
    });
    let bundle_legs = if reuse_run {
        Vec::new()
    } else {
        crate::plan_ci::bundle_legs(&graph, &due).map_err(fail)?
    };
    for (app, entry) in &bundle_record.apps {
        let word = if matches!(entry, crate::run_scope::BundleEntry::Due(_)) {
            "due"
        } else {
            "not due"
        };
        log(&format!("bundles: {app} {word}: {}", entry.why()));
    }
    if !bundle_record.note.is_empty() {
        log(&format!("::notice::bundles: {}", bundle_record.note));
    }
    outputs.push(("bundle_legs".into(), serde_json::to_string(&bundle_legs).unwrap_or_default()));
    outputs.push(("any_bundle".into(), (!bundle_legs.is_empty()).to_string()));
    // OS-scoped tests: the legs of the `crate` and `paddock-dev` jobs (the one function the rerun-everything plan uses too).
    let ws = workspace_legs_of(root, env, &graph, &plan, &log)?;
    outputs.extend(ws.outputs);
    let (emitted_legs, workspace_oses, cache_reused) = (ws.emitted, ws.oses, ws.reused);
    // Whether this run is OS-scoped: some leg tests only the packages with OS-specific code (declared in its scope line, `os_full`).
    let os_scoped = ws.host_scoped
        || legs
            .iter()
            .any(|l| !l["host_packages"].as_str().unwrap_or("").is_empty() || !l["host_filter"].as_str().unwrap_or("").is_empty());
    // The graph's narrowed projects (ADR 0117 §5): `./dev ci run` reads them (`selection`), and the run is partial when any.
    let (smoke, affected) = crate::plan_graph::partial_projects(&plan);
    let [selection, partial] = crate::plan_graph::OUTPUTS;
    outputs.push((selection.into(), crate::plan_graph::selection_output(&plan).to_string()));
    outputs.push((partial.into(), (!smoke.is_empty() || !affected.is_empty()).to_string()));
    // ADR 0113: the run declares its scope as data (what it ran, what a push to main does for this tree); `ci verdict` compares them.
    // A reused run (`PLAN_REUSE`, ci.yml's reuse step found a complete green run of this commit) runs no job: no job reads an empty
    // `rerun_jobs` as its own, and it declares that it ran nothing.
    let reused = env("PLAN_REUSE").as_deref() == Some("true");
    if reused {
        outputs.push(("rerun_jobs".into(), "[]".into()));
    }
    let model = scope_model(root);
    let os_legs = crate::plan_ci::os_legs();
    let filter_of = |p: &Value, k: &str| p["filters"][k].as_str().unwrap_or("").to_string();
    let mut ran = if reused {
        Scope::default()
    } else {
        scope_of(
            &model,
            &plan,
            &legs,
            wants_webkit(env),
            &os_legs,
            &[filter_of(&plan, "crates").as_str(), filter_of(&plan, "paddockDev").as_str()],
        )
    };
    ran.os_full = !os_scoped;
    if !reused {
        let (smoke, affected) = crate::plan_graph::partial_projects(&plan);
        ran.smoke = smoke;
        ran.affected = affected;
    }

    // A push to main is its own measure (its plan is the diff from the last green main), and so is a train's landing run (its plan is
    // the diff from main's last complete commit, ADR 0117 WP-8: the push to main reuses it); every other run is measured against the
    // whole tree, which is what a run with a member base, an app only or a rerun is not.
    // The need is the whole tree's except for a push to main and a landing (their own plan): a tag needs the former (P2-3).
    let need_whole = !((event == "push" || landing) && plan_app.is_none());
    let need_plan = if (event == "push" || landing) && plan_app.is_none() {
        plan.clone()
    } else if req.all {
        planned.clone()
    } else {
        let all = Request {
            files: Vec::new(),
            all: true,
            explain: true,
            root: None,
            base: None,
            head: "HEAD".into(),
        };
        match &reach_model {
            // The world of the request serves the whole tree's need too (the model does not depend on what changed): one build.
            Ok((world, _)) => {
                let reached = crate::repo_model::reach_in(world, root, &all, &[], &graph);
                crate::plan_graph::plan(&reached, world, &graph, root, &planner.lint_phases)
            }
            // No model: the whole plan, as above (fail closed).
            Err(_) => crate::plan_graph::whole(&graph, "everything (the repository graph could not be read)"),
        }
    };
    let mut need_plan = need_plan;
    crate::active_apps::apply(&mut need_plan, &inactive);
    let need_legs = matrix(
        &need_plan,
        &graph,
        MatrixOpts {
            narrow: false,
            webkit: false,
            full_os: true,
        },
    )
    .map_err(fail)?;
    // A push to main's scope has no WebKit and no reference-app end-to-end jobs (the nightly's), so a train's full run is complete
    // without them (user, 2026-11-24).
    let mut need = scope_of(&model, &need_plan, &need_legs, false, &os_legs, &[]);
    // A narrowed `crate` or `paddock-dev` job runs on the legs the selection kept, and a push's or a landing's need (its own plan)
    // asks for it there only: one definition for both (ER-22; train y, run 9243). The whole tree's need is not narrowed.
    crate::plan_graph::declare_selected_legs(&mut ran, &mut need, !reused, !need_whole, &workspace_oses);
    // A push's or a landing's need is its own diff: the line names the base it was diffed from (a push reuses a landing run of
    // the same diff only, review round 2 P1-A).
    let need_base = if need_whole { None } else { base.as_deref() };
    // ADR 0123 §3: the display name of every job the run should have, rendered by the job model over the legs this plan emitted.
    let empty: Vec<Value> = Vec::new();
    let expected = expected_names(
        root,
        &outputs,
        &PlannedLegs {
            crate_legs: emitted_legs.get("crate").unwrap_or(&empty),
            paddock_dev_legs: emitted_legs.get("paddock-dev").unwrap_or(&empty),
            apps: &legs,
            bundles: &bundle_legs,
        },
        &log,
    );
    let scope_line = ci_scope(ran, false, need, need_whole)
        .with_expected(expected)
        .with_base(need_base)
        .with_inactive(inactive.clone())
        .with_reused(cache_reused)
        .with_bundles((!reuse_run).then_some(bundle_record))
        .line();
    log(&scope_line);
    // The same line in the plan record's artifact: the plan job's log can be lost or cut short, the artifact is not.
    if plan_app.is_none() {
        crate::escape_ci::cmd::add_scope(&scope_line, &mut |l| log(l));
    }
    if narrow {
        log("narrowed to the packages the change reaches (a member run; the final head's full run tests the rest)");
    }
    crate::plan_ci::matrix_gaps(&outputs).map_err(fail)?;
    if let Some(path) = env("GITHUB_OUTPUT") {
        append(&path, &outputs.iter().map(|(k, v)| format!("{k}={v}\n")).collect::<String>())?;
    }
    if let Some(path) = env("GITHUB_STEP_SUMMARY") {
        append(&path, &summary(&plan, &reason, &legs, &graph.configs))?;
    }
    Ok(Report::new(
        serde_json::json!({ "base": base, "reason": reason, "apps": legs.len() }),
        String::new(),
    ))
}

/// What the `crate` and `paddock-dev` jobs' matrices hold, as the normal plan and the rerun-everything plan both write them (one
/// definition, ER-22: the rerun path wrote neither list and its two jobs ran with an empty matrix, run 11185).
struct WorkspaceLegs {
    /// `crate_legs` and `paddock_dev_legs`, as plan job outputs.
    outputs: Vec<(String, String)>,
    /// The legs by job id (`crate`, `paddock-dev`), for the expected job names.
    emitted: BTreeMap<&'static str, Vec<Value>>,
    /// The runners each job's legs run on.
    oses: BTreeMap<&'static str, BTreeSet<String>>,
    /// Some leg tests only the packages with OS-specific code (the run is OS-scoped).
    host_scoped: bool,
    /// The packages the test cache left out, by job.
    reused: BTreeMap<String, Vec<String>>,
}

/// The legs of the `crate` and `paddock-dev` jobs with what each runner tests (`hostTests` of their contracts), for `plan`.
fn workspace_legs_of(
    root: &Path,
    env: &dyn Fn(&str) -> Option<String>,
    graph: &crate::plan::RepoGraph,
    plan: &Value,
    log: &dyn Fn(&str),
) -> Result<WorkspaceLegs, CliError> {
    let mut outputs: Vec<(String, String)> = Vec::new();
    let mut host_scoped = false;
    let os_runners = crate::plan_ci::os_legs();
    let mut workspace_oses: BTreeMap<&'static str, BTreeSet<String>> = BTreeMap::new();
    // The test-result cache's plan (ADR 0116 §5): the packages each runner class skips, from the file `ci test-cache plan` wrote. No file,
    // an unreadable one, or an empty plan (the switch is off) means nothing is skipped; a bad file is said, never read as a plan.
    let reuse_plan = env(crate::test_cache::plan::ENV_FILE)
        .filter(|p| !p.trim().is_empty())
        .and_then(|p| {
            match std::fs::read_to_string(&p)
                .map_err(|e| e.to_string())
                .and_then(|t| crate::test_cache::plan::ReusePlan::parse(&t))
            {
                Ok(plan) => Some(plan),
                Err(e) => {
                    log(&format!("::notice::test-cache: no reuse in this plan: {e}"));
                    None
                }
            }
        })
        .unwrap_or_default();
    let mut cache_reused: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut emitted_legs: BTreeMap<&'static str, Vec<Value>> = BTreeMap::new();
    for (name, contract, key, workspace_dir) in [
        ("crate_legs", CRATES_CONTRACT, "crates", "crates"),
        ("paddock_dev_legs", PADDOCK_DEV_CONTRACT, "paddockDev", "tools/paddock-dev"),
    ] {
        let host = if full_os(env) {
            None
        } else {
            read_host_tests(root, contract, &graph.derived(workspace_dir).map_err(|e| fail(e.to_string()))?).map_err(fail)?
        };
        host_scoped |= host.is_some();
        // The packages a member run reaches in this workspace (the plan's list, when the run is narrowed to it: the member filter is set).
        let reached: Option<Vec<String>> = (!plan["filters"][key].as_str().unwrap_or("").is_empty()).then(|| {
            crate::plan::reached_workspaces(plan)
                .narrowed_names(workspace_dir)
                .map(|n| n.into_iter().collect())
                .unwrap_or_default()
        });
        let member = plan["filters"][key].as_str().unwrap_or("");
        let mut legs_of = workspace_legs(&os_runners, host.as_ref(), member, reached.as_deref());
        let id = if key == "crates" { "crates" } else { "paddock-dev" };
        legs_of = crate::plan_graph::narrow_workspace_legs(legs_of, plan, graph, id, workspace_dir).map_err(|e| fail(e.to_string()))?;
        // The Linux tests of the `crate` job run as parallel jobs of whole packages when coverage does not run (user decision 2026-11-26):
        // a core change no longer runs as one long job. Before the reuse below, so a partition drops the packages it need not run.
        if key == "crates" && !coverage_run(env) {
            let packages: Vec<String> = graph
                .cargo
                .iter()
                .filter(|(_, n)| n.workspace == workspace_dir)
                .map(|(_, n)| n.name.clone())
                .collect();
            legs_of = crate::plan_ci::partition_linux_legs(legs_of, &packages, crate::plan_ci::LINUX_PARTITIONS);
        }
        // paddock-dev is one package with about 2,700 tests: its Linux tests run as parallel nextest partitions (user decision 107a,
        // 2026-11-27; it has no coverage run, so every run splits). A narrowed leg stays whole.
        if key == "paddockDev" {
            legs_of = crate::plan_whole_tree::partition_legs(plan, legs_of, crate::plan_ci::LINUX_PARTITIONS);
        }
        // Packages with a valid pass of the same key are left out of the legs' tests (never the declared filter: the run stays whole).
        let job = if key == "crates" { "crate" } else { "paddock-dev" };
        let applied = crate::test_cache::plan::apply(legs_of, job, &reuse_plan, key != "crates" || !coverage_run(env));
        legs_of = applied.legs;
        cache_reused.extend(applied.reused);
        emitted_legs.insert(if key == "crates" { "crate" } else { "paddock-dev" }, legs_of.clone());
        workspace_oses.insert(
            if key == "crates" { "crate" } else { "paddock-dev" },
            crate::plan_graph::legs_oses(&legs_of),
        );
        outputs.push((name.into(), serde_json::to_string(&legs_of).unwrap_or_default()));
    }
    Ok(WorkspaceLegs {
        outputs,
        emitted: emitted_legs,
        oses: workspace_oses,
        host_scoped,
        reused: cache_reused,
    })
}

/// The job model of ci.yml, which names the jobs of a scope (ADR 0123). A workflow that cannot be read or modelled gives an empty model
/// (the warning is [`expected_names`]'s): the scope then names no per-runner or reference-app job and the line expects no job names, so
/// a reader reports the run as not measured (ER-33), never a pass.
fn scope_model(root: &Path) -> paddock_ci_config::jobs::JobModel {
    load_model(root).unwrap_or(paddock_ci_config::jobs::JobModel { jobs: Vec::new() })
}

/// The jobs the run should have by display name ([`expected_of`]); empty for a run that ran nothing. A workflow that cannot be read or
/// modelled gives an empty map and a warning: the scope reader then reports the run's job names as not measured (ER-33), never a pass.
fn expected_names(root: &Path, outputs: &[(String, String)], planned: &PlannedLegs, log: &dyn Fn(&str)) -> ExpectedMap {
    load_model(root)
        .and_then(|m| expected_of(&m, outputs, planned))
        .unwrap_or_else(|e| {
            log(&format!(
                "::warning::dev plan: {e}; the scope line expects no job names, so a reader reports them as not measured"
            ));
            ExpectedMap::new()
        })
}

/// The repository graph's reach of a request (ADR 0117): the model of the head and the reach of its changed files.
fn graph_reach(
    root: &Path,
    history: &GitHistory,
    req: &Request,
    graph: &crate::plan::RepoGraph,
) -> Result<(crate::repo_model::World, paddock_repo_graph::model::Reached), String> {
    let changed = crate::repo_model::changed_files(history, req)?;
    crate::repo_model::world_reach(root, history, req, graph, &changed)
}

/// The contract that declares the `hostTests` of the shared crates.
pub(crate) const CRATES_CONTRACT: &str = "crates/paddock.ci.json";
/// The contract that declares the `hostTests` of paddock-dev (a one-crate workspace: test-name prefixes).
pub(crate) const PADDOCK_DEV_CONTRACT: &str = "tools/paddock-dev/paddock.ci.json";

/// The `hostTests` of the contract at `path` (from the repository root); `None` when the file or the field is absent.
pub(crate) fn read_host_tests(root: &Path, path: &str, derived: &crate::host_tests::Derived) -> Result<Option<HostTests>, String> {
    let Ok(text) = std::fs::read_to_string(root.join(path)) else {
        return Ok(None);
    };
    let contract = crate::ci_run::contract::parse(path, &text)?;
    crate::host_tests::read(&contract, path, derived)
}

/// The workflow file a run names (`ci.yml`), from this checkout; `None` for a name that is not a plain file name.
fn workflow_text(root: &Path, file: &str) -> Option<String> {
    let plain = !file.is_empty() && file.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    plain
        .then(|| std::fs::read_to_string(root.join(".gitea/workflows").join(file)).ok())
        .flatten()
}

/// Reads a finished run of this repository and decides what of it reruns; its phases go to the log (standard error).
pub(crate) fn read_since_run(root: &Path, env: &dyn Fn(&str) -> Option<String>, id: u64) -> Result<SincePlan, String> {
    let server = crate::ci_server::resolve(None, env)?;
    let repo = env("GITHUB_REPOSITORY").unwrap_or_else(|| crate::ci_server::REPO.into());
    let token = env("PLAN_TOKEN")
        .filter(|t| !t.is_empty())
        .or_else(|| env("GITEA_TOKEN"))
        .unwrap_or_default();
    let mut http = CurlHttp;
    let mut runs = GiteaRuns::new(&mut http, &server, &repo, token);
    crate::plan_since::since_run(&mut runs, id, &|f| workflow_text(root, f), &mut |l| crate::log_text::eline(l))
}

/// Appends the outputs and the summary of a `--ci` run to the files the workflow names.
fn write_ci(env: &dyn Fn(&str) -> Option<String>, outputs: &[(String, String)], md: &str) -> Result<(), CliError> {
    crate::plan_ci::matrix_gaps(outputs).map_err(fail)?;
    if let Some(path) = env("GITHUB_OUTPUT") {
        append(&path, &outputs.iter().map(|(k, v)| format!("{k}={v}\n")).collect::<String>())?;
    }
    if let Some(path) = env("GITHUB_STEP_SUMMARY") {
        append(&path, md)?;
    }
    Ok(())
}

/// CI with `PLAN_SINCE_RUN`: the outputs that rerun only what failed in that run. A run that cannot be read or has not finished
/// stops the plan with an error (a rerun must not quietly become a full run); a run whose failures cannot be told job by job
/// plans everything with a warning (a rerun never runs less than failed).
fn since_ci(root: &Path, env: &dyn Fn(&str) -> Option<String>, run: &str) -> Result<Report, CliError> {
    let id: u64 = run
        .parse()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| fail(format!("PLAN_SINCE_RUN must be a run number, not {run:?}")))?;
    since_ci_with(root, env, id, read_since_run(root, env, id))
}

/// The workflow file of an app's own workflow (`workflow` of `apps/<app>/paddock.ci.json`), `None` for a leg of ci.yml.
fn app_workflow(root: &Path, app: &str) -> Result<Option<String>, CliError> {
    let path = root.join("apps").join(app).join("paddock.ci.json");
    let text = std::fs::read_to_string(&path).map_err(|e| fail(format!("{} cannot be read: {e}", path.display())))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| fail(format!("{} is not JSON: {e}", path.display())))?;
    Ok(v["workflow"].as_str().map(str::to_string))
}

/// `--ci --app <app>` with `PLAN_SINCE_RUN`: a rerun of what failed in a run of the app's own workflow. `true` on stdout (the
/// run is needed), the outputs and the summary to the files the workflow names; the log to standard error (standard output
/// is the answer). Errors as [`since_ci`]: an unreadable or unfinished run, a run of another workflow, an app without its own
/// workflow, or a full run's failure rerun in a run that is not full.
fn since_app(root: &Path, env: &dyn Fn(&str) -> Option<String>, app: &str, run: &str) -> Result<Report, CliError> {
    let id: u64 = run
        .parse()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| fail(format!("PLAN_SINCE_RUN must be a run number, not {run:?}")))?;
    let workflow = app_workflow(root, app)?.ok_or_else(|| {
        fail(format!(
            "{app} is a leg of ci.yml, not its own workflow: rerun ci.yml with since_run"
        ))
    })?;
    // An inactive app reruns nothing (crate::active_apps), like its plan.
    let set = crate::active_apps::ActiveApps::load(root).map_err(fail)?;
    let tag = env("GITHUB_REF").is_some_and(|r| r.starts_with("refs/tags/"));
    if !crate::active_apps::own_full_run(env) && !tag && !set.active.contains(app) {
        eprintln!(
            "{app}: inactive ({} `active` does not name it): the rerun runs none of its jobs",
            crate::active_apps::FILE
        );
        write_ci(
            env,
            &[("inactive".into(), "true".into())],
            &format!("### Rerun of run {id} ({workflow})\n\nInactive: nothing runs (docs/ci-active-apps.toml).\n"),
        )?;
        return Ok(Report::new(
            serde_json::json!({ "sinceRun": id, "inactive": true }),
            "false".to_string(),
        ));
    }
    since_app_with(env, app, &workflow, id, read_since_run(root, env, id))
}

fn since_app_with(
    env: &dyn Fn(&str) -> Option<String>,
    app: &str,
    workflow: &str,
    id: u64,
    read: Result<SincePlan, String>,
) -> Result<Report, CliError> {
    let profile = APP_WORKFLOWS.iter().find(|a| a.file == workflow).ok_or_else(|| {
        fail(format!(
            "{workflow} ({app}) has no rerun of failures yet (plan_since::APP_WORKFLOWS)"
        ))
    })?;
    let plan = read.map_err(|e| fail(format!("the rerun of run {id} cannot be planned: {e}")))?;
    if plan.workflow != workflow {
        return Err(fail(format!(
            "run {id} is a run of {}; {workflow} reruns only its own runs (ci.yml takes its own since_run)",
            plan.workflow
        )));
    }
    if let Some(why) = &plan.everything {
        eprintln!("::warning::dev plan --since-run {id}: {why}; this run tests everything");
        write_ci(
            env,
            &[],
            &format!("### Rerun of run {id} ({workflow})\n\nEverything runs: the rerun cannot be narrowed ({why}).\n"),
        )?;
        return Ok(Report::new(
            serde_json::json!({ "sinceRun": id, "everything": why }),
            "true".to_string(),
        ));
    }
    if plan.needs_full() && env("PLAN_FULL").as_deref() != Some("true") {
        return Err(fail(format!(
            "run {id} was a full run and a job only a full run has, or one it changes, failed; dispatch the rerun with {}: true as well",
            profile.full_input
        )));
    }
    eprintln!("{}", serde_json::to_string_pretty(&plan.to_json()).unwrap_or_default());
    write_ci(env, &plan.app_outputs(), &plan.summary())?;
    Ok(Report::new(plan.to_json(), "true".to_string()))
}

fn since_ci_with(root: &Path, env: &dyn Fn(&str) -> Option<String>, id: u64, read: Result<SincePlan, String>) -> Result<Report, CliError> {
    let plan = read.map_err(|e| fail(format!("the rerun of run {id} cannot be planned: {e}")))?;
    if !matches!(plan.workflow.as_str(), "ci.yml" | "ci.yaml") {
        return Err(fail(format!(
            "run {id} is a run of {}; ci.yml reruns only its own runs (rerun that workflow's failed jobs by hand)",
            plan.workflow
        )));
    }
    // The WebKit legs too when a WebKit job or leg failed, or the matrix would have no leg to rerun it in.
    let webkit = wants_webkit(env) || plan.needs_webkit();
    let history = GitHistory::new(root, TIMEOUT);
    let all = Request {
        files: Vec::new(),
        all: true,
        explain: true,
        root: None,
        base: None,
        head: "HEAD".into(),
    };
    let (graph, mut everything) = planned_with_graph(root, &history, &all).map_err(|e| fail(e.to_string()))?;
    // A rerun never runs an inactive app either (crate::active_apps).
    let set = crate::active_apps::ActiveApps::load(root).map_err(fail)?;
    // The apps of the failed `app` legs count as asked for, as an explicit `--app` does: a leg of an inactive app (the demos, `active = []`) that
    // failed must rerun, or the failed-only round plans no leg for it, runs nothing and can end green.
    let asked_apps: Vec<String> = plan
        .reruns
        .iter()
        .filter(|r| r.key.as_deref() == Some("app"))
        .filter_map(|r| r.leg.app.clone())
        .collect();
    let asked: Vec<&str> = asked_apps.iter().map(String::as_str).collect();
    let beside = crate::active_apps::planned_beside_active(&set, env, crate::plan_ci::bundle_capable(&graph));
    let inactive = crate::active_apps::inactive(&set, &graph.apps, &beside, &asked);
    crate::active_apps::apply(&mut everything, &inactive);
    let legs = matrix(
        &everything,
        &graph,
        MatrixOpts {
            narrow: false,
            webkit,
            ..MatrixOpts::default()
        },
    )
    .map_err(fail)?;
    // ADR 0113: a rerun of failures is never complete; it declares the scope a push to main needs and that it ran none of it.
    let need_legs = matrix(
        &everything,
        &graph,
        MatrixOpts {
            narrow: false,
            webkit: true,
            ..MatrixOpts::default()
        },
    )
    .map_err(fail)?;
    let model = scope_model(root);
    let need = scope_of(&model, &everything, &need_legs, true, &crate::plan_ci::os_legs(), &[]);
    eprintln!(
        "{}",
        ci_scope(Scope::default(), true, need, true).with_inactive(inactive.clone()).line()
    );
    // Every installer leg the register wants: a failed `bundle` leg of the earlier run reruns from this matrix, and an everything rerun runs
    // them all (a rerun is never a landing's counting run, so it writes no bundles record).
    // A rerun of everything in a full check builds none for an app it does not plan (a failed leg of a rerun is asked for by name).
    let mut wanted = bundles_wanted(root, &graph).map_err(fail)?;
    if crate::active_apps::full_check(env) && plan.everything.is_some() {
        crate::active_apps::take_unplanned(&mut wanted, &inactive);
    }
    let bundle_all = crate::plan_ci::bundle_legs(&graph, &wanted).map_err(fail)?;
    if let Some(why) = &plan.everything {
        println!("::warning::dev plan --since-run {id}: {why}; this run tests everything");
        let reason = format!("everything: the rerun of run {id} cannot be narrowed ({why})");
        eprintln!("base: {reason}");
        let mut outputs = ci_outputs(&everything, &legs);
        // The `crate` and `paddock-dev` jobs are switched on by the same plan, so their matrices come from the one function the normal plan
        // uses; without them both jobs ran with an empty matrix and failed unstarted (run 11185, also on main).
        let ws = workspace_legs_of(root, env, &graph, &everything, &|l| crate::log_text::eline(l))?;
        outputs.extend(ws.outputs);
        outputs.push(("bundle_legs".into(), serde_json::to_string(&bundle_all).unwrap_or_default()));
        outputs.push(("any_bundle".into(), (!bundle_all.is_empty()).to_string()));
        write_ci(env, &outputs, &summary(&everything, &reason, &legs, &graph.configs))?;
        return Ok(Report::new(serde_json::json!({ "sinceRun": id, "everything": why }), String::new()));
    }
    let outputs = plan.ci_outputs(&legs, &bundle_all, &mut |w| println!("{w}"));
    eprintln!("{}", serde_json::to_string_pretty(&plan.to_json()).unwrap_or_default());
    write_ci(env, &outputs, &plan.summary())?;
    Ok(Report::new(plan.to_json(), String::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_landing_run_with_a_landing_base_switches_on_the_apps_its_plan_reaches() {
        use crate::ci_runs::role::Role;
        let apps: std::collections::BTreeSet<String> = ["dyno", "debrief"].iter().map(|a| a.to_string()).collect();
        let planned = serde_json::json!({"all": false, "apps": ["dyno", "not-an-app"]});
        assert_eq!(landing_reached_apps(Role::Landing, "abc", &planned, &apps), ["dyno"]);
        let everything = serde_json::json!({"all": true});
        assert_eq!(landing_reached_apps(Role::Landing, "abc", &everything, &apps).len(), 2);
        // Every other role, and a landing with no base, switches none on.
        for role in [Role::Trial, Role::Main, Role::Scheduled, Role::Rule54, Role::Other] {
            assert!(landing_reached_apps(role, "abc", &planned, &apps).is_empty(), "{role:?}");
        }
        assert!(landing_reached_apps(Role::Landing, " ", &planned, &apps).is_empty());
    }

    struct Fake {
        pages: Vec<Result<Value, String>>,
        urls: Vec<String>,
    }

    impl Http for Fake {
        fn get_json(&mut self, url: &str, _token: &str) -> Result<Value, String> {
            self.urls.push(url.to_string());
            if self.pages.is_empty() {
                Ok(serde_json::json!({"workflow_runs": []}))
            } else {
                self.pages.remove(0)
            }
        }
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn an_unreadable_or_unfinished_run_stops_the_rerun_plan_with_an_error() {
        let root = tempfile::tempdir().unwrap();
        let e = since_ci_with(root.path(), &no_env, 7, Err("run 7 is running: wait until it finishes".into()))
            .err()
            .unwrap();
        assert!(e.text().contains("run 7 is running"), "{}", e.text());
    }

    /// Run 11185: a rerun that plans everything (run 11180's `bundle` job never started) switched on `crate` and `paddock-dev` and wrote
    /// neither matrix, so both jobs failed unstarted under their unexpanded names (the same on main). Every job the rerun-everything plan
    /// switches on gets its legs from the one function the normal plan uses; the guard (`plan_ci::matrix_gaps`) would end the plan otherwise.
    #[test]
    fn the_rerun_everything_plan_writes_the_legs_of_every_job_it_switches_on() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let out_text = out.to_string_lossy().to_string();
        let env = move |k: &str| (k == "GITHUB_OUTPUT").then(|| out_text.clone());
        let plan = SincePlan {
            run: 11180,
            workflow: "ci.yml".into(),
            head: "h".into(),
            reruns: Vec::new(),
            not_rerun: 0,
            everything: Some("a failed job this ci.yml cannot gate alone".into()),
            full_ran: false,
            expected: ExpectedMap::new(),
        };
        since_ci_with(root, &env, 11180, Ok(plan)).unwrap_or_else(|e| panic!("{}", e.text()));
        let written = std::fs::read_to_string(&out).unwrap();
        let get = |k: &str| written.lines().find_map(|l| l.strip_prefix(&format!("{k}=")));
        assert_eq!(
            get("crates"),
            Some("true"),
            "positive control: the rerun-everything plan switches the crates on: {written}"
        );
        for (switch, list, job) in crate::plan_ci::MATRIX_OUTPUTS {
            if get(switch) == Some("true") {
                let legs: Vec<Value> = serde_json::from_str(get(list).unwrap_or("")).unwrap_or_default();
                assert!(!legs.is_empty(), "{job} is switched on ({switch}) and its matrix {list} is empty");
            }
        }
    }

    /// A rerun that plans everything of the live tree plans no inactive app: a plain rerun only the active apps, a rerun of a full check
    /// (`PLAN_FULL_OS`) the demos beside them while the live set's `nightly_demos` is on (decision 907 of 2026-12-22), and neither a product
    /// the set does not name (decision 892 of 2026-12-22). The installers follow the apps.
    #[test]
    fn a_live_rerun_of_everything_plans_no_inactive_product() {
        use crate::ci_runs::dispatch_guards::demos_in;
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
        let set = crate::active_apps::ActiveApps::load(root).unwrap();
        let active = set.active;
        let demos = demos_in(root).unwrap();
        assert!(!demos.is_empty(), "positive control: the tree has demos");
        for full in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let out = dir.path().join("out");
            let out_text = out.to_string_lossy().to_string();
            let env = move |k: &str| match k {
                "GITHUB_OUTPUT" => Some(out_text.clone()),
                "PLAN_FULL_OS" if full => Some("true".to_string()),
                _ => None,
            };
            let plan = SincePlan {
                run: 11180,
                workflow: "ci.yml".into(),
                head: "h".into(),
                reruns: Vec::new(),
                not_rerun: 0,
                everything: Some("a failed job this ci.yml cannot gate alone".into()),
                full_ran: false,
                expected: ExpectedMap::new(),
            };
            since_ci_with(root, &env, 11180, Ok(plan)).unwrap_or_else(|e| panic!("{}", e.text()));
            let written = std::fs::read_to_string(&out).unwrap();
            let apps = written.lines().find_map(|l| l.strip_prefix("apps=")).unwrap();
            let legs: Vec<Value> = serde_json::from_str(apps).unwrap();
            let planned: BTreeSet<String> = legs.iter().filter_map(|l| l["app"].as_str()).map(str::to_string).collect();
            let with_demos = full && set.nightly_demos;
            let allowed = if with_demos { &active | &demos } else { active.clone() };
            assert!(
                planned.is_subset(&allowed),
                "full check {full}: {planned:?} is more than {allowed:?}"
            );
            assert!(
                !with_demos || demos.is_subset(&planned),
                "a full check plans the demos: {planned:?}"
            );
            let bundles: Vec<Value> = serde_json::from_str(written.lines().find_map(|l| l.strip_prefix("bundle_legs=")).unwrap()).unwrap();
            assert_eq!(bundles.is_empty(), full && !with_demos, "full check {full}: {bundles:?}");
        }
    }

    /// A failed-only round after a failed `app shell-demo (ubuntu-latest)` leg: the demos are inactive (`active = []` in
    /// docs/ci-active-apps.toml), the rerun planner used to leave them out, planned no leg, ran nothing and could end green. The apps of the
    /// failed legs count as asked for, so their leg is planned (and the guard would end the plan if it were not: `app` named by `rerun_jobs`).
    #[test]
    fn a_failed_leg_of_an_inactive_app_reruns_that_leg() {
        use crate::plan_since::{Leg, Rerun, Scope};
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let out_text = out.to_string_lossy().to_string();
        let env = move |k: &str| (k == "GITHUB_OUTPUT").then(|| out_text.clone());
        let plan = SincePlan {
            run: 11180,
            workflow: "ci.yml".into(),
            head: "h".into(),
            reruns: vec![Rerun {
                id: 9,
                name: "app shell-demo (ubuntu-latest)".into(),
                key: Some("app".into()),
                leg: Leg {
                    app: Some("shell-demo".into()),
                    os: Some("ubuntu-latest".into()),
                    ..Leg::default()
                },
                scope: Scope::Job("its log could not be read".into()),
                vitest: Vec::new(),
            }],
            not_rerun: 20,
            everything: None,
            full_ran: false,
            expected: ExpectedMap::new(),
        };
        since_ci_with(root, &env, 11180, Ok(plan)).unwrap_or_else(|e| panic!("{}", e.text()));
        let written = std::fs::read_to_string(&out).unwrap();
        let get = |k: &str| written.lines().find_map(|l| l.strip_prefix(&format!("{k}=")));
        let legs: Vec<Value> = serde_json::from_str(get("apps").unwrap_or("")).unwrap_or_default();
        assert!(
            legs.iter().any(|l| l["app"] == "shell-demo" && l["os"] == "ubuntu-latest"),
            "the failed leg of an inactive app is planned again: {written}"
        );
        assert_eq!(get("any_app"), Some("true"), "{written}");
    }

    fn debrief_plan(full_ran: bool, key: &str) -> SincePlan {
        use crate::plan_since::{Leg, Rerun, Scope};
        SincePlan {
            run: 7961,
            workflow: "debrief.yml".into(),
            head: "h".into(),
            reruns: vec![Rerun {
                id: 1,
                name: "x".into(),
                key: Some(key.into()),
                leg: Leg::default(),
                scope: Scope::Tests {
                    filter: "(binary_id(=a) & test(=b))".into(),
                    tests: vec![],
                },
                vitest: vec![],
            }],
            not_rerun: 19,
            everything: None,
            full_ran,
            expected: Default::default(),
        }
    }

    #[test]
    fn an_app_workflow_rerun_writes_its_outputs_and_answers_true() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("out");
        let summary = dir.path().join("summary");
        let (o, m) = (output.display().to_string(), summary.display().to_string());
        let env = |k: &str| match k {
            "GITHUB_OUTPUT" => Some(o.clone()),
            "GITHUB_STEP_SUMMARY" => Some(m.clone()),
            _ => None,
        };
        let r = since_app_with(&env, "debrief", "debrief.yml", 7961, Ok(debrief_plan(false, "rust-test-macos"))).unwrap();
        assert_eq!(r.text, "true");
        let out = std::fs::read_to_string(&output).unwrap();
        assert!(out.contains("rerun_jobs=[\"rust-test-macos\"]\n"), "{out}");
        assert!(out.contains("rust_test_macos_filter=(binary_id(=a) & test(=b))\n"), "{out}");
        assert!(
            std::fs::read_to_string(&summary)
                .unwrap()
                .contains("Rerun of run 7961 (debrief.yml)")
        );
    }

    #[test]
    fn an_app_workflow_rerun_refuses_another_workflows_run_and_a_full_runs_failure_in_a_run_that_is_not_full() {
        let e = since_app_with(
            &no_env,
            "debrief",
            "debrief.yml",
            7,
            Ok({
                let mut p = debrief_plan(false, "crate");
                p.workflow = "ci.yml".into();
                p
            }),
        )
        .err()
        .unwrap();
        assert!(e.text().contains("run 7 is a run of ci.yml"), "{}", e.text());
        let e = since_app_with(&no_env, "debrief", "debrief.yml", 7, Ok(debrief_plan(true, "e2e")))
            .err()
            .unwrap();
        assert!(e.text().contains("dispatch the rerun with bundles: true"), "{}", e.text());
        let full = |k: &str| (k == "PLAN_FULL").then(|| "true".to_string());
        assert!(since_app_with(&full, "debrief", "debrief.yml", 7, Ok(debrief_plan(true, "e2e"))).is_ok());
        assert!(
            since_app_with(&no_env, "debrief", "debrief.yml", 7, Ok(debrief_plan(true, "rust-test"))).is_ok(),
            "a job a full run does not change reruns in any run"
        );
        let e = since_app_with(&no_env, "dyno", "dyno.yml", 7, Ok(debrief_plan(false, "x")))
            .err()
            .unwrap();
        assert!(e.text().contains("has no rerun of failures yet"), "{}", e.text());
        let e = since_app_with(&no_env, "debrief", "debrief.yml", 7, Err("run 7 is running".into()))
            .err()
            .unwrap();
        assert!(e.text().contains("run 7 is running"), "{}", e.text());
    }

    #[test]
    fn an_app_that_is_a_leg_of_ci_yml_is_told_to_rerun_ci_yml() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("apps/dyno")).unwrap();
        std::fs::write(root.path().join("apps/dyno/paddock.ci.json"), r#"{"cargo": "."}"#).unwrap();
        let e = since_app(root.path(), &no_env, "dyno", "7").err().unwrap();
        assert!(e.text().contains("dyno is a leg of ci.yml"), "{}", e.text());
        assert!(
            since_app(root.path(), &no_env, "dyno", "x")
                .err()
                .unwrap()
                .text()
                .contains("must be a run number")
        );
    }

    #[test]
    fn a_base_that_is_not_mains_newest_prints_the_stale_warning_after_its_own_line() {
        use crate::ci_runs::green::{BaseSearch, Refusal, STALE_BASE_MARK};
        let mut said = Vec::new();
        let stale = BaseSearch {
            base: None,
            refused: vec![Refusal {
                sha: "a".repeat(40),
                why: "run 7: red".into(),
            }],
        };
        say_base(&stale, &mut |l| said.push(l.to_string()));
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said[0].starts_with("landing base: no commit of main"), "{said:?}");
        assert!(
            said[1].starts_with(STALE_BASE_MARK) && said[1].contains("aaaaaaaaa: run 7: red"),
            "{said:?}"
        );
        // Positive control: main's newest commit as the base prints no warning.
        let mut said = Vec::new();
        say_base(
            &BaseSearch {
                base: None,
                refused: vec![],
            },
            &mut |l| said.push(l.to_string()),
        );
        assert_eq!(said.len(), 1, "{said:?}");
    }

    #[test]
    fn a_landing_plan_reads_the_run_list_only_when_main_is_ahead_of_its_base() {
        let root = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let ok = crate::git_env::git()
                .arg("-C")
                .arg(root.path())
                .args(args)
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "a",
        ]);
        let a = git_text(root.path(), &["rev-parse", "HEAD"]).unwrap().trim().to_string();
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "b",
        ]);
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        assert_eq!(commits_behind(root.path(), &a), 1);
        assert_eq!(commits_behind(root.path(), "HEAD"), 0, "main's newest is no stale base");
        assert_eq!(commits_behind(root.path(), "no-such-commit"), 0, "git cannot say: nothing is read");
    }

    #[test]
    fn a_landing_plan_prints_its_base_and_how_far_main_is_ahead_and_nothing_at_the_tip() {
        let root = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let ok = crate::git_env::git()
                .arg("-C")
                .arg(root.path())
                .args(args)
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "a",
        ]);
        let a = git_text(root.path(), &["rev-parse", "HEAD"]).unwrap().trim().to_string();
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "b",
        ]);
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let run = |base: &str| {
            let mut said = Vec::new();
            landing_stale_note(root.path(), base, &mut |l| said.push(l.to_string()));
            said
        };
        let said = run(&a);
        assert!(said.len() == 1 && said[0].contains("1 commit(s) of main behind"), "{said:?}");
        let said = run("HEAD");
        assert!(said.is_empty(), "{said:?}");
    }

    #[test]
    fn unreadable_runs_warn_and_plan_everything() {
        let mut http = Fake {
            pages: (0..4).map(|_| Err("HTTP 500".to_string())).collect(),
            urls: vec![],
        };
        let mut warned = String::new();
        let root = tempfile::tempdir().unwrap();
        let mut client = crate::ci_runs::client::Client::new(&mut http, "https://gitea.invalid", "decryp7/paddock", "t");
        let got = green_base_in(&mut client, root.path(), "HEAD", None, &mut |w| warned = w.to_string());
        assert!(got.is_err(), "{got:?}");
        assert!(warned.starts_with("::warning::the CI runs of main could not be read ("), "{warned}");
        assert!(warned.ends_with("this run tests everything"), "{warned}");
        assert!(warned.contains("HTTP 500"), "{warned}");
    }

    #[test]
    fn a_plan_with_nothing_to_plan_or_a_bad_command_line_is_refused_with_the_usage() {
        let root = tempfile::tempdir().unwrap();
        for args in [vec![], vec!["--files".to_string()], vec!["--ci".to_string(), "x".to_string()]] {
            let e = command(&args, Some(root.path().to_path_buf())).err().unwrap();
            assert!(
                e.text().contains("affected: ") && e.text().contains("usage: dev plan"),
                "{}",
                e.text()
            );
        }
    }

    #[test]
    fn a_workflow_that_cannot_be_read_gives_an_empty_expected_map_and_a_warning_never_a_guess() {
        let root = tempfile::tempdir().unwrap();
        let outputs = [("conformance".to_string(), "true".to_string())];
        let warned = std::cell::RefCell::new(String::new());
        let got = expected_names(root.path(), &outputs, &PlannedLegs::default(), &|w| warned.borrow_mut().push_str(w));
        assert!(got.is_empty());
        assert!(
            warned.borrow().starts_with("::warning::dev plan: ") && warned.borrow().contains("not measured"),
            "{}",
            warned.borrow()
        );
    }

    /// The planner asks the server for older file versions only in a partial clone (`filter: blob:none` sets `remote.origin.promisor`):
    /// a full clone, a developer's checkout included, never starts a request (user decision 792a).
    #[test]
    fn only_a_clone_with_a_promisor_remote_is_partial() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = crate::git_env::git().args(args).current_dir(dir.path()).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q"]);
        git(&["remote", "add", "origin", "file:///no/such/server"]);
        assert!(!is_partial_clone(dir.path()), "a plain clone");
        git(&["config", "remote.origin.promisor", "true"]);
        git(&["config", "remote.origin.partialclonefilter", "blob:none"]);
        assert!(is_partial_clone(dir.path()), "a blobless clone");
        // A full clone asks nothing, whatever base it is given and with no login in the environment.
        let full = tempfile::tempdir().unwrap();
        let init = crate::git_env::git()
            .args(["init", "-q"])
            .current_dir(full.path())
            .output()
            .unwrap();
        assert!(init.status.success());
        assert!(prefetch_old_versions(full.path(), &|_| None, "origin/main").is_ok());
    }
}
