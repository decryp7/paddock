//! The repository model in the planner (ADR 0117 WP-1): the facts the model needs, read from the tree the planner already read
//! ([`crate::plan::RepoGraph`]) and the inputs file ([`crate::repo_inputs::load`], the one accessor); the file texts through one
//! batched git reader ([`GitBulk`], `git cat-file --batch-command`, one process for every read). The model decides every plan (user
//! decision 178, 2026-11-30: one planner; the rule tables and their `--compare` and `--replay` comparison are deleted).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::log_text::or_warn;
use crate::plan::{RepoGraph, Request};
use paddock_repo_graph::History;
use paddock_repo_graph::model::extract::{BulkRead, ExtractError, Read};
use paddock_repo_graph::model::inputs::Inputs;
use paddock_repo_graph::model::{Detected, Facts, Reached, reach_graded};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// Every project id with its folder: the declared projects (`[[project]]` in `docs/repo-graph.toml`) and each app (`app:<name>` =
/// `<apps folder>/<name>`).
pub fn projects(inputs: &Inputs, graph: &RepoGraph) -> Vec<(String, String)> {
    inputs
        .projects
        .iter()
        .map(|p| (p.id.clone(), p.folder.clone()))
        .chain(graph.apps.iter().map(|a| (format!("app:{a}"), format!("{}{a}", inputs.paths.apps))))
        .collect()
}

/// A git command with the planner's policy (stable output, no hooks, a scrubbed environment).
fn git(root: &Path) -> std::process::Command {
    let mut cmd = crate::git_env::git();
    cmd.arg("-C")
        .arg(root)
        .args(["-c", "core.quotePath=false", "-c", "core.fsmonitor=false"]);
    let parent: Vec<String> = std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()).collect();
    crate::child_env::scrub(&mut cmd, &parent);
    cmd
}

/// What a read of raw bytes gave: the bytes, `None` for a file that is not there, or why it could not be read.
pub type RawRead = Result<Option<Vec<u8>>, String>;

/// The one bulk reader of file texts at a revision (or the working tree), over one `git cat-file --batch-command` process
/// (in process through gix where it can): no process per file (ER-20). Every method keeps absent and failed apart.
pub struct GitBulk {
    reader: RefCell<paddock_git::Reader>,
    rev: Option<String>,
    root: PathBuf,
    /// The tree of each revision asked for, resolved once ([`GitBulk::tree_of`]).
    trees: RefCell<BTreeMap<String, String>>,
    /// The blob of each file of a listed revision ([`GitBulk::tracked_at`]).
    blobs: RefCell<BTreeMap<String, HashMap<String, String>>>,
    /// The files whose text reads as empty ([`GitBulk::reading_as_empty`]).
    empty: BTreeSet<String>,
    /// The files whose bytes were read and are no text.
    no_text: RefCell<BTreeSet<String>>,
}

impl GitBulk {
    /// A reader of `rev`'s blobs, or of the working tree when `rev` is `None`.
    pub fn new(root: &Path, rev: Option<&str>) -> GitBulk {
        let r = root.to_path_buf();
        GitBulk {
            reader: RefCell::new(paddock_git::Reader::open(root, move || git(&r))),
            rev: rev.map(str::to_string),
            root: root.to_path_buf(),
            trees: RefCell::default(),
            blobs: RefCell::default(),
            empty: BTreeSet::new(),
            no_text: RefCell::default(),
        }
    }

    /// The same reader with every read through `git cat-file --batch-command` (no in-process gix): the spawn-budget test's
    /// worst case.
    pub fn through_git(root: &Path, rev: Option<&str>) -> GitBulk {
        let r = root.to_path_buf();
        GitBulk {
            reader: RefCell::new(paddock_git::Reader::new(move || git(&r))),
            rev: rev.map(str::to_string),
            root: root.to_path_buf(),
            trees: RefCell::default(),
            blobs: RefCell::default(),
            empty: BTreeSet::new(),
            no_text: RefCell::default(),
        }
    }

    /// The same reader, to which the text of `files` is empty: a model of the tree without what stands in them. They stay in the tree, so
    /// what other files say of them still resolves. [`GitBulk::bytes_at`] still gives their bytes.
    #[must_use]
    pub fn reading_as_empty(mut self, files: &BTreeSet<String>) -> GitBulk {
        self.empty = files.clone();
        self
    }

    /// The files that were read so far and are no text. One whose reading failed is not among them.
    pub fn no_text(&self) -> BTreeSet<String> {
        self.no_text.borrow().clone()
    }

    /// How many requests git answered, each a wait on its pipe (a budget test reads it).
    pub fn round_trips(&self) -> usize {
        self.reader.borrow().round_trips()
    }

    /// How many git processes it started (the spawn budget test reads it).
    pub fn starts(&self) -> usize {
        self.reader.borrow().starts()
    }

    /// The tracked files of `rev`, sorted, through the same reader (no `git ls-tree` of its own).
    pub fn tracked_at(&self, rev: &str) -> Result<Vec<String>, String> {
        let tree = self.tree_of(rev)?;
        match self.reader.borrow_mut().walk(&tree) {
            Ok(Some(entries)) => {
                let files = entries.iter().map(|e| e.path.clone()).collect();
                let blobs = entries.into_iter().map(|e| (e.path, e.oid)).collect();
                self.blobs.borrow_mut().insert(rev.to_string(), blobs);
                Ok(files)
            }
            Ok(None) => Err(format!("revision {rev} has no tree")),
            Err(e) => Err(format!("the files of {rev} cannot be listed: {e}")),
        }
    }

    /// The object id of `rev`'s tree, resolved once per revision. Every read then names the tree by its id, which is answered in
    /// process (gix): a ref name is git's to resolve, and one `cat-file` round trip per file cost a plan 3,964 of them
    /// (docs/benchmarks.md, 2026-12-20). Only an object gix does not have still goes through git: a blob a blob-less clone left out.
    ///
    /// Fails unless `rev` names a commit with a tree: `cat-file` answers "missing" for `<rev>:<path>` of a revision it does not
    /// know, which would read as an absent file.
    fn tree_of(&self, rev: &str) -> Result<String, String> {
        if let Some(tree) = self.trees.borrow().get(rev) {
            return Ok(tree.clone());
        }
        match self.reader.borrow_mut().info(&format!("{rev}^{{tree}}")) {
            Ok(Some(i)) => {
                self.trees.borrow_mut().insert(rev.to_string(), i.oid.clone());
                Ok(i.oid)
            }
            Ok(None) => Err(format!("revision {rev} is not in the repository")),
            Err(e) => Err(format!("revision {rev} cannot be checked: {e}")),
        }
    }

    /// The full id of the commit `rev` names; `None` when git knows no such commit.
    fn commit_of(&self, rev: &str) -> Result<Option<String>, String> {
        let spec = format!("{rev}^{{commit}}");
        let found = self.reader.borrow_mut().info(&spec).map_err(|e| e.to_string())?;
        Ok(found.map(|i| i.oid))
    }

    /// The bytes of each `(rev, path)`, in order, through the one process.
    pub fn bytes_all(&self, items: &[(String, String)]) -> Vec<RawRead> {
        let revs: BTreeSet<&str> = items.iter().map(|(r, _)| r.as_str()).collect();
        let trees: BTreeMap<&str, Result<String, String>> = revs.into_iter().map(|r| (r, self.tree_of(r))).collect();
        // Items of a revision git does not know fail; the others are read in the one call, in order.
        let tree = |r: &str| trees.get(r).and_then(|t| t.as_deref().ok());
        let good: Vec<&(String, String)> = items.iter().filter(|(r, _)| tree(r).is_some()).collect();
        let refs: Vec<(&str, &str)> = good.iter().filter_map(|(r, p)| Some((tree(r)?, p.as_str()))).collect();
        let mut read = self
            .reader
            .borrow_mut()
            .files_at(&refs)
            .into_iter()
            .zip(good)
            .map(|(r, (rev, path))| r.map_err(|e| format!("{path} at {rev} cannot be read: {e}")));
        items
            .iter()
            .map(|(r, _)| match trees.get(r.as_str()) {
                Some(Err(e)) => Err(e.clone()),
                _ => read.next().unwrap_or(Ok(None)),
            })
            .collect()
    }

    /// One file's bytes at `rev` through the same reader.
    pub fn bytes_at(&self, rev: &str, path: &str) -> RawRead {
        self.bytes_all(&[(rev.to_string(), path.to_string())]).remove(0)
    }

    /// One working-tree file's bytes: a file that is not there is `Ok(None)`, any other error is the reason.
    pub fn working_bytes(&self, path: &str) -> RawRead {
        match std::fs::read(self.root.join(path)) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{path} cannot be read: {e}")),
        }
    }
}

/// UTF-8 text from raw bytes: not UTF-8 is an error, never "absent".
pub fn text_of(path: &str, r: RawRead) -> Read {
    match r {
        Ok(Some(b)) => String::from_utf8(b).map(Some).map_err(|_| format!("{path} is not UTF-8 text")),
        Ok(None) => Ok(None),
        Err(e) => Err(e),
    }
}

impl BulkRead for GitBulk {
    fn read_all(&self, paths: &[String]) -> Vec<Read> {
        let raw: Vec<RawRead> = match &self.rev {
            None => paths.iter().map(|p| self.working_bytes(p)).collect(),
            Some(rev) => {
                let items: Vec<(String, String)> = paths.iter().map(|p| (rev.clone(), p.clone())).collect();
                self.bytes_all(&items)
            }
        };
        let text = |(r, p): (RawRead, &String)| match self.empty.contains(p) {
            true => Ok(Some(String::new())),
            false => {
                if matches!(&r, Ok(Some(b)) if std::str::from_utf8(b).is_err()) {
                    self.no_text.borrow_mut().insert(p.clone());
                }
                text_of(p, r)
            }
        };
        raw.into_iter().zip(paths).map(text).collect()
    }

    fn ids(&self, paths: &[String]) -> Option<Vec<Option<String>>> {
        let blobs = self.blobs.borrow();
        let of = blobs.get(self.rev.as_ref()?)?;
        // What is kept for a blob is what the blob says, so one that reads as empty has no name here.
        let named = |p: &String| of.get(p).filter(|_| !self.empty.contains(p)).cloned();
        Some(paths.iter().map(named).collect())
    }
}

/// The changed files' bytes before and after the change, read once for the whole set: base mode reads both sides at their
/// revisions through the one reader, files mode reads HEAD through it and the working tree from disk.
struct ChangedBytes {
    before: BTreeMap<String, RawRead>,
    after: BTreeMap<String, RawRead>,
}

impl ChangedBytes {
    fn read(bulk: &GitBulk, req: &Request, changed: &[String]) -> ChangedBytes {
        let (before_rev, after_rev) = match &req.base {
            Some(base) => (base.as_str(), Some(req.head.as_str())),
            None => ("HEAD", None),
        };
        let mut items: Vec<(String, String)> = changed.iter().map(|f| (before_rev.to_string(), f.clone())).collect();
        if let Some(h) = after_rev {
            items.extend(changed.iter().map(|f| (h.to_string(), f.clone())));
        }
        let mut got = bulk.bytes_all(&items).into_iter();
        let before: BTreeMap<String, RawRead> = changed.iter().map(|f| (f.clone(), got.next().unwrap_or(Ok(None)))).collect();
        let after: BTreeMap<String, RawRead> = changed
            .iter()
            .map(|f| {
                let r = match after_rev {
                    Some(_) => got.next().unwrap_or(Ok(None)),
                    None => bulk.working_bytes(f),
                };
                (f.clone(), r)
            })
            .collect();
        ChangedBytes { before, after }
    }

    /// Every failed read as an adapter error: the plan answers everything.
    fn errors(&self) -> Vec<ExtractError> {
        self.before
            .iter()
            .chain(&self.after)
            .filter_map(|(f, r)| {
                r.as_ref().err().map(|e| ExtractError {
                    extractor: "reach",
                    file: f.clone(),
                    reason: e.clone(),
                })
            })
            .collect()
    }

    fn text(&self, side: &BTreeMap<String, RawRead>, f: &str, late: &RefCell<Vec<ExtractError>>) -> Option<String> {
        match text_of(f, side.get(f).cloned().unwrap_or(Ok(None))) {
            Ok(t) => t,
            Err(reason) => {
                late.borrow_mut().push(ExtractError {
                    extractor: "reach",
                    file: f.to_string(),
                    reason,
                });
                None
            }
        }
    }
}

/// What a run of the model started, for the spawn-budget test.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Spawns {
    /// Processes of the one bulk reader.
    pub reader: usize,
    /// Processes of the adapters (the code adapter's one `git grep`).
    pub adapters: usize,
}

/// What the model is built from once per tree: the inputs file, the tracked files and the nodes and edges the adapters found, all
/// read at one revision (the working tree in files mode). A replay of many changes against one tree builds it once
/// ([`build_world_in_part`]) and asks [`reach_in`] per change. It may lack what [`World::errors`] names: who can't go on without that
/// takes a [`Whole`].
pub struct World {
    /// The declared inputs and owners (`docs/repo-graph.toml` through its one accessor, at the tree's revision).
    pub inputs: Inputs,
    /// Every tracked file of the tree the model was built from.
    pub files: Vec<String>,
    /// The nodes and edges.
    pub model: paddock_repo_graph::model::nodes::Model,
    /// The projects whose contract declares a smoke set (`graph.smoke`).
    pub smoke: BTreeSet<String>,
    /// The projects whose contract declares `graph.whole` (never narrowed, decision 861).
    pub whole: BTreeSet<String>,
    /// Every project's contract declarations (`graph.tests`, `graph.smoke`, `graph.reads`), read at the tree's revision.
    pub decls: BTreeMap<String, decl::ProjectDecl>,
    /// An adapter that could not read a file (the plan fails closed on them).
    pub errors: Vec<ExtractError>,
    /// What each crate declares its tests read (`[package.metadata.paddock] test-reads`), against the tracked files, by crate folder.
    pub test_reads: std::sync::Arc<BTreeMap<String, test_reads::Declared>>,
}

/// The model of a tree of which every file could be read. Nobody else can make one, so whoever holds it need not look at
/// [`World::errors`]: a hash, a list or a check over a model with a hole would answer for files it never saw.
pub struct Whole(World);

impl std::ops::Deref for Whole {
    type Target = World;

    fn deref(&self) -> &World {
        &self.0
    }
}

impl Whole {
    /// The model itself, to add to it.
    pub fn into_world(self) -> World {
        self.0
    }
}

impl World {
    /// The model when nothing is missing in it, else which files could not be read.
    pub fn whole(self) -> Result<Whole, String> {
        match hole(&self.errors) {
            None => Ok(Whole(self)),
            Some(why) => Err(why),
        }
    }
}

/// What a model lacks, in one sentence with the first three files and why; `None` when it lacks nothing.
pub fn hole(errors: &[ExtractError]) -> Option<String> {
    let shown: Vec<String> = errors.iter().take(3).map(|e| e.to_string()).collect();
    let more = errors.len().saturating_sub(shown.len());
    (!errors.is_empty()).then(|| {
        format!(
            "{} reader(s) could not read a file, so the model has a hole: {}{}",
            errors.len(),
            shown.join("; "),
            if more > 0 { format!("; and {more} more") } else { String::new() }
        )
    })
}

/// `req` with its base and head as full commit ids, asked of git once: every later read, diff and search of the plan then names the
/// same two commits, so a `HEAD` or a branch that moves while a plan is made cannot mix two trees in one answer. A name git does not
/// know, or could not be asked about, stays as it was given, and the step that uses it names it in its error.
pub fn pinned(root: &Path, req: &Request) -> Request {
    let bulk = GitBulk::new(root, None);
    let id = |rev: &str| {
        let asked = or_warn(
            bulk.commit_of(rev),
            &format!("plan: which commit {rev} is is not known, so the plan goes on with the name"),
        );
        asked.flatten().unwrap_or_else(|| rev.to_string())
    };
    Request {
        files: req.files.clone(),
        all: req.all,
        explain: req.explain,
        root: req.root.clone(),
        base: req.base.as_deref().map(id),
        head: id(&req.head),
    }
}

/// The model of the tree at `head_rev` (a revision, or the working tree for `None`), or which file of it could not be read.
pub fn build_world(root: &Path, history: &dyn History, graph: &RepoGraph, head_rev: Option<&str>) -> Result<Whole, String> {
    build_world_in_part(root, history, graph, head_rev)?.whole()
}

/// [`build_world`] for who goes on without the files that could not be read: they stand in [`World::errors`], and the caller looks there.
/// The planner's reach does ([`reach_in`]: everything runs then).
pub fn build_world_in_part(root: &Path, history: &dyn History, graph: &RepoGraph, head_rev: Option<&str>) -> Result<World, String> {
    let bulk = GitBulk::new(root, head_rev);
    build_world_with(root, history, graph, head_rev, &bulk).map(|(w, _)| w)
}

/// [`build_world_in_part`] over a given reader, with the processes the adapters started.
pub fn build_world_with(
    root: &Path,
    history: &dyn History,
    graph: &RepoGraph,
    head_rev: Option<&str>,
    bulk: &GitBulk,
) -> Result<(World, usize), String> {
    let inputs_text = match head_rev {
        Some(head) => text_of(crate::repo_inputs::FILE, bulk.bytes_at(head, crate::repo_inputs::FILE))?
            .ok_or_else(|| format!("{} is not in {head}", crate::repo_inputs::FILE))?,
        None => std::fs::read_to_string(root.join(crate::repo_inputs::FILE))
            .map_err(|e| format!("{} cannot be read: {e}", crate::repo_inputs::FILE))?,
    };
    let inputs = crate::repo_inputs::parse(&inputs_text)?;
    // The projects a ci.yml job runs for by choice (`[ci.jobs]`): an edited job runs them.
    let job_projects = crate::repo_inputs::ci_jobs(&inputs_text)?;
    crate::repo_inputs::check_apps(&inputs, &graph.apps)?;
    let files = match head_rev {
        Some(head) => bulk.tracked_at(head)?,
        None => history.tracked_files().map_err(|e| e.to_string())?,
    };
    // The CI adapter over the head's texts (the working tree in files mode).
    let adapter = ci::CiExtractor {
        apps: graph.apps.clone(),
        projects: inputs.projects.iter().map(|p| p.id.clone()).collect(),
        decl: ci::CiDecl {
            setup_only: inputs.setup_only.iter().cloned().collect(),
            release_actions: inputs.release_actions.iter().cloned().collect(),
            paths: inputs.paths.clone(),
            job_projects,
        },
    };
    let adapters: Vec<Box<dyn paddock_repo_graph::model::extract::Extractor>> = vec![Box::new(adapter)];
    let built = paddock_repo_graph::model::extract::build(&files, bulk, &adapters);
    let mut model = built.model;
    let mut errors = built.errors;
    // The Cargo adapter (test targets and files, replaying the metadata read_graph recorded) and the code adapter (reads, script
    // imports, spec targets), which follows the imports of the scripts the CI adapter found.
    let recorded = paddock_repo_graph::RecordedMetadata(graph.metadata.clone());
    let scripts: BTreeSet<String> = model
        .nodes()
        .filter(|n| n.kind == paddock_repo_graph::model::nodes::NodeKind::Script)
        .flat_map(|n| n.files.iter().cloned())
        .collect();
    let spawned: std::rc::Rc<std::cell::Cell<usize>> = Default::default();
    let at_rev = |f: &str| match head_rev {
        Some(head) => text_of(f, bulk.bytes_at(head, f)),
        None => text_of(f, bulk.working_bytes(f)),
    };
    let decls = decl::load(&at_rev, graph, &inputs)?;
    let code_adapter = code::CodeExtractor {
        root: root.to_path_buf(),
        cargo: graph.cargo.clone(),
        npm: graph.npm.clone(),
        scripts,
        tests: decls.values().map(|d| d.tests.clone()).collect(),
        dynamic: decls.values().flat_map(|d| d.reads.clone()).collect(),
        // The tree the files and their blob ids were listed from: what is kept for a blob is what that blob says.
        rev: head_rev.map(|head| bulk.tree_of(head)).transpose()?,
        spawned: spawned.clone(),
        memo: graph.memo.clone(),
    };
    let mut second: Vec<Box<dyn paddock_repo_graph::model::extract::Extractor + '_>> = vec![Box::new(code_adapter)];
    if !graph.metadata.is_empty() {
        second.insert(
            0,
            Box::new(paddock_repo_graph::model::extract::CargoExtractor::new(&recorded, &graph.root_text)),
        );
    }
    let more = paddock_repo_graph::model::extract::build(&files, bulk, &second);
    for n in more.model.nodes() {
        // A script the CI adapter already has keeps its node (and its flags).
        if model.node(&n.id).is_none() {
            model.add_node(n.clone());
        }
    }
    for e in more.model.edges() {
        model.add_edge(e.clone());
    }
    for u in more.model.unresolved() {
        model.add_unresolved(u.clone());
    }
    for u in more.model.blind() {
        model.add_blind(u.clone());
    }
    errors.extend(more.errors);
    // The files each crate declares its tests read (ADR 0116 §2): a node per crate the crate reads, so its hash holds them.
    let mut declared: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for json in graph.metadata.values() {
        declared.extend(paddock_repo_graph::parse_test_reads(json, &graph.root_text).map_err(|e| e.to_string())?);
    }
    let test_reads = graph.memo.test_reads(&files, declared, |d| test_reads::resolve(&files, d));
    test_reads::add_to_model(&mut model, &test_reads);
    let world = World {
        inputs,
        files,
        model,
        smoke: decl::smoke_declared(&decls),
        whole: decl::whole_declared(&decls),
        decls,
        errors,
        test_reads,
    };
    Ok((world, spawned.get()))
}

/// The world of the request's head and the reach of `changed` (the request's changed files, read by the caller so that a history
/// failure keeps its own error): what the graph planner ([`crate::plan_graph::plan`]) answers from.
pub fn world_reach(
    root: &Path,
    history: &dyn History,
    req: &Request,
    graph: &RepoGraph,
    changed: &[String],
) -> Result<(World, Reached), String> {
    let head = req.base.as_ref().map(|_| req.head.as_str());
    let bulk = GitBulk::new(root, head);
    let (world, _) = build_world_with(root, history, graph, head, &bulk)?;
    let (reached, _) = reach_in_with(&world, root, req, changed, graph, &bulk);
    Ok((world, reached))
}

/// The reach of each file of `files` changed alone (its text the same on both sides, the working tree), in a built [`World`], over one
/// shared reader: what the gate register asks of the planner per file (no content, so a workflow names every job: fail closed).
pub fn reach_each(world: &World, root: &Path, graph: &RepoGraph, files: &[String]) -> Vec<Reached> {
    let bulk = GitBulk::new(root, None);
    files
        .iter()
        // per-item: one reach for each file, over the one reader above (the marks are per file; the texts are read through `bulk`)
        .map(|f| {
            let req = Request {
                files: vec![f.clone()],
                all: false,
                explain: false,
                root: None,
                base: None,
                head: "HEAD".into(),
            };
            reach_in_with(world, root, &req, std::slice::from_ref(f), graph, &bulk).0
        })
        .collect()
}

/// The model's reach for a planner request on a graph already read: the changed files of the request, the inputs file
/// through its accessor, and every text through one batched reader, all at the requested revision (the working tree in files
/// mode).
pub fn reach_for(root: &Path, history: &dyn History, req: &Request, graph: &RepoGraph) -> Result<(Vec<String>, Reached), String> {
    let bulk = GitBulk::new(root, req.base.as_ref().map(|_| req.head.as_str()));
    reach_with(root, history, req, graph, &bulk).map(|(c, r, _)| (c, r))
}

/// [`reach_for`] over a given reader, with what it started: the world and the change read through the same reader.
pub fn reach_with(
    root: &Path,
    history: &dyn History,
    req: &Request,
    graph: &RepoGraph,
    bulk: &GitBulk,
) -> Result<(Vec<String>, Reached, Spawns), String> {
    let (world, adapters) = build_world_with(root, history, graph, req.base.as_ref().map(|_| req.head.as_str()), bulk)?;
    let changed = changed_files(history, req)?;
    let (reached, base_spawns) = reach_in_with(&world, root, req, &changed, graph, bulk);
    let spawns = Spawns {
        reader: bulk.starts(),
        adapters: adapters + base_spawns,
    };
    Ok((changed, reached, spawns))
}

/// The changed files of a request: none for `all`, the range's files for a base, else the given files.
pub fn changed_files(history: &dyn History, req: &Request) -> Result<Vec<String>, String> {
    Ok(if req.all {
        Vec::new()
    } else if let Some(base) = &req.base {
        history.changed_files(base, &req.head).map_err(|e| e.to_string())?
    } else {
        req.files.clone()
    })
}

/// The reach of `changed` (a request's files) in a built [`World`]: the texts before and after come from `req`'s base and head,
/// read once for the whole set; a failed read fails closed.
pub fn reach_in(world: &World, root: &Path, req: &Request, changed: &[String], graph: &RepoGraph) -> Reached {
    let bulk = GitBulk::new(root, req.base.as_ref().map(|_| req.head.as_str()));
    reach_in_with(world, root, req, changed, graph, &bulk).0
}

/// [`reach_in`] over a given reader, with the processes the base reads started.
fn reach_in_with(world: &World, root: &Path, req: &Request, changed: &[String], graph: &RepoGraph, bulk: &GitBulk) -> (Reached, usize) {
    let World {
        inputs,
        files,
        model,
        errors: world_errors,
        ..
    } = world;
    let projects = projects(inputs, graph);
    let mut errors: Vec<ExtractError> = world_errors.clone();
    // The changed files' texts, both sides, in one read (a failed read fails closed below).
    let bytes = ChangedBytes::read(bulk, req, changed);
    errors.extend(bytes.errors());
    let late: RefCell<Vec<ExtractError>> = RefCell::new(Vec::new());
    // A changed file the head no longer has: the reads of the base tree name its readers (review P1-3). Its tree and texts come
    // from a reader at the base; a failed read fails closed below.
    let tracked: BTreeSet<&String> = files.iter().collect();
    let deleted: BTreeSet<String> = changed.iter().filter(|f| !tracked.contains(f)).cloned().collect();
    let spawned: std::rc::Rc<std::cell::Cell<usize>> = Default::default();
    let base_reads = match (&req.base, deleted.is_empty()) {
        (Some(base), false) => {
            let reader = |tree: String| code::CodeExtractor {
                root: root.to_path_buf(),
                cargo: graph.cargo.clone(),
                npm: graph.npm.clone(),
                scripts: BTreeSet::new(),
                tests: Vec::new(),
                dynamic: BTreeMap::new(),
                rev: Some(tree),
                spawned: spawned.clone(),
                memo: graph.memo.clone(),
            };
            let base_bulk = GitBulk::new(root, Some(base));
            base_bulk
                .tracked_at(base)
                .and_then(|files| Ok((base_bulk.tree_of(base)?, files)))
                .map_err(|e| ExtractError {
                    extractor: "code",
                    file: format!("the tree of {base}"),
                    reason: e,
                })
                .and_then(|(tree, base_files)| {
                    let base_files: BTreeSet<String> = base_files.into_iter().collect();
                    reader(tree.clone()).base_reads(&tree, &base_files, &base_bulk, &deleted)
                })
        }
        _ => Ok(Default::default()),
    };
    // The world's model, with the base reads' nodes and edges when the change deleted a read target (a copy only then).
    let mut with_base: Option<paddock_repo_graph::model::nodes::Model> = None;
    match base_reads {
        Ok(x) if !x.nodes.is_empty() || !x.edges.is_empty() => {
            let mut m = model.clone();
            for n in x.nodes {
                if m.node(&n.id).is_none() {
                    m.add_node(n);
                }
            }
            for e in x.edges {
                m.add_edge(e);
            }
            with_base = Some(m);
        }
        Ok(_) => {}
        Err(e) => errors.push(e),
    }
    let model = with_base.as_ref().unwrap_or(model);
    // A traced script whose edit changed only comments and blank lines reaches nothing (user decision 257, 2026-12-04).
    let comment_only: Vec<String> = changed
        .iter()
        .filter(|f| comment_only_script(model, inputs, &bytes, f, &late))
        .cloned()
        .collect();
    let changed: Vec<String> = changed.iter().filter(|f| !comment_only.contains(f)).cloned().collect();
    let changed = changed.as_slice();
    let mut seeds: Vec<(String, String, String)> = Vec::new();
    for f in changed
        .iter()
        .filter(|f| model.node(&ci::workflow_id(f)).is_some_and(|n| n.files.contains(f)))
    {
        let (before, after) = (bytes.text(&bytes.before, f, &late), bytes.text(&bytes.after, f, &late));
        let wf = ci::workflow_id(f);
        // The same text on both sides (files mode names a committed file): nothing can be narrowed, every job (fail closed).
        let narrowed = if before == after {
            None
        } else {
            ci::changed_jobs(before.as_deref(), after.as_deref())
        };
        let jobs: Vec<String> = match narrowed {
            Some(jobs) => jobs.iter().map(|j| ci::job_id(f, j)).collect(),
            // The header changed (or a side cannot be read): every job of the workflow.
            None => model
                .targets(&wf, paddock_repo_graph::model::nodes::EdgeKind::Uses)
                .iter()
                .map(|s| s.to_string())
                .collect(),
        };
        for j in jobs {
            seeds.push((f.clone(), j.clone(), format!("{j} changed in {f}")));
        }
        // An edit that changes no job (a moved line, a comment) still names the workflow, which runs nothing by itself.
        seeds.push((f.clone(), wf.clone(), format!("{f} changed")));
    }
    // Content detection is an aid only (D14): documentation assets under doc owners, and the kind of an unowned file.
    let detect = |f: &str| -> Option<Detected> {
        bytes
            .after
            .get(f)
            .and_then(|r| r.as_ref().ok())
            .and_then(Option::as_ref)
            .map(|b| paddock_repo_graph::model::detect(b))
    };
    let facts = Facts {
        cargo: &graph.cargo,
        npm: &graph.npm,
        projects: &projects,
        files,
        detect: Some(&detect),
        model: Some(model),
        seeds: &seeds,
    };
    let text = |f: &str| (bytes.text(&bytes.before, f, &late), bytes.text(&bytes.after, f, &late));
    let mut reached = {
        let grade = grade::grade_reader(graph, inputs, &text);
        reach_graded(changed, &facts, inputs, &text, &grade)
    };
    errors.extend(late.into_inner());
    reached.comment_only = comment_only;
    // An adapter that cannot read a file fails closed (ADR 0117 §2, review round 2 P2-6).
    if !errors.is_empty() {
        reached.everything = true;
        let why = errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ");
        for (id, _) in &projects {
            reached.nodes.insert(
                id.clone(),
                paddock_repo_graph::model::NodeReach::full(&format!("fail closed: {why}")),
            );
        }
    }
    if req.all {
        reached.everything = true;
        for (id, _) in &projects {
            reached
                .nodes
                .insert(id.clone(), paddock_repo_graph::model::NodeReach::full("everything (no base)"));
        }
    }
    (reached, spawned.get())
}

/// Whether `f` is a traced script whose two revisions differ only in comments and blank lines ([`comment_only::comment_only`]). Only a
/// file that every model node owning it is a script for, that nothing reads as data, and that no additive input names (an input with
/// `adds` declares a reader of its text) is taken out of the change; a side that cannot be read, a file missing on one side or a
/// language without a reader stays changed (fail closed).
fn comment_only_script(
    model: &paddock_repo_graph::model::nodes::Model,
    inputs: &Inputs,
    bytes: &ChangedBytes,
    f: &str,
    late: &RefCell<Vec<ExtractError>>,
) -> bool {
    use paddock_repo_graph::model::nodes::{EdgeKind, NodeKind};
    let owners = model.owners_of(f);
    if owners.is_empty()
        || owners
            .iter()
            .any(|n| n.kind != NodeKind::Script || !model.sources(&n.id, EdgeKind::Reads).is_empty())
        || inputs.inputs_of(f).iter().any(|i| i.adds)
    {
        return false;
    }
    match (bytes.text(&bytes.before, f, late), bytes.text(&bytes.after, f, late)) {
        (Some(before), Some(after)) => before != after && comment_only::comment_only(f, &before, &after),
        _ => false,
    }
}

/// The folder of a project id (`app:dyno` is `apps/dyno`, a root project its own folder).
pub fn project_dir_of(inputs: &Inputs, graph: &RepoGraph, id: &str) -> Option<String> {
    projects(inputs, graph)
        .into_iter()
        .find(|(p, _)| p == id)
        .map(|(_, d)| d)
        .filter(|d| !d.is_empty())
}

pub mod ci;
pub mod code;
pub mod comment_only;
pub mod decl;
pub mod grade;
pub mod hash;
pub mod memo;
pub mod reads;
pub mod test_reads;
pub mod ts;

#[cfg(test)]
mod tests;
