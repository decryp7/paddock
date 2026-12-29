//! The code adapter of the repository model (ADR 0117 §4, WP-3): `reads` edges from Rust sources, `imports` edges between JS/TS
//! scripts, and the spec runners' test targets and test files.
//!
//! - **reads**: a Rust file reads a file or folder through `include_str!`/`include_bytes!`/`include!`, a module's `#[path]`, a
//!   `CARGO_MANIFEST_DIR` join, `concat!` or `format!`, or a build script's `rerun-if-changed` (`super::reads`, `syn`;
//!   a source `syn` cannot parse falls back to [`read_paths`], the text scan §10 names, and the fallback is counted). A path in
//!   another crate gives the reader's crate a `reads` edge to that crate; a path outside every crate (a `docs/` register, a
//!   template, an app's changelog, a .NET fixture project, another crate's test helper) becomes a data node owning exactly that file
//!   or folder with a `reads` edge from the reader, so a change there selects the reader as code and the file's own owner keeps its
//!   reach (review P1-3). A required read (`include*!`, `#[path]`) of an untracked path is an unresolved reference. The candidate
//!   files come from one `git grep -l` (one spawn); only they are read. [`CodeExtractor::base_reads`] reads the base tree too when
//!   the change deleted a file, so a deleted read target still reaches its reader.
//! - **imports**: `oxc_parser` and `oxc_resolver` over the tracked files only (`super::ts`; no `node_modules`, so
//!   local and CI give the same graph). A script node (from the CI adapter) written in JS imports other files; each imported file
//!   becomes a script node with an `imports` edge, transitively, so `conformance/src/*.mjs` reaches the CLI a contract's check line
//!   runs (difference 4 of §8); a workspace package imported by name is an `imports` edge to that package's node. A relative
//!   import that resolves to no tracked file, a computed `import()`, or a file the parser cannot read is an unresolved reference
//!   of its file (`Extracted::unresolved`): the plan runs the referrer's projects in full (ADR 0117 §4, the structural rule).
//! - **test files**: a project contract declares its test files per runner and its helper globs (`graph.tests` in
//!   `paddock.ci.json`, ADR 0117 §3); the runner comes from that declaration, never from the path (review P1-2), and an undeclared
//!   file is no test file. A spec another spec imports, and a declared helper a spec imports (transitively, through other helpers),
//!   get an `imports` edge from each importer, so their change selects the specs that import them. A helper no spec imports stays code (D6: cannot prove), and so does every helper of a
//!   project with an unresolved import in its specs or helpers (the project runs in full on a test reach).

use super::memo::{At, Memo};
use super::reads::{How, Parsed, rust_reads};
use super::ts::{self, Target};
use paddock_repo_graph::Graph;
use paddock_repo_graph::model::Unresolved;
use paddock_repo_graph::model::extract::{BulkRead, ExtractError, Extracted, Extractor, texts_of};
use paddock_repo_graph::model::glob;
use paddock_repo_graph::model::nodes::{Edge, EdgeKind, ModelNode, NodeKind};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// The code adapter.
pub struct CodeExtractor {
    /// The repository root (for the one `git grep`).
    pub root: PathBuf,
    /// The Cargo crates by folder.
    pub cargo: Graph,
    /// The npm packages by folder.
    pub npm: Graph,
    /// The scripts the CI adapter found (their imports are followed).
    pub scripts: BTreeSet<String>,
    /// The projects' declared test files and helpers (`graph.tests` of each contract).
    pub tests: Vec<TestDecl>,
    /// Declared runtime reads (`graph.reads`): a file to the globs of what its computed `import()` loads.
    pub dynamic: BTreeMap<String, Vec<String>>,
    /// The revision the one `git grep` reads (`None`: the working tree, files mode), the revision every text is read at.
    pub rev: Option<String>,
    /// How many processes it started (the spawn-budget test reads it).
    pub spawned: std::rc::Rc<Cell<usize>>,
    /// What earlier plans on the same graph read from each blob.
    pub memo: std::sync::Arc<Memo>,
}

/// One project's declared test files (`graph.tests` in its `paddock.ci.json`), globs over repository paths.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TestDecl {
    /// The project id (`app:dyno`, `conformance`).
    pub project: String,
    /// The project folder.
    pub dir: String,
    /// Runner (`vitest`, `playwright`, `node-test`) to the globs of its test files.
    pub runners: BTreeMap<String, Vec<String>>,
    /// Helper globs: a matching file that a test file imports is test code.
    pub helpers: Vec<String>,
}

/// What [`CodeExtractor`] measured beside its edges (the fallback counts of §10).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeStats {
    /// Rust sources read for `reads`.
    pub rust_sources: usize,
    /// Of them, sources `syn` could not parse (the text scan answered).
    pub syn_fallbacks: usize,
    /// JS/TS files parsed for imports.
    pub parsed: usize,
    /// Projects whose helpers stay code because an import of their tests did not resolve.
    pub unprovable: BTreeSet<String>,
}

/// The string literals of a line (`"..."`, no escapes beyond `\"`).
fn literals(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    let mut esc = false;
    for c in line.chars() {
        match (&mut cur, c) {
            (Some(s), _) if esc => {
                s.push(c);
                esc = false;
            }
            (Some(_), '\\') => esc = true,
            (Some(s), '"') => {
                out.push(std::mem::take(s));
                cur = None;
            }
            (Some(s), c) => s.push(c),
            (None, '"') => cur = Some(String::new()),
            (None, _) => {}
        }
    }
    out
}

/// The paths a Rust source reads: (path relative to the repository, a folder or a file), from `include_str!`/`include_bytes!`
/// (relative to the file's folder) and from lines with `CARGO_MANIFEST_DIR` (relative to `crate_dir`).
pub fn read_paths(file: &str, text: &str, crate_dir: &str, tracked: &BTreeSet<String>) -> BTreeSet<String> {
    let dir = file.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let exists = |p: &str| {
        tracked.contains(p)
            || tracked
                .range(format!("{p}/")..)
                .next()
                .is_some_and(|f| f.starts_with(&format!("{p}/")))
    };
    let mut out = BTreeSet::new();
    let mut manifest_context = false;
    for line in text.lines() {
        let l = line.trim_start();
        if l.starts_with("//") {
            continue;
        }
        let include = l.contains("include_str!") || l.contains("include_bytes!");
        // A `CARGO_MANIFEST_DIR` statement often spans lines (`Path::new(env!(..))\n.join("tests/x")`): the next lines count too.
        if l.contains("CARGO_MANIFEST_DIR") {
            manifest_context = true;
        } else if l.ends_with(';') && !l.contains(".join(") {
            manifest_context = false;
        }
        for lit in literals(l) {
            if lit == "CARGO_MANIFEST_DIR" || lit.len() < 3 || lit.contains("{") {
                continue;
            }
            let rel = lit.trim_start_matches('/');
            let mut tries = Vec::new();
            if include {
                tries.push(crate::gates::shell::join(dir, &lit));
            }
            if manifest_context || include {
                tries.push(crate::gates::shell::join(crate_dir, rel));
            }
            for p in tries.into_iter().flatten() {
                if exists(&p) {
                    out.insert(p);
                }
            }
        }
        if l.ends_with(';') {
            manifest_context = false;
        }
    }
    out
}

/// The files `git grep -l` named. It accepts exit 0, or exit 1 with empty output (nothing matched), and nothing else: any other
/// status (128 is git's own error), or output cut at the cap, is an error and the plan answers everything (review P1-5). With a
/// revision git prefixes each name with `<rev>:`.
pub fn grep_files(code: Option<i32>, stdout: &str, stderr: &str, rev: Option<&str>) -> Result<Vec<String>, String> {
    let ok = match code {
        Some(0) => true,
        Some(1) => stdout.is_empty(),
        _ => false,
    };
    if !ok {
        return Err(format!("git grep failed (exit status {code:?}): {}", stderr.trim()));
    }
    let prefix = rev.map(|r| format!("{r}:"));
    stdout
        .lines()
        .map(|l| match &prefix {
            None => Ok(l.to_string()),
            Some(p) => l
                .strip_prefix(p.as_str())
                .map(str::to_string)
                .ok_or_else(|| format!("git grep named {l:?}, which does not start with {p:?}")),
        })
        .collect()
}

/// What `git grep -E` looks for in a Rust source: every construct [`rust_reads`] resolves or marks blind (a relative-literal `fs` read
/// is a read of the crate, so the `fs` entry points stay; a bare `.exists()` is no read by itself).
pub const READ_PATTERN: &str = r"include(_str|_bytes)?!|CARGO_MANIFEST_DIR|CARGO_MANIFEST_PATH|#\[path|rerun-if-changed|ancestors\(|current_dir|current_exe|home_dir|ls-files|env::var|var_os|\.pop\(|\.\./|fs::|File::open|read_to_string|read_dir";

/// Text that makes an unparseable source a blind one: the roots [`rust_reads`] cannot follow.
pub const BLIND_TRIGGERS: &[&str] = &[
    "CARGO_MANIFEST_DIR",
    "CARGO_MANIFEST_PATH",
    ".ancestors(",
    "current_dir",
    "current_exe",
    "home_dir",
    "ls-files",
    "env::var",
    "var_os",
    ".pop(",
    "../",
];

/// What a source's reads cannot resolve, one line each (the reference text of a blind read): the [`How::Blind`] reads of a parse, or, for
/// a source `syn` could not parse, one line when its text names a trigger ([`BLIND_TRIGGERS`]). The one definition for the model
/// ([`CodeExtractor::reads_of`]) and for the declared-reads check (C179).
pub fn blind_of(parsed: &Parsed, text: &str) -> Vec<String> {
    match parsed {
        Parsed::Reads(r) => r.iter().filter(|r| r.how == How::Blind).map(|r| r.path.clone()).collect(),
        Parsed::Fallback(e) if BLIND_TRIGGERS.iter().any(|t| text.contains(t)) => {
            vec![format!("source that does not parse ({e}) and reads the crate folder or the tree")]
        }
        Parsed::Fallback(_) => Vec::new(),
    }
}

/// The most files one `git grep` is given by name (a Windows command line holds 32,767 characters).
const MAX_NAMED: usize = 100;

/// The limits of the `git grep` of the read candidates: no wall clock (user decisions 699 and 711). On a loaded runner one grep
/// outlived a 60 s limit and was ended (CI run 10812, job 76228, Windows); only a tree that stops moving is a hang.
pub(crate) fn grep_limits() -> paddock_proc::Limits {
    paddock_proc::Limits::hang_guarded().max_output(1 << 24)
}

impl CodeExtractor {
    /// The `.rs` files of `tracked` that may read a path: [`CodeExtractor::grep`] over the files an earlier plan did not ask about.
    fn read_candidates(&self, rev: Option<&str>, tracked: &BTreeSet<String>, read: &dyn BulkRead) -> Result<Vec<String>, String> {
        let sources: Vec<String> = tracked
            .iter()
            .filter(|f| std::path::Path::new(f).extension().is_some_and(|e| e == "rs"))
            .cloned()
            .collect();
        let ids = read.ids(&sources);
        let at = |i: usize| Some((sources[i].clone(), ids.as_ref()?.get(i)?.clone()?));
        let known: Vec<Option<bool>> = (0..sources.len()).map(|i| self.memo.candidate(&at(i)?)).collect();
        let new: Vec<String> = known
            .iter()
            .zip(&sources)
            .filter(|(k, _)| k.is_none())
            .map(|(_, f)| f.clone())
            .collect();
        let found: BTreeSet<String> = if new.is_empty() {
            BTreeSet::new()
        } else {
            // Many files: the whole tree, as a command line cannot name them all.
            self.grep(rev, if new.len() <= MAX_NAMED { &new } else { &[] })?
                .into_iter()
                .collect()
        };
        if let Some(other) = found.iter().find(|f| !tracked.contains(*f)) {
            return Err(format!(
                "git grep named {other:?}, which is no file of this tree, so its answer cannot be read. Next: see what `git grep -l include_str` prints here"
            ));
        }
        self.memo.grepped(new.len());
        let mut out = Vec::new();
        for (i, f) in sources.iter().enumerate() {
            let yes = known[i].unwrap_or_else(|| found.contains(f));
            if known[i].is_none()
                && let Some(at) = at(i)
            {
                self.memo.keep_candidate(at, yes);
            }
            if yes {
                out.push(f.clone());
            }
        }
        Ok(out)
    }

    /// The `.rs` files that may read a path: one `git grep -l` at `rev` (`None`: the working tree, files mode) over `only`, or over
    /// the tracked tree when it names none.
    fn grep(&self, rev: Option<&str>, only: &[String]) -> Result<Vec<String>, String> {
        self.spawned.set(self.spawned.get() + 1);
        let mut cmd = crate::git_env::git();
        cmd.arg("-C")
            .arg(&self.root)
            .args(["-c", "core.quotePath=false", "grep", "-l", "-E", READ_PATTERN]);
        if let Some(rev) = rev {
            cmd.arg(rev);
        }
        cmd.arg("--");
        if only.is_empty() {
            cmd.arg("*.rs");
        }
        cmd.args(only.iter().map(|f| format!(":(top,literal){f}")));
        let out = paddock_proc::run_bounded(cmd, grep_limits()).map_err(|e| e.to_string())?;
        let code = match out.outcome {
            paddock_proc::Outcome::Exited(s) => s.code(),
            other => {
                return Err(format!(
                    "git grep was ended before it finished ({other:?}): {}",
                    out.stderr().last_words().trim()
                ));
            }
        };
        let (stdout, stderr) = crate::git::answer(&out)?;
        grep_files(code, &stdout, &stderr, rev)
    }

    fn crate_of<'a>(&'a self, path: &str) -> Option<&'a str> {
        self.cargo.node_of(path)
    }

    /// The `reads` edges and data nodes, with the fallback count; a required read (`include*!`, `#[path]`) of a path that is not
    /// tracked is an unresolved reference of its source.
    fn reads(&self, tracked: &BTreeSet<String>, read: &dyn BulkRead, x: &mut Extracted, stats: &mut CodeStats) -> Result<(), ExtractError> {
        let candidates: Vec<String> = self.read_candidates(self.rev.as_deref(), tracked, read).map_err(|e| ExtractError {
            extractor: "code",
            file: "git grep".into(),
            reason: e,
        })?;
        self.reads_of(&candidates, read, tracked, x, stats, true)
    }

    /// The reads of `candidates` against `tracked`; `unresolved` records required reads that miss. Only a candidate whose blob no
    /// earlier plan parsed is read. One that cannot be read is an error (fail closed); only a file that is not there is skipped.
    pub(crate) fn reads_of(
        &self,
        candidates: &[String],
        read: &dyn BulkRead,
        tracked: &BTreeSet<String>,
        x: &mut Extracted,
        stats: &mut CodeStats,
        unresolved: bool,
    ) -> Result<(), ExtractError> {
        let exists = |p: &str| {
            tracked.contains(p)
                || tracked
                    .range(format!("{p}/")..)
                    .next()
                    .is_some_and(|f| f.starts_with(&format!("{p}/")))
        };
        let mut data: BTreeSet<String> = x
            .nodes
            .iter()
            .filter_map(|n| n.id.strip_prefix("data:").map(str::to_string))
            .collect();
        let ids = read.ids(candidates);
        let at = |i: usize| -> Option<At> { Some((candidates[i].clone(), ids.as_ref()?.get(i)?.clone()?)) };
        let kept: Vec<Option<std::sync::Arc<Vec<super::reads::Read>>>> = (0..candidates.len())
            .map(|i| self.memo.rust(&at(i)?, self.crate_of(&candidates[i])?))
            .collect();
        let new: Vec<String> = kept
            .iter()
            .zip(candidates)
            .filter(|(k, _)| k.is_none())
            .map(|(_, f)| f.clone())
            .collect();
        let mut texts = texts_of("code", read, &new)?;
        let sources: Vec<(&String, String, &str)> = new.iter().filter_map(|f| Some((f, texts.remove(f)?, self.crate_of(f)?))).collect();
        self.memo.parsed_rust(sources.len());
        let mut fresh: BTreeMap<&str, (Parsed, &str)> = sources
            .iter()
            .zip(parse_all(&sources))
            .map(|((f, text, _), p)| (f.as_str(), (p, text.as_str())))
            .collect();
        for (i, (f, kept)) in candidates.iter().zip(kept).enumerate() {
            let Some(reader) = self.crate_of(f) else { continue };
            let (rr, text) = match (kept, fresh.remove(f.as_str())) {
                (Some(k), _) => (Parsed::Reads(k.to_vec()), ""),
                (None, Some((p, text))) => {
                    if let (Parsed::Reads(r), Some(at)) = (&p, at(i)) {
                        self.memo.keep_rust(at, reader, r.clone());
                    }
                    (p, text)
                }
                (None, None) => continue,
            };
            stats.rust_sources += 1;
            // The source reads something the extractor cannot follow: its crate is blind (ADR 0116 §2).
            if unresolved {
                for reference in blind_of(&rr, text) {
                    x.blind.push(Unresolved {
                        referrer: f.clone(),
                        node: None,
                        reference,
                        why: "a read the extractor cannot resolve (the test cache never reuses this crate unless it declares test-reads)"
                            .into(),
                    });
                }
            }
            let paths: BTreeSet<String> = match rr {
                Parsed::Reads(r) => {
                    let mut found = BTreeSet::new();
                    for r in r.into_iter().filter(|r| r.how != How::Blind) {
                        if exists(&r.path) {
                            found.insert(r.path);
                        } else if unresolved && r.how.required() {
                            x.unresolved.push(Unresolved {
                                referrer: f.clone(),
                                node: None,
                                reference: r.path,
                                why: "a required read (include*!, #[path]) of a path that is not tracked".into(),
                            });
                        }
                    }
                    found
                }
                Parsed::Fallback(_) => {
                    stats.syn_fallbacks += 1;
                    read_paths(f, text, reader, tracked)
                }
            };
            for p in paths {
                // A path of the reader's own crate is its own code already; any other path gets a data node owning exactly it (a
                // folder: every file under it), so the node that owns the file itself (a test file, a package) keeps its own
                // reach and the reader is reached too (review P1-3).
                if self.crate_of(&p) == Some(reader) {
                    continue;
                }
                let id = data_id(&p);
                if data.insert(p.clone()) {
                    let own = if tracked.contains(&p) { p.clone() } else { format!("{p}/") };
                    x.nodes.push(ModelNode::new(&id, NodeKind::Project, &[own.as_str()]));
                }
                x.edges.push(Edge::new(format!("crate:{reader}"), id, EdgeKind::Reads));
            }
        }
        Ok(())
    }

    /// The reads at the base revision, for the changed files the head no longer has (review P1-3: a deleted read target keeps its
    /// reader). One `git grep` and one bulk read at the base, only when something was deleted; a failed grep or read is an error
    /// (fail closed: the plan answers everything).
    pub fn base_reads(
        &self,
        base: &str,
        base_files: &BTreeSet<String>,
        read: &dyn BulkRead,
        deleted: &BTreeSet<String>,
    ) -> Result<Extracted, ExtractError> {
        let mut x = Extracted::default();
        if deleted.is_empty() {
            return Ok(x);
        }
        let candidates = self.read_candidates(Some(base), base_files, read).map_err(|e| ExtractError {
            extractor: "code",
            file: format!("git grep at {base}"),
            reason: e,
        })?;
        let mut stats = CodeStats::default();
        self.reads_of(&candidates, read, base_files, &mut x, &mut stats, false)?;
        // Keep only the data nodes that name a deleted file (or a folder holding one), owning exactly the deleted files.
        let keep: BTreeSet<String> = x
            .nodes
            .iter()
            .filter(|n| {
                n.files.iter().any(|f| {
                    deleted
                        .iter()
                        .any(|d| d == f || f.strip_suffix('/').is_some_and(|dir| d.starts_with(&format!("{dir}/"))))
                })
            })
            .map(|n| n.id.clone())
            .collect();
        x.nodes.retain(|n| keep.contains(&n.id));
        for n in &mut x.nodes {
            let owned: Vec<String> = deleted
                .iter()
                .filter(|d| {
                    n.files
                        .iter()
                        .any(|f| f == *d || f.strip_suffix('/').is_some_and(|dir| d.starts_with(&format!("{dir}/"))))
                })
                .cloned()
                .collect();
            n.files = owned;
        }
        x.edges.retain(|e| keep.contains(&e.to));
        Ok(x)
    }
}

/// [`rust_reads`] of each `(file, text, crate folder)`, in order, in as many threads as the standard library's own
/// `available_parallelism` says (no number of ours; the results do not depend on the
/// thread count). A worker that panicked is parsed again on this thread, so its panic surfaces here as it did before.
fn parse_all(sources: &[(&String, String, &str)]) -> Vec<Parsed> {
    let workers = std::thread::available_parallelism()
        // conformance: dropped-error — one worker does them all
        .map_or(1, std::num::NonZero::get)
        .min(crate::fan_out::one_per_item(sources.len()));
    let mut out: Vec<Option<Parsed>> = vec![None; sources.len()];
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers)
            .map(|w| {
                s.spawn(move || {
                    sources
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| i % workers == w)
                        .map(|(i, (f, text, dir))| (i, rust_reads(f, text, dir)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for h in handles {
            // conformance: dropped-error — what this worker did not parse is parsed again below
            for (i, p) in h.join().unwrap_or_default() {
                out[i] = Some(p);
            }
        }
    });
    out.into_iter()
        .zip(sources)
        .map(|(p, (f, text, dir))| p.unwrap_or_else(|| rust_reads(f, text, dir)))
        .collect()
}

/// The id of a data node: a file or folder read at build or test time from outside every crate.
pub fn data_id(path: &str) -> String {
    format!("data:{path}")
}

/// The test runner and target of a file, or `None` when it is no test file: a declared runner glob first, else the naming rule
/// (undeclared projects only).
fn test_target(f: &str, decls: &[TestDecl], npm: &Graph) -> Option<(String, String)> {
    let home = |runner: &str, project_dir: &str| -> (String, String) {
        match npm.node_of(f).filter(|_| runner == "vitest" || runner == "playwright") {
            Some(pkg) => (format!("{runner}:{pkg}"), pkg.to_string()),
            None => (format!("{runner}:{project_dir}"), project_dir.to_string()),
        }
    };
    let declared = decls
        .iter()
        .filter(|d| f.strip_prefix(d.dir.as_str()).is_some_and(|r| r.starts_with('/')))
        .max_by_key(|d| d.dir.len());
    // The runner comes from the contract, never from the path (review P1-2: paddock-e2e's selftest specs are Playwright); an
    // undeclared test file is no test file, so its change runs its project in full (never less than declared, §5).
    let d = declared?;
    d.runners
        .iter()
        .find(|(_, globs)| globs.iter().any(|g| glob::matches(g, f)))
        .map(|(runner, _)| home(runner, &d.dir))
}

/// The unresolved imports and unreadable files of an import walk, as unresolved references of their files (ADR 0117 §4, §14). A
/// computed `import()` of a file whose contract declares what it loads (`graph.reads`) becomes edges to those files instead.
fn unresolved_of(g: &ts::ImportGraph, x: &mut Extracted, dynamic: &BTreeMap<String, Vec<String>>, tracked: &BTreeSet<String>) {
    for (f, specs) in &g.unresolved {
        for s in specs {
            if s.contains("dynamic import")
                && let Some(globs) = dynamic.get(f)
            {
                let hits: Vec<&String> = tracked.iter().filter(|t| globs.iter().any(|gl| glob::matches(gl, t))).collect();
                if !hits.is_empty() {
                    for t in hits {
                        let id = data_id(t);
                        if !x.nodes.iter().any(|n| n.id == id) {
                            x.nodes.push(ModelNode::new(&id, NodeKind::Project, &[t.as_str()]));
                        }
                        for from in [format!("script:{f}"), format!("test:{f}")] {
                            x.edges.push(Edge::new(from, &id, EdgeKind::Imports));
                        }
                    }
                    continue;
                }
            }
            x.unresolved.push(Unresolved {
                referrer: f.clone(),
                node: None,
                reference: s.clone(),
                why: "an import that resolves to no tracked file".into(),
            });
        }
    }
    for (f, e) in &g.errors {
        x.unresolved.push(Unresolved {
            referrer: f.clone(),
            node: None,
            reference: "(the whole file)".into(),
            why: e.clone(),
        });
    }
}

impl Extractor for CodeExtractor {
    fn name(&self) -> &'static str {
        "code"
    }

    fn claims(&self) -> &[&'static str] {
        &[""]
    }

    fn extract(&self, files: &[String], read: &dyn BulkRead) -> Result<Extracted, ExtractError> {
        self.extract_with_stats(files, read).map(|(x, _)| x)
    }

    fn spawn_budget(&self, _: &[String]) -> usize {
        1
    }
}

impl CodeExtractor {
    /// [`Extractor::extract`] with what it measured.
    pub fn extract_with_stats(&self, files: &[String], read: &dyn BulkRead) -> Result<(Extracted, CodeStats), ExtractError> {
        let tracked: BTreeSet<String> = files.iter().cloned().collect();
        let mut x = Extracted::default();
        let mut stats = CodeStats::default();
        self.reads(&tracked, read, &mut x, &mut stats)?;

        // The resolver over the tracked files and the texts it reads itself (package manifests, TypeScript configs): one bulk read.
        let config_files: Vec<String> = files
            .iter()
            .filter(|f| ts::resolver_reads(f) && !f.contains("/node_modules/"))
            .cloned()
            .collect();
        let texts: BTreeMap<String, String> = texts_of("code", read, &config_files)?;
        let packages: BTreeMap<String, String> = self
            .npm
            .iter()
            .filter(|(_, n)| !n.name.is_empty())
            .map(|(d, n)| (n.name.clone(), d.to_string()))
            .collect();
        let resolver = ts::Resolver::new(&tracked, texts, packages);
        // The import walks read through this: a failed read is remembered and fails the extractor (fail closed) after the walk;
        // an absent file is `None` (an unresolved import).
        let failed: RefCell<Option<ExtractError>> = RefCell::new(None);
        let bulk = |paths: &[String]| -> Vec<Option<String>> {
            paths
                .iter()
                .zip(read.read_all(paths))
                .map(|(p, r)| match r {
                    Ok(t) => t,
                    Err(reason) => {
                        failed.borrow_mut().get_or_insert(ExtractError {
                            extractor: "code",
                            file: p.clone(),
                            reason,
                        });
                        None
                    }
                })
                .collect()
        };

        // The specifiers of each file; only one whose blob no earlier plan parsed is read.
        let parsed = |paths: &[String]| -> Vec<Option<ts::Parsed>> {
            let ids = read.ids(paths);
            let at = |i: usize| -> Option<At> { Some((paths[i].clone(), ids.as_ref()?.get(i)?.clone()?)) };
            let kept: Vec<Option<ts::Parsed>> = (0..paths.len()).map(|i| self.memo.script(&at(i)?)).collect();
            let new: Vec<String> = kept
                .iter()
                .zip(paths)
                .filter(|(k, _)| k.is_none())
                .map(|(_, p)| p.clone())
                .collect();
            let mut texts: BTreeMap<&String, Option<String>> = new.iter().zip(bulk(&new)).collect();
            kept.into_iter()
                .zip(paths)
                .enumerate()
                .map(|(i, (kept, p))| {
                    kept.or_else(|| {
                        let text = texts.remove(p).flatten()?;
                        Some(self.memo.parsed_script(at(i), ts::specifiers(p, &text)))
                    })
                })
                .collect()
        };

        // imports between JS scripts, transitively from the CI adapter's scripts
        let seeds: Vec<String> = self
            .scripts
            .iter()
            .filter(|s| ts::is_source(s) && tracked.contains(*s))
            .cloned()
            .collect();
        for s in &seeds {
            x.nodes.push(ModelNode::new(format!("script:{s}"), NodeKind::Script, &[s.as_str()]));
        }
        let g = ts::import_graph_of(&seeds, &resolver, &parsed, &|p| !p.contains("/node_modules/"));
        if let Some(e) = failed.borrow_mut().take() {
            return Err(e);
        }
        stats.parsed += g.edges.len() + g.errors.len();
        unresolved_of(&g, &mut x, &self.dynamic, &tracked);
        for (from, tos) in &g.edges {
            for t in tos {
                match t {
                    Target::File(to) => {
                        if !self.scripts.contains(to) {
                            x.nodes
                                .push(ModelNode::new(format!("script:{to}"), NodeKind::Script, &[to.as_str()]));
                        }
                        x.edges
                            .push(Edge::new(format!("script:{from}"), format!("script:{to}"), EdgeKind::Imports));
                    }
                    Target::Package(dir) => {
                        x.edges
                            .push(Edge::new(format!("script:{from}"), format!("npm:{dir}"), EdgeKind::Imports));
                    }
                    Target::External(_) | Target::Builtin => {}
                }
            }
        }

        // test files and their targets
        let mut specs: BTreeMap<String, (String, String)> = BTreeMap::new();
        for f in files.iter().filter(|f| !f.contains("/node_modules/")) {
            if let Some(t) = test_target(f, &self.tests, &self.npm) {
                specs.insert(f.clone(), t);
            }
        }
        for (f, (target, home)) in &specs {
            if !x.nodes.iter().any(|n| &n.id == target) {
                x.nodes.push(ModelNode::new(target, NodeKind::TestTarget, &[]).with_home(home));
            }
            x.nodes
                .push(ModelNode::new(format!("test:{f}"), NodeKind::TestFile, &[f.as_str()]).with_home(home));
            x.edges.push(Edge::new(target, format!("test:{f}"), EdgeKind::Tests));
        }
        // imports among a project's test files: spec to spec (review P1-2) and spec to its declared helpers
        for d in &self.tests {
            let mine: Vec<String> = specs
                .keys()
                .filter(|f| f.strip_prefix(d.dir.as_str()).is_some_and(|r| r.starts_with('/')) && ts::is_source(f))
                .cloned()
                .collect();
            let helper = |p: &str| d.helpers.iter().any(|h| glob::matches(h, p)) && !specs.contains_key(p);
            let g = ts::import_graph_of(&mine, &resolver, &parsed, &|p| helper(p));
            if let Some(e) = failed.borrow_mut().take() {
                return Err(e);
            }
            stats.parsed += g.edges.len() + g.errors.len();
            if !g.unresolved.is_empty() || !g.errors.is_empty() {
                stats.unprovable.insert(d.project.clone());
                unresolved_of(&g, &mut x, &self.dynamic, &tracked);
                continue;
            }
            for (from, tos) in &g.edges {
                for to in tos.iter().filter_map(|t| match t {
                    Target::File(p) if helper(p) || specs.contains_key(p) => Some(p),
                    _ => None,
                }) {
                    if !specs.contains_key(to) {
                        x.nodes
                            .push(ModelNode::new(format!("test:{to}"), NodeKind::TestFile, &[to.as_str()]).with_home(&d.dir));
                    }
                    x.edges
                        .push(Edge::new(format!("test:{from}"), format!("test:{to}"), EdgeKind::Imports));
                }
            }
        }
        x.nodes.sort_by(|a, b| a.id.cmp(&b.id));
        x.nodes.dedup_by(|a, b| a.id == b.id);
        Ok((x, stats))
    }
}

#[cfg(test)]
mod tests;
