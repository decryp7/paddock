//! Which projects a change reaches (`./dev plan`'s core): the one planner entry [`planned`] and what its callers read of the repository
//! (the graphs, the apps, the request). The plan itself is the repository model's (`repo_model`, `plan_graph`; user decision 178,
//! 2026-11-30: one planner); the rule tables this file once held are deleted. The CI matrix, the nextest narrowing and `--ci` are in
//! `plan_ci` and `plan_cmd`.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_ci_config::jobs::WORKSPACE_JOBS;
use paddock_env::{There, there};
use paddock_repo_graph::{CargoCli, FileSource, Graph, GraphError, History, cargo_graph, npm_graph};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, OnceLock};

pub use paddock_repo_graph::model::narrow::{guard_set, guards_changed};

/// The app a workflow belongs to: `release-<app>.yml`, `<app>.yml` or `<app>-<anything>.yml` for a known app.
pub fn app_of_workflow<'a>(path: &str, apps: &'a BTreeSet<String>) -> Option<&'a str> {
    static WORKFLOW: LazyLock<Regex> = LazyLock::new(|| {
        #[allow(clippy::expect_used)]
        Regex::new(r"^\.gitea/workflows/([a-z0-9-]+)\.ya?ml$").expect("a valid pattern")
    });
    let name = WORKFLOW.captures(path)?.get(1)?.as_str();
    let name = name.strip_prefix("release-").unwrap_or(name);
    apps.iter()
        .filter(|a| name == a.as_str() || name.starts_with(&format!("{a}-")))
        .max_by_key(|a| a.len())
        .map(String::as_str)
}

/// The project that owns a folder (`crates`, `paddock-dev`, `app:<name>`, `tools`, `ui`, ...), for the callers that map a workspace to
/// its project (the warm run).
pub(crate) fn project_of_dir(dir: &str) -> Option<String> {
    let path = format!("{dir}/x");
    if let Some(rest) = path.strip_prefix("apps/")
        && let Some((app, _)) = rest.split_once('/')
    {
        return Some(format!("app:{app}"));
    }
    let below = |dir: &str| path.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/'));
    if let Some(w) = WORKSPACE_JOBS.iter().find(|w| below(w.dir)) {
        return Some(w.project.to_string());
    }
    let table: [(&str, &str); 5] = [
        ("conformance/", "conformance"),
        ("tools/", "tools"),
        ("templates/", "tools"),
        ("icons/", "icons"),
        ("ci-image/", "ci-image"),
    ];
    table
        .iter()
        .find(|(p, _)| path.starts_with(p))
        .map(|(_, project)| (*project).to_string())
}

/// The OS placement derived from the code of each workspace whose contract declares `hostTests` (`crates`, `tools/paddock-dev`,
/// `apps/<app>`), see [`crate::os_placement`]. Each is derived when it is first asked for, once per graph: it reads every source of its
/// workspace, 92% of the time of reading the graphs (docs/benchmarks.md, 2026-12-20), and a plan without a CI matrix never asks. Empty
/// where the graph was built by hand (nothing is marked).
#[derive(Default)]
pub struct Placements {
    root: PathBuf,
    files: Vec<String>,
    /// By workspace folder: the answer once it was asked for.
    of: BTreeMap<String, OnceLock<Result<crate::host_tests::Derived, String>>>,
}

impl Placements {
    /// The placement of `workspace` is `derived` (a graph built by hand).
    pub fn insert(&mut self, workspace: String, derived: crate::host_tests::Derived) {
        self.of.insert(workspace, OnceLock::from(Ok(derived)));
    }

    /// The workspaces that declare `hostTests`.
    pub fn declared(&self) -> impl Iterator<Item = &str> {
        self.of.keys().map(String::as_str)
    }

    /// How many placements were derived so far (a budget test reads it).
    pub fn derivations(&self) -> usize {
        self.of.values().filter(|cell| cell.get().is_some()).count()
    }

    fn of(&self, workspace: &str) -> Result<crate::host_tests::Derived, GraphError> {
        let Some(cell) = self.of.get(workspace) else {
            return Ok(crate::host_tests::Derived::default());
        };
        cell.get_or_init(|| {
            let bulk = crate::os_placement::DiskBulk(self.root.clone());
            crate::os_placement::derive(workspace, &self.files, &bulk).map(|p| p.derived)
        })
        .clone()
        .map_err(GraphError::Model)
    }
}

/// The graphs a plan is computed from.
#[derive(Default)]
pub struct RepoGraph {
    /// Rust crates.
    pub cargo: Graph,
    /// npm packages.
    pub npm: Graph,
    /// The apps (folders with a `paddock.ci.json`).
    pub apps: BTreeSet<String>,
    /// Each app's `paddock.ci.json` with its `dir` (`apps/<name>`): the CI contract of a matrix leg.
    pub configs: BTreeMap<String, Value>,
    /// The `cargo metadata` answers by workspace manifest, recorded while reading `cargo` (the repository model replays them: one
    /// `cargo metadata` per workspace per run, ADR 0117 §9). Empty where the graph was built by hand.
    pub metadata: BTreeMap<String, String>,
    /// The repository root in the spelling cargo prints its paths in.
    pub root_text: String,
    /// The OS placement of each workspace whose contract declares `hostTests`, derived when it is first asked for ([`Placements`]).
    pub host: Placements,
    /// What was read from each blob so far: a later plan on this graph reads only what it has not seen.
    pub memo: std::sync::Arc<crate::repo_model::memo::Memo>,
}

impl RepoGraph {
    /// The placement derived for the workspace at `root` (empty when it declares no `hostTests`).
    ///
    /// # Errors
    ///
    /// When it cannot be derived: the caller fails, it never takes fewer host tests than the code needs.
    pub fn derived(&self, root: &str) -> Result<crate::host_tests::Derived, GraphError> {
        self.host.of(root)
    }

    /// An app's `paddock.ci.json` (JSON null when it has none).
    pub fn config(&self, app: &str) -> &Value {
        static NONE: Value = Value::Null;
        self.configs.get(app).unwrap_or(&NONE)
    }
}

/// The reason every plan gives conformance (it is in every plan, user decision 2026-11-12), so the `conformance` flag alone does not
/// say whether the change reaches it: [`reaches_conformance`] does.
pub const CONFORMANCE_ALWAYS: &str = "conformance always runs";

/// Whether the change reaches the conformance project for a reason of its own (its files, a declared input, a check's input), not
/// only because conformance is in every plan. Needs a plan made with `explain` (its `why`); without one it answers true (fail closed).
pub fn reaches_conformance(plan: &Value) -> bool {
    match plan.get("why") {
        Some(why) => why["conformance"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x != CONFORMANCE_ALWAYS)),
        None => true,
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The repository reader (adapters over the working tree and git).

/// Files of the working tree under `root`.
pub struct DiskFiles(pub PathBuf);

impl FileSource for DiskFiles {
    fn read_to_string(&self, path: &str) -> Result<String, GraphError> {
        std::fs::read_to_string(self.0.join(path)).map_err(|e| GraphError::Read {
            path: path.to_string(),
            reason: e.to_string(),
        })
    }
}

/// The apps among the tracked files: `apps/<name>/paddock.ci.json`.
pub fn apps_of(files: &[String]) -> BTreeSet<String> {
    files
        .iter()
        .filter_map(|f| f.strip_prefix("apps/")?.strip_suffix("/paddock.ci.json"))
        .filter(|name| !name.contains('/'))
        .map(str::to_string)
        .collect()
}

/// The resolved root as cargo is given it and as its output is read: plain, `/` separators; a root that has no such spelling
/// (a volume without a drive letter, a path over 259 units) is refused with the next step, never passed on with its prefix.
fn graph_root(resolved: &Path, os: paddock_env::Os) -> Result<(PathBuf, String), GraphError> {
    let text = paddock_env::winpath::for_tools(resolved, os).map_err(|e| GraphError::Read {
        path: resolved.display().to_string(),
        reason: e.to_string(),
    })?;
    Ok((PathBuf::from(&text), text))
}

/// The `cargo metadata` port with the cost-class charge in front of the runs, one for each (ADR 0121).
struct Charged<'a>(&'a dyn paddock_repo_graph::CargoMetadata);

impl paddock_repo_graph::CargoMetadata for Charged<'_> {
    fn metadata(&self, manifests: &[String]) -> Vec<Result<String, GraphError>> {
        let charge = |_: &String| crate::test_cost::charge(crate::test_cost::Class::Graph, "plan::read_graph");
        match manifests.iter().try_for_each(charge) {
            Ok(()) => self.0.metadata(manifests),
            Err(reason) => {
                let refused = |manifest: &String| GraphError::Metadata {
                    manifest: manifest.clone(),
                    reason: reason.clone(),
                };
                manifests.iter().map(|m| Err(refused(m))).collect()
            }
        }
    }
}

/// Reads the graphs of the repository at `root` (tracked files only, as `git ls-files` lists them).
pub fn read_graph(root: &Path, history: &dyn History) -> Result<RepoGraph, GraphError> {
    let files = history.tracked_files()?;
    // The root in the spelling cargo prints its paths in (a temp folder's short name or a symlinked workspace is not).
    let resolved = paddock_env::winpath::real_verbatim(root).unwrap_or_else(|_| root.to_path_buf());
    let (root, root_text) = graph_root(&resolved, paddock_env::Os::current())?;
    let root = root.as_path();
    let disk = DiskFiles(root.to_path_buf());
    let cli = CargoCli::new(root);
    // ADR 0121: each `cargo metadata` run is charged to the test's `graph` cost class, at the run itself (a fixture with no workspace
    // starts none and is charged nothing).
    let charged = Charged(&cli);
    let recording = paddock_repo_graph::Recording::new(&charged);
    let cargo = cargo_graph(&files, &disk, &recording, &root_text)?;
    let apps = apps_of(&files);
    let mut configs = BTreeMap::new();
    for app in &apps {
        let path = format!("apps/{app}/paddock.ci.json");
        let text = disk.read_to_string(&path)?;
        let mut config = crate::ci_run::contract::parse_text(&text).map_err(|reason| GraphError::Read {
            path: path.clone(),
            reason,
        })?;
        if let Some(map) = config.as_object_mut() {
            map.insert("dir".into(), json!(format!("apps/{app}")));
        }
        configs.insert(app.clone(), config);
    }
    // OS placement (ADR 0117 §7): which workspaces declare exceptions; each is derived when it is first asked for.
    let mut host = Placements {
        root: root.to_path_buf(),
        ..Placements::default()
    };
    for (ws, contract) in crate::os_placement::workspaces(&files) {
        let declared = match ws.strip_prefix("apps/") {
            Some(app) => configs.get(app).is_some_and(|c: &Value| c.get("hostTests").is_some()),
            None => {
                let unread = |reason: String| GraphError::Read {
                    path: contract.clone(),
                    reason,
                };
                match there(std::fs::read_to_string(root.join(&contract))) {
                    There::Yes(text) => crate::ci_run::contract::parse_text(&text)
                        .map_err(unread)?
                        .get("hostTests")
                        .is_some(),
                    There::No => false,
                    There::NotKnown(why) => return Err(unread(why.to_string())),
                }
            }
        };
        if declared {
            host.of.insert(ws, OnceLock::new());
        }
    }
    let npm = npm_graph(&files, &disk)?;
    host.files = files;
    Ok(RepoGraph {
        cargo,
        npm,
        apps,
        configs,
        metadata: recording.texts.into_inner(),
        root_text: root_text.clone(),
        host,
        memo: std::sync::Arc::default(),
    })
}

/// What a plan is asked for.
pub struct Request {
    /// Explicit changed files.
    pub files: Vec<String>,
    /// Everything.
    pub all: bool,
    /// Reasons.
    pub explain: bool,
    /// The repository root, or found from the current folder.
    pub root: Option<PathBuf>,
    /// The base revision.
    pub base: Option<String>,
    /// The head revision.
    pub head: String,
}

/// THE planner entry (user decision 178, 2026-11-30: one planner): the graph planner's plan for a request against the repository at
/// `root`. Every reader of a plan (the FLAKY grade, the push gate, warm, the gate register's marks, the
/// command line) takes its answer from here.
pub fn planned(root: &Path, history: &dyn History, req: &Request) -> Result<Value, GraphError> {
    planned_with_graph(root, history, req).map(|(_, plan)| plan)
}

/// [`planned`] with the graph it was computed from (the CI matrix reads the apps' contracts from the graph).
pub fn planned_with_graph(root: &Path, history: &dyn History, req: &Request) -> Result<(RepoGraph, Value), GraphError> {
    let graph = read_graph(root, history)?;
    let plan = planned_on_graph(root, history, req, &graph)?;
    Ok((graph, plan))
}

/// [`planned`] on a graph already read from `root` (reading it runs `cargo metadata` over every workspace); one reading serves many
/// requests. Files mode refuses a committed workflow, action or traced script (the model's reach of it is read from a commit range).
pub fn planned_on_graph(root: &Path, history: &dyn History, req: &Request, graph: &RepoGraph) -> Result<Value, GraphError> {
    let req = &crate::repo_model::pinned(root, req);
    if !req.files.is_empty() && !req.all {
        let dirty = crate::plan_repo::dirty_paths(root)?;
        if let Some(path) = req.files.iter().find(|f| crate::plan_gitea::committed_unreadable(f, &dirty)) {
            return Err(GraphError::CommittedPath { path: path.clone() });
        }
    }
    let unreadable = GraphError::Model;
    let planner = crate::repo_inputs::load_planner(root).map_err(unreadable)?;
    // The changed files first, so that a base git cannot read keeps its own error (`GraphError::History`).
    let changed = if req.all {
        Vec::new()
    } else if let Some(base) = &req.base {
        history.changed_files(base, &req.head)?
    } else {
        req.files.clone()
    };
    let (world, reached) = crate::repo_model::world_reach(root, history, req, graph, &changed).map_err(unreadable)?;
    let mut plan = crate::plan_graph::plan(&reached, &world, graph, root, &planner.lint_phases);
    // The text audits (crate::text_audits): app tests that read outside files as text.
    crate::text_audits::annotate(&mut plan, graph, &changed).map_err(unreadable)?;
    Ok(plan)
}

/// The graph planner's plan for each file of `files` changed alone, on a graph already read: the world is built once and the reach is
/// read per file over one reader (the gate register's marks, which ask per file and give no content: a workflow names every job).
pub fn planned_each(root: &Path, history: &dyn History, graph: &RepoGraph, files: &[String]) -> Result<Vec<Value>, GraphError> {
    let unreadable = GraphError::Model;
    let planner = crate::repo_inputs::load_planner(root).map_err(unreadable)?;
    let world = crate::repo_model::build_world_in_part(root, history, graph, None).map_err(unreadable)?;
    Ok(crate::repo_model::reach_each(&world, root, graph, files)
        .iter()
        .map(|reached| crate::plan_graph::plan(reached, &world, graph, root, &planner.lint_phases))
        .collect())
}

// ---------------------------------------------------------------------------------------------------------------------
// The one reader of the Cargo workspaces a plan reaches.

/// What a plan reaches of one Cargo workspace: every package, or the named ones. An enum so that "all" and "none" cannot be confused
/// (the graph planner's empty `packages` list was read as "no workspace" twice, ER-21).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Members {
    /// Every package of the workspace: nothing narrows it.
    All,
    /// These packages. Empty only for a graded `all` plan whose changed code reaches none of this workspace (nothing to test).
    Named(BTreeSet<String>),
}

impl Members {
    /// The names, or `None` for every package.
    pub fn names(&self) -> Option<&BTreeSet<String>> {
        match self {
            Members::All => None,
            Members::Named(n) => Some(n),
        }
    }

    /// Nothing at all (a named list with no name).
    pub fn is_none(&self) -> bool {
        matches!(self, Members::Named(n) if n.is_empty())
    }
}

/// The Cargo workspaces a plan reaches ([`reached_workspaces`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReachedWorkspaces {
    /// Whether the plan carries a per-workspace package list at all; one without says nothing of the reach (not measured, ER-33).
    pub listed: bool,
    /// The plan reaches everything for a reason that can alter a test: every workspace is reached in full, named or not.
    pub everything: bool,
    named: BTreeMap<String, Members>,
}

impl ReachedWorkspaces {
    /// The workspaces the plan names, in order.
    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.named.keys()
    }

    /// What the plan reaches of `workspace`; `None`: nothing.
    pub fn members(&self, workspace: &str) -> Option<Members> {
        match self.named.get(workspace) {
            Some(m) => Some(m.clone()),
            None if self.everything => Some(Members::All),
            None => None,
        }
    }

    /// The package names the plan reaches in `workspace`; `None` for every package or no reach (nothing narrows it).
    pub fn narrowed_names(&self, workspace: &str) -> Option<BTreeSet<String>> {
        self.members(workspace).and_then(|m| m.names().cloned())
    }
}

/// The projects `plan` reaches in full (their flag is set and no narrowed record is in `graph`) that hold a Cargo workspace while the
/// plan names no workspace at all: a plan that says so is broken (the planner names each such project's workspaces, an empty list for
/// "in full"), and a gate that read it as "no workspace" would skip every check (ER-33). Empty for a sound plan.
pub fn whole_reach_without_workspace(plan: &Value) -> Vec<String> {
    if reached_workspaces(plan).names().next().is_some() {
        return Vec::new();
    }
    let whole = |id: &str| plan["graph"].get(id).is_none();
    let mut out: Vec<String> = WORKSPACE_JOBS
        .iter()
        .filter(|w| plan[w.key()].as_bool().unwrap_or(false))
        .map(|w| w.project)
        .filter(|id| whole(id))
        .map(str::to_string)
        .collect();
    out.extend(
        string_set(&plan["apps"])
            .into_iter()
            .map(|a| format!("app:{a}"))
            .filter(|id| whole(id)),
    );
    out
}

fn string_set(v: &Value) -> BTreeSet<String> {
    v.as_array()
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

/// The `packages` of an older recording, read as written (a replay of a plan the graph planner did not make).
pub fn recorded_packages(plan: &Value) -> Option<BTreeMap<String, BTreeSet<String>>> {
    plan["packages"]
        .as_object()
        .map(|o| o.iter().map(|(ws, l)| (ws.clone(), string_set(l))).collect())
}

/// Records that `plan` reaches workspace `ws` in full: an empty package list, which [`reached_workspaces`] reads as every package of it. The
/// one writer of the plan's package lists outside the planner's own build (the landing run's whole-tree class, `plan_whole_tree`).
pub fn reach_workspace_in_full(plan: &mut Value, ws: &str) {
    plan["packages"][ws] = serde_json::json!([]);
}

/// The Cargo workspaces `plan` reaches and the packages of each: the one reader of the plan's package lists (ER-21, twice: readers took
/// the graph's `"packages": {}` for a change to a crate's test files only to mean "no workspace", first in the push gate's format and
/// Clippy rows, then in a row for tests; `no_source_file_reads_the_plans_packages_outside_the_accessor` keeps every other reader
/// off the field). It reads the plan alone, never the changed files:
/// - a plan that reaches everything reaches each workspace in full, unless every project it names is graded (`packageGraded`): then
///   the `gradePackages` of each workspace, the dependents of the changed crates' code;
/// - otherwise the `packages` of each workspace together with the packages of the test targets the change reaches
///   (`graph.<project>.targetPackages`: a test-only change names no package of its own); a workspace named with none is reached in full.
pub fn reached_workspaces(plan: &Value) -> ReachedWorkspaces {
    let recorded = recorded_packages(plan);
    let mut out = ReachedWorkspaces {
        listed: recorded.is_some(),
        ..Default::default()
    };
    let recorded = recorded.unwrap_or_default();
    let all = plan["all"].as_bool().unwrap_or(false);
    let graded: BTreeSet<String> = string_set(&plan["packageGraded"]);
    let graded_everywhere = !recorded.is_empty() && recorded.keys().all(|ws| project_of_dir(ws).is_some_and(|p| graded.contains(&p)));
    if all && graded_everywhere {
        let grade = plan["gradePackages"].as_object();
        let by = |ws: &str| grade.and_then(|g| g.get(ws)).map(string_set).unwrap_or_default();
        for ws in recorded.keys().chain(grade.into_iter().flat_map(|g| g.keys())) {
            out.named.insert(ws.clone(), Members::Named(by(ws)));
        }
    } else if all {
        out.everything = true;
        out.named = recorded.into_keys().map(|ws| (ws, Members::All)).collect();
    } else {
        for (ws, names) in recorded {
            out.named
                .insert(ws, if names.is_empty() { Members::All } else { Members::Named(names) });
        }
        let records = plan["graph"].as_object().into_iter().flatten();
        for (ws, names) in records.filter_map(|(_, d)| d["targetPackages"].as_object()).flatten() {
            if let Members::Named(set) = out.named.entry(ws.clone()).or_insert_with(|| Members::Named(BTreeSet::new())) {
                set.extend(string_set(names));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(names: &[&str]) -> Members {
        Members::Named(names.iter().map(|n| n.to_string()).collect())
    }

    /// A change to a crate's test files only: `packages` is empty, the reached test target's package is in the graph record.
    #[test]
    fn a_test_only_change_reaches_the_package_of_its_test_target() {
        let plan =
            json!({"all": false, "crates": true, "packages": {}, "graph": {"crates": {"targetPackages": {"crates": ["paddock-a"]}}}});
        let r = reached_workspaces(&plan);
        assert_eq!(r.members("crates"), Some(named(&["paddock-a"])));
        assert_eq!((r.listed, r.everything), (true, false));
        // Positive control: the same plan without the record reaches no workspace (the instance the accessor exists for).
        assert_eq!(reached_workspaces(&json!({"all": false, "packages": {}})).members("crates"), None);
    }

    /// A code change names its packages; a test target of the same workspace adds its own.
    #[test]
    fn a_code_change_reaches_its_packages_and_the_test_targets_add_theirs() {
        let plan = json!({"all": false, "packages": {"crates": ["paddock-a"]},
                          "graph": {"crates": {"targetPackages": {"crates": ["paddock-b"]}}}});
        assert_eq!(
            reached_workspaces(&plan).members("crates"),
            Some(named(&["paddock-a", "paddock-b"]))
        );
        // A workspace named with no package is reached in full, never as "none".
        let whole = reached_workspaces(&json!({"all": false, "packages": {"crates": []}}));
        assert_eq!(whole.members("crates"), Some(Members::All));
    }

    /// A whole plan reaches every workspace in full; a graded one reaches the dependents of the changed code only.
    #[test]
    fn a_whole_plan_reaches_everything_and_a_graded_one_the_grade_packages() {
        let all = reached_workspaces(&json!({"all": true, "packages": {"crates": ["paddock-a"]}}));
        assert_eq!(
            (all.everything, all.members("crates"), all.members("apps/x")),
            (true, Some(Members::All), Some(Members::All))
        );
        let graded = reached_workspaces(&json!({"all": true, "packages": {"crates": ["paddock-a", "paddock-b"]},
                                                "packageGraded": ["crates"], "gradePackages": {"crates": ["paddock-a"]}}));
        assert_eq!((graded.everything, graded.members("crates")), (false, Some(named(&["paddock-a"]))));
        let none = reached_workspaces(
            &json!({"all": true, "packages": {"crates": ["paddock-a"]}, "packageGraded": ["crates"], "gradePackages": {}}),
        );
        assert!(none.members("crates").is_some_and(|m| m.is_none()), "named, with nothing to test");
    }

    /// An untouched workspace is not reached, and a plan without a package list says it is not listed (not measured, ER-33).
    #[test]
    fn an_untouched_workspace_is_not_reached_and_a_plan_without_a_list_is_not_listed() {
        let r = reached_workspaces(&json!({"all": false, "packages": {"crates": ["paddock-a"]}}));
        assert_eq!((r.members("apps/x"), r.narrowed_names("apps/x")), (None, None));
        assert_eq!(r.narrowed_names("crates"), Some(["paddock-a".to_string()].into()));
        assert!(!reached_workspaces(&json!({})).listed);
    }

    /// The lines of `text` that read a plan's package list directly (`plan["packages"]`, `plan.get("packages")`, `plan_json[..]`), with
    /// their 1-based numbers: only [`reached_workspaces`] and [`recorded_packages`] may (ER-21, twice). A plan being built (`out[..]`)
    /// and another file's `packages` (cargo metadata, a lockfile) are not plans and are not named.
    ///
    /// Blind spot (recorded here, where the audit is defined): the receiver is found by its name, so a read through an alias
    /// (`let p = &plan; p["packages"]`) is not seen. Closing it needs data flow, which `syn` (a dependency here) does not give; a
    /// reader that renames the plan to hide the read is a review finding, and the accessor's own tests pin what the field means.
    fn plan_packages_reads(text: &str) -> Vec<usize> {
        let re = Regex::new(r#"\bplan\w*(\[|\.get\()\s*"packages""#).unwrap();
        text.lines()
            .enumerate()
            .filter(|(_, l)| !l.trim_start().starts_with("//") && re.is_match(l))
            .map(|(i, _)| i + 1)
            .collect()
    }

    /// Positive control (ER-33): the scan sees each form of the read and ignores a comment, a build and a metadata read.
    #[test]
    fn the_scan_finds_a_direct_read_of_the_plans_packages_and_nothing_else() {
        let sample = concat!(
            "let a = plan[\"packages\"][ws].as_array();\n",
            "let b = &plan.get(\"packages\");\n",
            "let c = plan_json[\"packages\"];\n",
            "// plan[\"packages\"]\n",
            "out[\"packages\"] = json!({});\n",
            "let d = meta[\"packages\"].as_array();\n",
            "let e = lock[\"packages\"][&place];\n",
        );
        assert_eq!(plan_packages_reads(sample), [1, 2, 3]);
    }

    /// Every source file but this one reads the plan's package lists through [`reached_workspaces`]: the class is a reader that takes an
    /// empty list for "no Cargo workspace" (the push gate's rows, then another one).
    #[test]
    fn no_source_file_reads_the_plans_packages_outside_the_accessor() {
        fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if paddock_testkit::path::is_dir(&p) {
                    rust_files(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        assert!(files.len() > 50, "the scan read {} files: wrong folder?", files.len());
        let mut bad = Vec::new();
        for f in files.iter().filter(|f| !f.ends_with("plan.rs")) {
            for n in plan_packages_reads(&std::fs::read_to_string(f).unwrap()) {
                bad.push(format!("{}:{n}", f.strip_prefix(&src).unwrap().display()));
            }
        }
        assert!(
            bad.is_empty(),
            "read the plan's packages with `plan::reached_workspaces`, never `plan[\"packages\"]`: {bad:?}"
        );
    }

    #[test]
    fn a_graph_root_over_the_limit_is_refused_and_a_short_verbatim_one_is_plain() {
        let long = format!(r"\\?\C:\{}", vec!["a".repeat(50); 6].join(r"\"));
        let e = graph_root(Path::new(&long), paddock_env::Os::Windows).unwrap_err().to_string();
        assert!(e.contains("longer than Windows") && e.contains("shorter path"), "{e}");
        let (path, text) = graph_root(Path::new(r"\\?\C:\w\repo"), paddock_env::Os::Windows).unwrap();
        assert_eq!((path, text.as_str()), (PathBuf::from("C:/w/repo"), "C:/w/repo"));
        let (_, unix) = graph_root(Path::new("/w/repo"), paddock_env::Os::Linux).unwrap();
        assert_eq!(unix, "/w/repo");
    }
    #[test]
    fn apps_are_the_folders_with_a_ci_contract() {
        let files: Vec<String> = [
            "apps/a/paddock.ci.json",
            "apps/a/b/paddock.ci.json",
            "apps/c/README.md",
            "apps/d/paddock.ci.json",
        ]
        .map(String::from)
        .into();
        assert_eq!(apps_of(&files), BTreeSet::from(["a".to_string(), "d".to_string()]));
    }

    /// A repository with one empty commit: the `.gitea` readers need a real one.
    fn repo(d: &Path) {
        for args in [
            ["init", "-q"].as_slice(),
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "x",
            ],
        ] {
            assert!(crate::git::git_text(d, args).is_some());
        }
    }

    /// A history of tracked files only (none of them need exist on disk).
    struct Tracked(Vec<String>);

    impl History for Tracked {
        fn tracked_files(&self) -> Result<Vec<String>, GraphError> {
            Ok(self.0.clone())
        }
        fn changed_files(&self, _: &str, _: &str) -> Result<Vec<String>, GraphError> {
            Ok(vec![])
        }
        fn file_at(&self, _: &str, _: &str) -> Result<Option<String>, GraphError> {
            Ok(None)
        }
        fn log(&self, _: &str, _: usize) -> Result<Vec<paddock_repo_graph::Commit>, GraphError> {
            Ok(vec![])
        }
    }

    fn request(base: Option<&str>) -> Request {
        Request {
            files: vec!["x".into()],
            all: false,
            explain: false,
            root: None,
            base: base.map(String::from),
            head: "HEAD".into(),
        }
    }

    #[test]
    fn a_tracked_file_missing_on_disk_is_a_typed_read_error_naming_the_file() {
        let d = tempfile::tempdir().unwrap();
        repo(d.path());
        let err = planned(d.path(), &Tracked(vec!["ui/package.json".into()]), &request(None))
            .err()
            .unwrap();
        assert!(matches!(err, GraphError::Read { .. }) && err.to_string().contains("ui/package.json"));
    }

    /// The contract was read: the line that nobody can follow stands in the code, and the last word is not about the contract.
    #[test]
    fn a_placement_that_cannot_be_derived_names_the_code_and_not_the_contract() {
        let d = tempfile::tempdir().unwrap();
        let files = [
            ("w/Cargo.toml", "[workspace]\n[package]\nname = \"w\"\n"),
            ("w/src/lib.rs", "macro_rules! m { () => { #[path = \"b.rs\"] mod a; } }\nm!();\n"),
            ("w/src/b.rs", "#[cfg(windows)]\nfn b() {}\n"),
        ];
        for (at, text) in files {
            let at = d.path().join(at);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        }
        let host = Placements {
            root: d.path().to_path_buf(),
            files: files.iter().map(|(at, _)| at.to_string()).collect(),
            of: BTreeMap::from([("w".into(), OnceLock::new())]),
        };
        let said = host.of("w").unwrap_err().to_string();
        assert!(
            said.contains("w/src/lib.rs") && said.contains("by a `mod` line of its own"),
            "{said}"
        );
        assert!(!said.contains("paddock.ci.json") && !said.contains("tracked"), "{said}");
    }

    #[test]
    fn the_planner_refuses_a_contract_that_holds_a_key_twice_with_its_path_and_both_lines() {
        // Dyno's contract as it was on main until 2026-12-20, for an app and for a project of the root.
        let old = include_str!("../../../conformance/test/fixtures/contract-key-twice.json");
        for contract in ["apps/dyno/paddock.ci.json", "crates/paddock.ci.json"] {
            let d = tempfile::tempdir().unwrap();
            let at = d.path().join(contract);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, old).unwrap();
            match read_graph(d.path(), &Tracked(vec![contract.into()])).err() {
                Some(GraphError::Read { path, reason }) => assert!(
                    path == contract && reason.starts_with("line 40: ") && reason.contains("already on line 22"),
                    "{path}: {reason}"
                ),
                other => panic!("{contract}: {other:?}"),
            }
        }
    }

    /// Only a contract that is missing says that the project places no test on a system of its own.
    #[test]
    fn a_contract_of_the_root_that_cannot_be_read_stops_the_plan() {
        let contract = "crates/paddock.ci.json";
        let read = |make: &dyn Fn(&Path)| {
            let d = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(d.path().join("crates")).unwrap();
            make(&d.path().join(contract));
            read_graph(d.path(), &Tracked(vec![contract.into()])).err()
        };
        for make in [&(|p: &Path| std::fs::create_dir(p).unwrap()) as &dyn Fn(&Path), &|p| {
            std::fs::write(p, [0xff, 0xfe]).unwrap()
        }] {
            match read(make) {
                Some(GraphError::Read { path, .. }) => assert_eq!(path, contract),
                other => panic!("{other:?}"),
            }
        }
        assert!(read(&|_| {}).is_none(), "control: a missing one is no exception");
    }

    /// A repository whose HEAD commits `.gitea/workflows/ci.yml`.
    fn repo_with_workflow(d: &Path) {
        repo(d);
        std::fs::create_dir_all(d.join(".gitea/workflows")).unwrap();
        std::fs::write(
            d.join(".gitea/workflows/ci.yml"),
            "jobs: {}
",
        )
        .unwrap();
        for args in [
            ["add", "."].as_slice(),
            &["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "-m", "w"],
        ] {
            assert!(crate::git::git_text(d, args).is_some());
        }
    }

    #[test]
    fn files_mode_refuses_a_committed_workflow_it_cannot_read() {
        let d = tempfile::tempdir().unwrap();
        repo_with_workflow(d.path());
        let req = |f: &str| Request {
            files: vec![f.into()],
            ..request(None)
        };
        let history = Tracked(vec![]);
        let err = planned(d.path(), &history, &req(".gitea/workflows/ci.yml")).expect_err("a committed workflow is refused");
        assert!(
            matches!(&err, GraphError::CommittedPath { path } if path == ".gitea/workflows/ci.yml"),
            "{err:?}"
        );
        assert!(err.to_string().contains("plan it with a base"), "{err}");
    }
}
