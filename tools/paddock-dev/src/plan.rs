//! Which projects a change reaches (`./dev plan`'s core): the one planner entry [`planned`] and what its callers read of the repository
//! (the graphs, the apps, the request). The plan itself is the repository model's (`repo_model`, `plan_graph`; user decision 178,
//! 2026-11-30: one planner); the rule tables this file once held are deleted. The CI matrix, the nextest narrowing and `--ci` are in
//! `plan_ci` and `plan_cmd`.

use paddock_repo_graph::{CargoCli, FileSource, Graph, GraphError, History, cargo_graph, npm_graph};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(120);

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
/// its project (the overlap test row, the warm run).
pub(crate) fn project_of_dir(dir: &str) -> Option<String> {
    let path = format!("{dir}/x");
    if let Some(rest) = path.strip_prefix("apps/")
        && let Some((app, _)) = rest.split_once('/')
    {
        return Some(format!("app:{app}"));
    }
    let table: [(&str, &str); 9] = [
        ("crates/", "crates"),
        ("ui/", "ui"),
        ("eslint/", "eslint"),
        ("conformance/", "conformance"),
        ("tools/paddock-dev/", "paddock-dev"),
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
    /// The OS placement derived from the code of each workspace whose contract declares `hostTests` (`crates`, `tools/paddock-dev`,
    /// `apps/<app>`), see [`crate::os_placement`]; empty where the graph was built by hand (nothing is marked).
    pub host: BTreeMap<String, crate::host_tests::Derived>,
}

impl RepoGraph {
    /// The placement derived for the workspace at `root` (empty when it declares no `hostTests`).
    pub fn derived(&self, root: &str) -> crate::host_tests::Derived {
        self.host.get(root).cloned().unwrap_or_default()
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

/// The `cargo metadata` port with the cost-class charge in front of every run (ADR 0121).
struct Charged<'a>(&'a dyn paddock_repo_graph::CargoMetadata);

impl paddock_repo_graph::CargoMetadata for Charged<'_> {
    fn metadata(&self, manifest: &str) -> Result<String, GraphError> {
        crate::test_cost::charge(crate::test_cost::Class::Graph, "plan::read_graph").map_err(|reason| GraphError::Metadata {
            manifest: manifest.to_string(),
            reason,
        })?;
        self.0.metadata(manifest)
    }
}

/// Reads the graphs of the repository at `root` (tracked files only, as `git ls-files` lists them).
pub fn read_graph(root: &Path, history: &dyn History) -> Result<RepoGraph, GraphError> {
    read_graph_placing(root, history, true)
}

/// [`read_graph`] without the OS placement ([`RepoGraph::host`] stays empty): for a reader that never asks for it (the repository
/// model's own checks). Deriving it lexes every Rust source of each workspace that declares `hostTests`, about 90% of the time of
/// reading the graphs (docs/benchmarks.md, 2026-11-23), and no process starts for it.
pub fn read_graph_unplaced(root: &Path, history: &dyn History) -> Result<RepoGraph, GraphError> {
    read_graph_placing(root, history, false)
}

fn read_graph_placing(root: &Path, history: &dyn History, place: bool) -> Result<RepoGraph, GraphError> {
    let files = history.tracked_files()?;
    // The root in the spelling cargo prints its paths in (a temp folder's short name or a symlinked workspace is not).
    let resolved = paddock_env::winpath::real_verbatim(root).unwrap_or_else(|_| root.to_path_buf());
    let (root, root_text) = graph_root(&resolved, paddock_env::Os::current())?;
    let root = root.as_path();
    let disk = DiskFiles(root.to_path_buf());
    let cli = CargoCli::new(root, TIMEOUT);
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
        let mut config: Value = serde_json::from_str(&text).map_err(|e| GraphError::Read {
            path: path.clone(),
            reason: format!("not valid JSON: {e}"),
        })?;
        if let Some(map) = config.as_object_mut() {
            map.insert("dir".into(), json!(format!("apps/{app}")));
        }
        configs.insert(app.clone(), config);
    }
    // OS placement (ADR 0117 §7): derived once per workspace that declares exceptions, from one bulk read of its sources.
    let bulk = crate::os_placement::DiskBulk(root.to_path_buf());
    let mut host = BTreeMap::new();
    for (ws, contract) in crate::os_placement::workspaces(&files).into_iter().filter(|_| place) {
        let declared = match ws.strip_prefix("apps/") {
            Some(app) => configs.get(app).is_some_and(|c: &Value| c.get("hostTests").is_some()),
            None => disk
                .read_to_string(&contract)
                .is_ok_and(|t| serde_json::from_str::<Value>(&t).is_ok_and(|c| c.get("hostTests").is_some())),
        };
        if declared {
            // A placement that cannot be derived fails the graph (fail closed: never fewer host tests than the code needs).
            let placed = crate::os_placement::derive(&ws, &files, &bulk).map_err(|reason| GraphError::Read {
                path: contract.clone(),
                reason,
            })?;
            host.insert(ws.clone(), placed.derived);
        }
    }
    Ok(RepoGraph {
        cargo,
        npm: npm_graph(&files, &disk)?,
        apps,
        configs,
        metadata: recording.texts.into_inner(),
        root_text: root_text.clone(),
        host,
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
/// `root`. Every reader of a plan (the FLAKY grade, the push and member gate, overlap-tests, warm, the gate register's marks, the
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
    if !req.files.is_empty() && !req.all {
        let dirty = crate::plan_repo::dirty_paths(root)?;
        if let Some(path) = req.files.iter().find(|f| crate::plan_gitea::committed_unreadable(f, &dirty)) {
            return Err(GraphError::CommittedPath { path: path.clone() });
        }
    }
    let unreadable = |e: String| GraphError::Read {
        path: "the repository model".into(),
        reason: e,
    };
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
    Ok(crate::plan_graph::plan(&reached, &world, graph, root, &planner.lint_phases))
}

/// The graph planner's plan for each file of `files` changed alone, on a graph already read: the world is built once and the reach is
/// read per file over one reader (the gate register's marks, which ask per file and give no content: a workflow names every job).
pub fn planned_each(root: &Path, history: &dyn History, graph: &RepoGraph, files: &[String]) -> Result<Vec<Value>, GraphError> {
    let unreadable = |e: String| GraphError::Read {
        path: "the repository model".into(),
        reason: e,
    };
    let planner = crate::repo_inputs::load_planner(root).map_err(unreadable)?;
    let world = crate::repo_model::build_world(root, history, graph, None).map_err(unreadable)?;
    Ok(crate::repo_model::reach_each(&world, root, graph, files)
        .iter()
        .map(|reached| crate::plan_graph::plan(reached, &world, graph, root, &planner.lint_phases))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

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
