//! `./dev check run`: the host of Paddock's repository checks in Rust (RT-5, ADR 0022's conformance rules engine). It runs the
//! checks ported so far ([`c39`], [`c53`], [`c120`]) over a tree, with
//!
//! - findings and a report JSON in the shape of `conformance/src/report.mjs`'s result (`app`, `checks`, `findings`, `waived`,
//!   `errors`, `warnings`), so the conformance job can merge or diff the two hosts, plus `runs`, the run records;
//! - expiring waivers from `paddock.waivers.toml` ([`waivers`], the semantics of `util/waivers.mjs`);
//! - shrink-only baselines by text ([`baseline`]), for the checks that keep one (C71 later);
//! - `--only` (ids), `--files` (per-file scope, for `push-gate`) and `--json`;
//! - a run record per check ([`record`]): ran, completed, precondition, control, probe count, scope and OS, so `not measured` is
//!   told from `clean` (ER-33). A check whose control fails or which read nothing on a whole-tree run is an error no waiver covers.
//!
//! A check is `Sync` from the start: the host runs the checks on several threads over one `Ctx`, so a check keeps no `Rc`, `Cell` or
//! `RefCell` of its own across `run` (a per-run cache goes through `Ctx` or a lock); a file it needs is read with `Ctx::read_needed`.
//!
//! Shadow running: until the JavaScript host drops C39 and C53 (RT-5 retirement), both run in the conformance job and
//! `tests/it/check.rs` diffs them on the tree and on `tests/fixtures/check`. The wiring is listed in the RT-5 hand-off, not done here.

pub mod allow_list;
pub mod baseline;
pub mod baseline_tool;
pub mod c53_liveness;
pub mod c53_parents;
pub mod config;
pub mod conformance;
pub mod finding;
pub mod growth_approval;
pub mod inline_waiver;
pub mod jsre;
pub mod lex;
pub mod lists;
pub mod mask;
pub mod outcome;
pub mod record;
pub mod report;
pub mod scan;
pub mod site_baseline;
pub mod tree;
pub mod util;
pub mod waivers;

// The registry and the `pub mod c<n>;` lines are written by build.rs from the file names `src/check/c<n>.rs` (user decision, 2026-11-28:
// each check declares itself once, in its own `impl Check`, and the lists are generated, ER-40). A new check is one new file whose unit
// struct `C<n>` implements [`Check`]; nothing here names it. The registry is in id order (the order of `conformance/src/checks/index.mjs`).
include!(concat!(env!("OUT_DIR"), "/check_registry.rs"));

use config::Config;
use finding::{Finding, Severity, Waived};
use outcome::Outcome;
use paddock_cli::{CliError, Exit, Report};
use record::{Precondition, RunRecord, Scope};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::OnceLock;
use tree::Tree;

thread_local! {
    /// The inputs the check running on this thread could not read ([`Ctx::read_needed`]); the host empties it around each check.
    static UNREAD: std::cell::RefCell<Vec<outcome::NotMeasured>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// What a check sees: the tree, narrowed to the run's files, and the run's inputs.
pub struct Ctx<'a> {
    tree: &'a Tree,
    scoped: Arc<Vec<String>>,
    /// The files git tracks, or `None` when every file counts (a tree of memory, a folder that is not a work tree).
    tracked: Option<Arc<HashSet<String>>>,
    files: OnceLock<Arc<Vec<String>>>,
    tree_files: OnceLock<Arc<Vec<String>>>,
    base_ref: Option<String>,
    config: &'a Config,
    scope: Option<String>,
    today: String,
    ci: bool,
    stage: paddock_approvals::Stage,
    workflows: OnceLock<(Arc<Vec<util::workflows::Workflow>>, Vec<outcome::NotMeasured>)>,
    renames: OnceLock<Arc<baseline::Renames>>,
    moves: OnceLock<Result<Arc<Vec<crate::git::Moved>>, String>>,
}

impl<'a> Ctx<'a> {
    /// A context over `tree` for the files `scoped`, with the run's config, `--scope` and today's date.
    pub fn new(
        tree: &'a Tree,
        scoped: Arc<Vec<String>>,
        base_ref: Option<String>,
        config: &'a Config,
        scope: Option<String>,
        today: String,
    ) -> Ctx<'a> {
        Ctx {
            tree,
            scoped,
            tracked: None,
            files: OnceLock::new(),
            tree_files: OnceLock::new(),
            base_ref,
            config,
            scope,
            today,
            ci: false,
            stage: paddock_approvals::Stage::Landing,
            workflows: OnceLock::new(),
            renames: OnceLock::new(),
            moves: OnceLock::new(),
        }
    }

    /// Marks the run a CI run: a growth check whose target ref cannot be seen is then a not-measured error ([`baseline::unmeasured_finding`]).
    pub fn with_ci(mut self, ci: bool) -> Ctx<'a> {
        self.ci = ci;
        self
    }

    /// Where the run is ([`paddock_approvals::Stage`]): what a missing approval counts as. Landing (the strictest) unless the caller says.
    pub fn with_stage(mut self, stage: paddock_approvals::Stage) -> Ctx<'a> {
        self.stage = stage;
        self
    }

    /// The stage of this run.
    pub fn stage(&self) -> paddock_approvals::Stage {
        self.stage
    }

    /// Whether this is a CI run.
    pub fn in_ci(&self) -> bool {
        self.ci
    }

    /// The files git tracks, which the run looks at: the checks read this list, so a file a machine adds to its checkout and git ignores
    /// (a CI host's `.cargo/ci.toml` names that machine's disk, nightly 9555) is not judged. Sorted. A `--files` run also reads the files
    /// it names, tracked or not. A check whose input is a file git does not track asks [`Ctx::files_on_disk`].
    pub fn files(&self) -> Arc<Vec<String>> {
        self.files.get_or_init(|| self.tracked_of(&self.scoped)).clone()
    }

    /// The files this run looks at on disk, tracked or not (the walk's list: ignored and untracked files too). Only a check whose input is
    /// such a file asks for it, by this name.
    pub fn files_on_disk(&self) -> Arc<Vec<String>> {
        self.scoped.clone()
    }

    /// `list` narrowed to the tracked files.
    fn tracked_of(&self, list: &Arc<Vec<String>>) -> Arc<Vec<String>> {
        match &self.tracked {
            None => list.clone(),
            Some(t) => Arc::new(list.iter().filter(|f| t.contains(f.as_str())).cloned().collect()),
        }
    }

    /// Marks the files git tracks (`git ls-files`, plus the files a `--files` run names): [`Ctx::files`] and [`Ctx::tree_files`] then hold
    /// only those.
    #[must_use]
    pub fn with_tracked(mut self, tracked: HashSet<String>) -> Ctx<'a> {
        self.tracked = Some(Arc::new(tracked));
        self
    }

    /// The ref a baseline's growth is measured against: the run's own, else `PADDOCK_BASE_REF`, else `origin/main`.
    pub fn base_ref(&self) -> String {
        baseline::target_ref(self.base_ref.as_deref())
    }

    /// Whether the tree is made of memory (a positive control): nothing may reach for git or the file system through it.
    pub fn is_in_memory(&self) -> bool {
        self.tree.is_in_memory()
    }

    /// The tree's root folder. An in-memory tree (a check's control) has none: asking for it panics, so a control that would run git
    /// or read the file system fails loudly (the host's `control_holds` turns the panic into a failed control) instead of reading
    /// whatever repository the process happens to be in.
    #[allow(clippy::panic)]
    pub fn root(&self) -> &std::path::Path {
        assert!(
            !self.tree.is_in_memory(),
            "an in-memory tree has no root: a control must not run git or read the file system"
        );
        self.tree.root()
    }

    /// Every tracked file of the tree, whatever the scope (for a precondition): [`Ctx::files`] without the run's narrowing.
    pub fn tree_files(&self) -> Arc<Vec<String>> {
        self.tree_files.get_or_init(|| self.tracked_of(&self.tree.files())).clone()
    }

    /// A file's text, or `None` when it cannot be read. A file the commit has and a sparse checkout left out is also `None`, and is
    /// remembered as not measured ([`Ctx::checkout_gap`]): a check cannot take it for absent.
    pub fn read(&self, rel: &str) -> Option<Arc<String>> {
        let text = self.tree.read(rel);
        if text.is_none() {
            self.checkout_gap(rel);
        }
        text
    }

    /// Whether `rel` is in this commit but not checked out here (a sparse checkout). When it is, the host remembers it for the check
    /// running on this thread: its run is `not measured` ("not checked out", an error no waiver covers), never a pass. [`Ctx::read`],
    /// [`Ctx::read_needed`] and [`Ctx::exists`] ask it on a miss; a check that would report the path as dead or absent asks it too, so it
    /// does not report what it could not see.
    pub fn checkout_gap(&self, rel: &str) -> bool {
        let gap = self.tree.checkout_gap(rel);
        if gap {
            let nm = outcome::NotMeasured::not_checked_out(rel);
            UNREAD.with(|u| {
                let mut u = u.borrow_mut();
                if !u.contains(&nm) {
                    u.push(nm);
                }
            });
        }
        gap
    }

    /// The text of a file the check needs. A file that cannot be read is a [`outcome::NotMeasured`] the host remembers for this check:
    /// whatever the check returns next, its run is `not measured` (an error no waiver covers), never a pass. Read what a verdict depends
    /// on through this, and what is optional through [`Ctx::read`].
    pub fn read_needed(&self, rel: &str) -> Result<Arc<String>, outcome::NotMeasured> {
        self.read(rel).ok_or_else(|| {
            if self.tree.checkout_gap(rel) {
                return outcome::NotMeasured::not_checked_out(rel);
            }
            let missing = outcome::NotMeasured::unreadable(rel);
            UNREAD.with(|u| u.borrow_mut().push(missing.clone()));
            missing
        })
    }

    /// Whether the path exists in the tree.
    pub fn exists(&self, rel: &str) -> bool {
        let there = self.tree.exists(rel);
        if !there {
            self.checkout_gap(rel);
        }
        there
    }

    /// Whether the path is a folder of the tree.
    pub fn is_dir(&self, rel: &str) -> bool {
        self.tree.is_dir(rel)
    }

    /// The run's config (`paddock.conformance.json` over the defaults, the app name).
    pub fn config(&self) -> &Config {
        self.config
    }

    /// `--scope apps/<app>` (C99), if given.
    pub fn scope(&self) -> Option<&str> {
        self.scope.as_deref()
    }

    /// Today, `YYYY-MM-DD` (UTC).
    pub fn today(&self) -> &str {
        &self.today
    }

    /// The files git sees renamed between the run's merge base and the tree (old path to new), read once; empty for a tree in memory, a
    /// folder that is no work tree, or a target git cannot resolve (a register then gets no help: the stricter reading, never a pass).
    pub fn renames(&self) -> Arc<baseline::Renames> {
        self.renames
            .get_or_init(|| {
                if self.is_in_memory() || !baseline::is_work_tree(self.root()) {
                    return Arc::new(baseline::Renames::new());
                }
                Arc::new(
                    baseline::merge_base(self.root(), &self.base_ref())
                        .map(|b| baseline::renames(self.root(), &b))
                        .unwrap_or_default(),
                )
            })
            .clone()
    }

    /// The files git sees renamed or deleted between the run's merge base and the tree, read once through the shared reader
    /// ([`crate::git::Git::moves`]), or why that could not be read (an in-memory tree, a folder that is no work tree, a target git cannot
    /// resolve): a check that needs the list reports "not measured" then, never an empty answer (ER-33).
    pub fn moves(&self) -> Result<Arc<Vec<crate::git::Moved>>, String> {
        self.moves
            .get_or_init(|| {
                if self.is_in_memory() || !baseline::is_work_tree(self.root()) {
                    return Err("the folder is not a git work tree".to_string());
                }
                let base = baseline::merge_base(self.root(), &self.base_ref())
                    .map_err(|(msg, why)| format!("no merge base with {}: {} {}", self.base_ref(), msg, why.trim()))?;
                crate::git::Git::new(self.root())
                    .moves(&[&base])
                    .map(Arc::new)
                    .map_err(|e| e.to_string())
            })
            .clone()
    }

    /// The workflow files (`<workflowsDir>/*.yml|yaml`) with their jobs and steps, read once.
    pub fn workflows(&self) -> Arc<Vec<util::workflows::Workflow>> {
        let (list, unread) = self.workflows.get_or_init(|| {
            let dir = format!("{}/", self.config.str("workflowsDir"));
            let mut unread = Vec::new();
            let list = self
                .tree
                .files()
                .iter()
                .filter(|f| f.starts_with(&dir) && (f.ends_with(".yml") || f.ends_with(".yaml")))
                .map(|f| {
                    // A listed workflow that cannot be read is not an empty one: every check that uses the list is not measured.
                    let text = match self.tree.read(f) {
                        Some(t) => t.to_string(),
                        None => {
                            unread.push(outcome::NotMeasured::unreadable(f));
                            String::new()
                        }
                    };
                    util::workflows::read(f, &text)
                })
                .collect();
            (Arc::new(list), unread)
        });
        for u in unread {
            UNREAD.with(|r| r.borrow_mut().push(u.clone()));
        }
        list.clone()
    }
}

/// What a check returns to the host.
pub struct CheckOutput {
    /// The findings, before waivers.
    pub findings: Vec<Finding>,
    /// How many things it looked at.
    pub probes: usize,
    /// It read everything it meant to.
    pub completed: bool,
    /// What its input had to be.
    pub precondition: Precondition,
}

impl CheckOutput {
    /// A check that does not apply to this run (a check that judges the Paddock repository only): no findings, and no error for having
    /// looked at nothing. It counts as one probe so the host does not call the run empty; the precondition says why it is empty.
    pub fn not_applicable(why: &str) -> CheckOutput {
        CheckOutput {
            findings: Vec::new(),
            probes: 1,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("not applicable: {why}"),
            },
        }
    }

    /// The answer of a check that could not read everything it meant to (ER-33): the findings it did reach stay, but the run is not
    /// complete and its precondition is not met, so the host reports "not measured", never a pass. `unread` names the files it could not
    /// read; none leaves the output as it is.
    #[must_use]
    pub fn unless_unread(self, unread: &[String]) -> CheckOutput {
        if unread.is_empty() {
            return self;
        }
        let mut names: Vec<&str> = unread.iter().map(String::as_str).collect();
        names.sort_unstable();
        names.dedup();
        let shown: Vec<&str> = names.iter().take(5).copied().collect();
        self.not_measured(format!(
            "{} listed file(s) could not be read ({}{}); next step: fix their access and run again",
            names.len(),
            shown.join(", "),
            if names.len() > shown.len() { ", ..." } else { "" }
        ))
    }

    /// The findings stay, the run is not complete and its precondition is not met with `detail` (the cause and the next step): the
    /// host reports "not measured" (ER-33).
    #[must_use]
    pub fn not_measured(mut self, detail: String) -> CheckOutput {
        self.completed = false;
        self.precondition = Precondition { met: false, detail };
        self
    }
}

/// A check's positive control (ER-33): a small tree and the findings the check must report on it, as `(file, line)`. The host runs
/// the check itself over it, so the prefilters and the file loop are exercised, not only the scanner.
pub struct Control {
    /// `(path, text)` of the control tree: at least one site that must be found, one that must not, and a path the check skips.
    pub files: Vec<(&'static str, &'static str)>,
    /// The findings the check must report, sorted.
    pub expect: Vec<(&'static str, usize)>,
}

/// A repository check.
pub trait Check: Sync {
    /// `C39`.
    fn id(&self) -> &'static str;
    /// The rule it enforces.
    fn rule(&self) -> u32;
    /// A short title.
    fn title(&self) -> &'static str;
    /// Runs over the context.
    fn run(&self, ctx: &Ctx) -> CheckOutput;
    /// The file of this check's own source, `tools/paddock-dev/src/check/c<n>.rs`.
    fn own_source(&self) -> String {
        format!("tools/paddock-dev/src/check/{}.rs", self.id().to_ascii_lowercase())
    }
    /// Whether the engine leaves out the findings the check makes in [`Check::own_source`]. A check whose source names the very patterns
    /// it reports (a table of command names, a lexer's tokens) says so here, once, instead of an inline waiver at each name; the engine
    /// counts what it left out in the run's record. Off by default: a check that reports its own file on purpose (C183's registers) keeps it.
    fn own_source_is_not_judged(&self) -> bool {
        false
    }
    /// Its positive control.
    fn control(&self) -> Control;
    /// The settings its positive control runs with, over the bare defaults (a check that is off unless the repository opts in names the
    /// opt-in here, so its control can see what it is built to see).
    fn control_config(&self) -> Vec<(&'static str, serde_json::Value)> {
        Vec::new()
    }
    /// Where it runs: the repository root, the apps, or both (`scope` of `listChecks`).
    fn scope(&self) -> CheckScope {
        CheckScope::Both
    }
    /// Whether its findings can fail a run (`mode` of `listChecks`).
    fn mode(&self) -> Mode {
        Mode::Gate
    }
    /// What an app needs for the check to apply (`needs` of `listChecks`).
    fn needs(&self) -> Needs {
        Needs::All
    }
    /// Whether the check was ported from the JavaScript host or written in Rust from the start. A [`Origin::BornInRust`] check has no
    /// JavaScript answers to be held to (`tests/it/check_engine.rs` asks for its own `tests/it/check_c<n>.rs` instead), and may have no
    /// JavaScript module.
    fn origin(&self) -> Origin {
        Origin::Ported
    }
    /// The allow list the check reads through [`allow_list::read`] (`allowList` of the JavaScript check), if any: the same `Spec` its
    /// `run` passes to the reader, so the error-path parity tests (`tests/it/check_allow_list.rs`) run for every check that names one.
    fn allow_list(&self) -> Option<&'static allow_list::Spec> {
        None
    }
}

/// Where a check runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckScope {
    /// The repository root only.
    Root,
    /// Apps only.
    Apps,
    /// Both.
    Both,
}

impl CheckScope {
    /// The name in `list --json`.
    pub fn name(self) -> &'static str {
        match self {
            CheckScope::Root => "root",
            CheckScope::Apps => "apps",
            CheckScope::Both => "both",
        }
    }
}

/// Whether a check's findings can fail a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Errors fail the run.
    Gate,
    /// Reported only (warnings; `--strict` makes them fail).
    ReportOnly,
}

impl Mode {
    /// The name in `list --json`.
    pub fn name(self) -> &'static str {
        match self {
            Mode::Gate => "gate",
            Mode::ReportOnly => "report-only",
        }
    }
}

/// Where a check came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Ported from the JavaScript host: parity tests hold it to the JavaScript answers.
    Ported,
    /// Written in Rust from the start (`conformance/README.md` lists it as such).
    BornInRust,
}

impl Origin {
    /// The name in the README's list of Rust checks.
    pub fn name(self) -> &'static str {
        match self {
            Origin::Ported => "ported",
            Origin::BornInRust => "born in Rust",
        }
    }
}

/// What an app needs for a check to apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Needs {
    /// Nothing.
    All,
    /// A Rust workspace.
    Rust,
    /// A UI.
    Ui,
}

impl Needs {
    /// The name in `list --json`.
    pub fn name(self) -> &'static str {
        match self {
            Needs::All => "all",
            Needs::Rust => "rust",
            Needs::Ui => "ui",
        }
    }
}

/// The inputs of a run.
pub struct RunOptions {
    /// The repository root.
    pub root: PathBuf,
    /// The run's config: the app name in the report (`paddock` for the monorepo itself) and the keys of `paddock.conformance.json`.
    pub config: Config,
    /// `--scope apps/<app>` (C99), or none.
    pub scope: Option<String>,
    /// Only these check ids (upper case), or all.
    pub only: Option<Vec<String>>,
    /// Only these files (repository-relative, POSIX), or the whole tree.
    pub files: Option<Vec<String>>,
    /// Today, `YYYY-MM-DD` (UTC), for waiver expiry.
    pub today: String,
    /// The ref baselines are compared with (tests pin it); `None` reads `PADDOCK_BASE_REF`, then `origin/main`.
    pub base_ref: Option<String>,
    /// Whether this is a CI run (`None` reads `CI`, `GITEA_ACTIONS` and `GITHUB_ACTIONS`): a target that cannot be seen is then a
    /// not-measured error, not a warning ([`baseline::unmeasured_finding`]). Tests pin it.
    pub ci: Option<bool>,
}

/// The result of a run.
pub struct RunResult {
    /// The app name.
    pub app: String,
    /// The ids that ran.
    pub checks: Vec<String>,
    /// Kept findings, including the waiver engine's.
    pub findings: Vec<Finding>,
    /// Findings a waiver covered.
    pub waived: Vec<Waived>,
    /// The run records, one per check that ran.
    pub runs: Vec<RunEntry>,
    /// `--files` entries the tree does not have (a deleted file is fine; a typo is not), as given.
    pub unknown_files: Vec<String>,
}

/// A run record with the number of findings the check produced before and after waivers.
pub struct RunEntry {
    /// The record.
    pub record: RunRecord,
    /// Findings before waivers.
    pub raw: usize,
    /// Findings left after waivers (the unwaivable ones included).
    pub kept: usize,
}

impl RunResult {
    /// Findings of severity error.
    pub fn errors(&self) -> usize {
        self.findings.iter().filter(|f| f.severity == Severity::Error).count()
    }

    /// Findings of severity warn.
    pub fn warnings(&self) -> usize {
        self.findings.iter().filter(|f| f.severity == Severity::Warn).count()
    }

    /// The report JSON: the JavaScript host's shape, then `runs`.
    pub fn json(&self) -> Value {
        json!({
            "app": self.app,
            "checks": self.checks,
            "findings": self.findings.iter().map(Finding::json).collect::<Vec<_>>(),
            "waived": self.waived.iter().map(Waived::json).collect::<Vec<_>>(),
            "errors": self.errors(),
            "warnings": self.warnings(),
            "runs": self.runs.iter().map(|e| e.record.json(e.raw, e.kept)).collect::<Vec<_>>(),
            "unknownFiles": self.unknown_files,
        })
    }

    /// The log: one `::error` annotation and one plain line per finding (as `formatText` of the JavaScript host), the waived ones,
    /// the run records and the summary.
    pub fn text(&self) -> String {
        let mut out = Vec::new();
        let where_ = |f: &Finding| {
            if f.file.is_empty() {
                "-".to_string()
            } else {
                format!("{}:{}", f.file, f.line)
            }
        };
        for f in &self.findings {
            let level = if f.severity == Severity::Error { "::error" } else { "::warning" };
            out.push(format!(
                "{level} file={},line={}::{} (rule {}) {} Fix: {}",
                f.file, f.line, f.check, f.rule, f.message, f.fix
            ));
            out.push(format!(
                "{:<5} {} {}  {}\n        fix: {}",
                f.severity.name(),
                f.check,
                where_(f),
                f.message,
                f.fix
            ));
        }
        for w in &self.waived {
            out.push(format!(
                "waived {} {}  {} (until {}: {})",
                w.finding.check,
                where_(&w.finding),
                w.finding.message,
                w.expires,
                w.reason
            ));
        }
        if !self.unknown_files.is_empty() {
            out.push(format!(
                "::warning::--files names {} file(s) the tree does not have: {}. A deleted file is fine; a typo narrows the run silently.",
                self.unknown_files.len(),
                self.unknown_files.join(", ")
            ));
        }
        for e in &self.runs {
            let (r, kept) = (&e.record, e.kept);
            out.push(format!(
                "run {}: {} (ran {}, completed {}, precondition {}, control {}, probes {}, scope {}, os {}, raw findings {}, kept {})",
                r.check,
                r.status(kept > 0).name(),
                r.ran,
                r.completed,
                if r.precondition.met { "met" } else { "NOT met" },
                r.control,
                r.probes,
                r.scope.name(),
                r.os,
                e.raw,
                kept
            ));
        }
        out.push(format!(
            "{}: {} checks, {} errors, {} warnings, {} waived",
            self.app,
            self.checks.len(),
            self.errors(),
            self.warnings(),
            self.waived.len()
        ));
        out.join("\n")
    }
}

/// A run that cannot start: an id no check has.
#[derive(Debug, PartialEq, Eq)]
pub struct UnknownCheck(pub Vec<String>);

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".into())
}

/// How many checks run at once: `PADDOCK_CHECK_THREADS` when set, else 2 inside a gate row (`THROTTLE_ROW`: the row's siblings
/// already run in parallel, ER-48), else the cores minus one, at most 8 (checks are CPU work, ER-20); never more than the jobs.
fn check_threads(jobs: usize) -> usize {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    threads_for(&|k| std::env::var(k).ok().filter(|v| !v.is_empty()), cores, jobs)
}

/// [`check_threads`] on a given environment and core count.
fn threads_for(env: &dyn Fn(&str) -> Option<String>, cores: usize, jobs: usize) -> usize {
    let set = env("PADDOCK_CHECK_THREADS")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n >= 1);
    let cap = set.unwrap_or_else(|| {
        if env("THROTTLE_ROW").is_some() {
            2
        } else {
            cores.saturating_sub(1).clamp(1, 8)
        }
    });
    cap.min(jobs).max(1)
}

/// `f` over `items` on up to `threads` threads, the results in the order of `items`. A thread takes the next unclaimed item, so a long
/// check does not hold up the short ones behind it. The threads have the stack of the main one: the checks parse source text.
fn parallel_map<T: Sync, R: Send>(items: &[T], threads: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    if threads <= 1 || items.len() <= 1 {
        return items.iter().map(&f).collect();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let slots: Vec<std::sync::Mutex<Option<R>>> = items.iter().map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for n in 0..threads {
            let worker = || loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(item) = items.get(i) else { break };
                let r = f(item);
                *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            };
            // A thread that cannot start leaves its share to the others (the sequential fallback below finishes any item left).
            let _ = std::thread::Builder::new()
                .name(format!("check-{n}"))
                .stack_size(8 << 20)
                .spawn_scoped(scope, worker);
        }
    });
    items
        .iter()
        .zip(slots)
        .map(|(item, slot)| slot.into_inner().unwrap_or_else(|e| e.into_inner()).unwrap_or_else(|| f(item)))
        .collect()
}

/// Runs the check over its own control tree: it must report exactly the expected findings, read at least one file and complete.
fn control_holds(check: &dyn Check) -> bool {
    let c = check.control();
    let tree = Tree::in_memory(&c.files);
    let config = check
        .control_config()
        .into_iter()
        .fold(Config::bare("paddock"), |c, (k, v)| c.with(k, v));
    let ctx = Ctx::new(&tree, tree.files(), None, &config, None, String::new());
    let Ok(out) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check.run(&ctx))) else {
        return false;
    };
    let own = check.own_source();
    let leave_out = check.own_source_is_not_judged();
    let mut got: Vec<(String, usize)> = out
        .findings
        .iter()
        .filter(|f| !(leave_out && f.file == own) || f.unwaivable)
        .filter(|f| f.inline_waiver.is_none() || f.unwaivable)
        .map(|f| (f.file.clone(), f.line))
        .collect();
    got.sort();
    let mut want: Vec<(String, usize)> = c.expect.iter().map(|(f, l)| (f.to_string(), *l)).collect();
    want.sort();
    out.completed && out.precondition.met && out.probes > 0 && got == want
}

/// What a run is: the monorepo's own root, or an app (or a fixture) checked as its own tree. The app name `paddock` is the root
/// ([`Config::app`], the same name the report carries).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RunKind {
    /// Paddock's own root: only the checks whose scope is [`CheckScope::Root`] or [`CheckScope::Both`] run.
    Root,
    /// An app or any other tree.
    App,
}

impl RunKind {
    /// The kind of the run `config` describes.
    pub fn of(config: &Config) -> RunKind {
        if config.app() == "paddock" { RunKind::Root } else { RunKind::App }
    }
}

/// The checks `conformance.skip` of the Paddock contract names, with their reasons (config key `skip`, an object of id to reason; the
/// host reads it from `conformance/paddock.ci.json` for the root run).
fn skipped_by_config(config: &Config) -> std::collections::BTreeMap<String, String> {
    config
        .get("skip")
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(id, why)| (id.clone(), why.as_str().unwrap_or("").to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// Why the engine leaves `check` out of a run, or `None` when it runs: the one place that applies a check's declared `scope` and the
/// contract's `skip` to the Rust host (a check no longer returns "not applicable" for where it runs).
fn excluded(check: &dyn Check, kind: RunKind, skipped: &std::collections::BTreeMap<String, String>) -> Option<String> {
    if let Some(why) = skipped.get(check.id()) {
        return Some(format!("skipped here (conformance.skip): {why}"));
    }
    if kind == RunKind::Root && check.scope() == CheckScope::Apps {
        return Some("an apps check does not run on Paddock's own root (its scope is `apps`)".to_string());
    }
    None
}

/// Runs the selected checks of `registry` over the tree. A check that panics, did not complete, failed its control, had no
/// precondition or looked at nothing adds an error no waiver covers, whatever else it found; waivers are applied last.
pub fn run_checks(opts: &RunOptions, registry: &[Box<dyn Check>]) -> Result<RunResult, UnknownCheck> {
    run_checks_at(opts, registry, paddock_approvals::Stage::Landing)
}

/// [`run_checks`] at `stage`: what a missing approval of a growth check counts as ([`paddock_approvals::severity`]).
pub fn run_checks_at(opts: &RunOptions, registry: &[Box<dyn Check>], stage: paddock_approvals::Stage) -> Result<RunResult, UnknownCheck> {
    run_checks_in_at(&Tree::open(&opts.root), opts, registry, stage)
}

/// [`run_checks`] over a tree the caller opened (a test passes one that reports a listing error).
pub fn run_checks_in(tree: &Tree, opts: &RunOptions, registry: &[Box<dyn Check>]) -> Result<RunResult, UnknownCheck> {
    run_checks_in_at(tree, opts, registry, paddock_approvals::Stage::Landing)
}

/// [`run_checks_in`] at `stage`.
pub fn run_checks_in_at(
    tree: &Tree,
    opts: &RunOptions,
    registry: &[Box<dyn Check>],
    stage: paddock_approvals::Stage,
) -> Result<RunResult, UnknownCheck> {
    run_checks_with_threads(tree, opts, registry, stage, None)
}

/// [`run_checks_in_at`] on `threads` threads (`None`: [`check_threads`]); the report is the same for every count (a test compares).
pub fn run_checks_with_threads(
    tree: &Tree,
    opts: &RunOptions,
    registry: &[Box<dyn Check>],
    stage: paddock_approvals::Stage,
    threads: Option<usize>,
) -> Result<RunResult, UnknownCheck> {
    let only = opts.only.clone().unwrap_or_default();
    let unknown: Vec<String> = only
        .iter()
        .filter(|id| !registry.iter().any(|c| c.id() == id.as_str()))
        .cloned()
        .collect();
    if !unknown.is_empty() {
        return Err(UnknownCheck(unknown));
    }
    let selected: Vec<&Box<dyn Check>> = registry
        .iter()
        .filter(|c| opts.only.is_none() || only.iter().any(|id| id == c.id()))
        .collect();
    let (scoped, scope, unknown_files) = match &opts.files {
        None => (tree.files(), Scope::Root, Vec::new()),
        Some(wanted) => {
            let norm = |f: &str| f.replace('\\', "/").trim_start_matches("./").to_string();
            let set: BTreeSet<String> = wanted.iter().map(|f| norm(f)).collect();
            let known: Vec<String> = tree.files().iter().filter(|f| set.contains(f.as_str())).cloned().collect();
            let unknown: Vec<String> = wanted.iter().filter(|f| !known.contains(&norm(f))).cloned().collect();
            (Arc::new(known.clone()), Scope::Files(known), unknown)
        }
    };
    let ctx = Ctx::new(
        tree,
        scoped.clone(),
        opts.base_ref.clone(),
        &opts.config,
        opts.scope.clone(),
        opts.today.clone(),
    )
    .with_ci(opts.ci.unwrap_or_else(|| baseline::is_ci(&|k| std::env::var(k).ok())))
    .with_stage(stage);
    let mut findings: Vec<Finding> = Vec::new();
    let ctx = if tree.is_in_memory() || !baseline::is_work_tree(tree.root()) {
        ctx
    } else {
        match baseline::git(tree.root(), &["ls-files", "-z"]) {
            Ok(out) => {
                let mut tracked: HashSet<String> = out.split('\0').map(str::to_string).collect();
                tracked.extend(scoped.iter().filter(|_| opts.files.is_some()).cloned());
                ctx.with_tracked(tracked)
            }
            // Not held (ER-33): no list, so no check reads the files of a tree it cannot tell from a machine's own.
            Err((cmd, why)) => {
                findings.push(
                    Finding::error(
                        "FILES",
                        0,
                        ".",
                        1,
                        format!("not measured: {cmd} failed ({}), so the tracked files cannot be listed", why.trim()),
                        "Run it in the repository's work tree and fix what git says.",
                    )
                    .unwaivable()
                    .with_outcome(Outcome::NotMeasured),
                );
                ctx.with_tracked(HashSet::new())
            }
        }
    };

    findings.extend(unknown_files.iter().map(|f| {
        Finding::warn(
            "FILES",
            0,
            f,
            1,
            "--files names a file the tree does not have (a deleted file is fine; a typo narrows the run silently)",
            "Fix the path, or drop it if the file was deleted.",
        )
    }));
    let mut runs = Vec::new();
    let mut inline_waived: Vec<Waived> = Vec::new();
    let kind = RunKind::of(&opts.config);
    let skipped = skipped_by_config(&opts.config);
    // The checks run at once over the one tree and context (ER-20), their results kept in the order of `selected`, so the report is
    // what a sequential run would print. `unlisted` is read after the first listing, which `tree.files()` above has made.
    let outcomes = parallel_map(
        &selected,
        threads.map_or_else(|| check_threads(selected.len()), |n| n.max(1)),
        |check| {
            UNREAD.with(|u| u.borrow_mut().clear());
            let attempt = match excluded(check.as_ref(), kind, &skipped) {
                // Not run, and said so: a check the engine leaves out answers "not applicable" with its reason, never silence (ER-33).
                Some(why) => Ok(CheckOutput::not_applicable(&why)),
                None => std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check.run(&ctx))).map_err(|p| panic_text(p.as_ref())),
            };
            let unread = UNREAD.with(|u| std::mem::take(&mut *u.borrow_mut()));
            (attempt, control_holds(check.as_ref()), unread)
        },
    );
    lex::rust::forget_memo();
    for (check, (attempt, control, unread)) in selected.iter().zip(outcomes) {
        let mut record = RunRecord {
            check: check.id().into(),
            ran: true,
            completed: false,
            crash: None,
            unlisted: tree.unlisted(),
            not_checked_out: unread
                .iter()
                .filter(|u| u.kind == outcome::NotMeasuredKind::NotCheckedOut)
                .map(|u| u.cause.split(" is in this commit").next().unwrap_or_default().to_string())
                .collect(),
            precondition: Precondition {
                met: true,
                detail: String::new(),
            },
            control,
            probes: 0,
            scope: scope.clone(),
            os: RunRecord::this_os(),
            matched: Vec::new(),
        };
        let found = match attempt {
            Ok(out) => {
                record.completed = out.completed;
                record.precondition = out.precondition;
                record.probes = out.probes;
                // ER-33: a needed input that could not be read decides the run, whatever the check went on to return.
                if !unread.is_empty() {
                    record.completed = false;
                    record.precondition = Precondition {
                        met: false,
                        detail: unread.iter().map(|u| u.to_string()).collect::<Vec<_>>().join("; "),
                    };
                }
                let own = check.own_source();
                let leave_out = check.own_source_is_not_judged();
                let (mine, rest): (Vec<Finding>, Vec<Finding>) =
                    out.findings.into_iter().partition(|f| leave_out && f.file == own && !f.unwaivable);
                if !mine.is_empty() {
                    record.precondition.detail = format!(
                        "{} ({} finding(s) in the check's own source {own} left out: it names what it reports)",
                        record.precondition.detail,
                        mine.len()
                    );
                }
                rest
            }
            Err(text) => {
                record.crash = Some(text);
                Vec::new()
            }
        };
        // A finding waived by a comment at its site is waived, not found (the JavaScript runner does the same).
        let (inline, mut found): (Vec<Finding>, Vec<Finding>) = found.into_iter().partition(|f| f.inline_waiver.is_some() && !f.unwaivable);
        inline_waived.extend(inline.into_iter().map(|f| {
            let reason = f.inline_waiver.clone().unwrap_or_default();
            Waived {
                finding: f,
                reason,
                expires: "inline".into(),
            }
        }));
        record.matched = found
            .iter()
            .filter(|f| !f.file.is_empty())
            .map(|f| format!("{}:{}", f.file, f.line))
            .collect();
        let raw = found.len();
        // ER-33: the record decides its status and the error together; the error is added whatever else the check found, and no
        // waiver covers it (a waived finding next to an unreadable file must not read as a pass).
        if let (status, Some(message)) = record.judge(false) {
            let outcome = if status == record::Status::CheckBroken || record.crash.is_some() {
                Outcome::CheckBroken
            } else {
                Outcome::NotMeasured
            };
            found.push(
                Finding::error(
                    check.id(),
                    check.rule(),
                    "",
                    1,
                    message,
                    "Fix the check or its input; a run that did not look is not a pass.",
                )
                .unwaivable()
                .with_outcome(outcome),
            );
        }
        findings.extend(found);
        runs.push(RunEntry { record, raw, kept: 0 });
    }

    let waiver_text = tree.read(waivers::FILE);
    let (parsed, problems) = waiver_text.as_ref().map_or((Vec::new(), Vec::new()), |t| waivers::parse(t));
    let checks_run: Vec<String> = selected.iter().map(|c| c.id().to_string()).collect();
    let scoped_set: Arc<Vec<String>> = scoped.clone();
    let narrowed = matches!(scope, Scope::Files(_));
    // A waiver the run could not have used: a scoped run that did not scan any file the waiver covers.
    let skip_unused = move |w: &waivers::Waiver| {
        narrowed
            && !scoped_set
                .iter()
                .any(|f| waivers::path_matches(w.path.as_deref().unwrap_or_default(), f))
    };
    let (kept, mut waived) = waivers::apply(waivers::Applying {
        findings,
        waivers: &parsed,
        problems: &problems,
        today: &opts.today,
        checks_run: &checks_run,
        skip_unused: &skip_unused,
    });
    waived.extend(inline_waived);
    for e in &mut runs {
        e.kept = kept.iter().filter(|f| f.check == e.record.check).count();
    }
    Ok(RunResult {
        app: opts.config.app().to_string(),
        checks: checks_run,
        findings: kept,
        waived,
        runs,
        unknown_files,
    })
}

/// Today as `YYYY-MM-DD` (UTC), from the system clock.
pub fn today_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    civil_date((secs / 86_400) as i64)
}

/// The civil date of a day count since 1970-01-01 (Howard Hinnant's algorithm).
pub fn civil_date(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{:02}-{:02}", if m <= 2 { y + 1 } else { y }, m, d)
}

/// The arguments of `./dev check run`.
pub struct Args {
    /// Only these check ids.
    pub only: Option<Vec<String>>,
    /// Only these files.
    pub files: Option<Vec<String>>,
    /// The repository root.
    pub root: Option<PathBuf>,
    /// The app name for the report.
    pub app: String,
    /// Write the report JSON here as well.
    pub out: Option<PathBuf>,
}

/// `./dev check run`: runs the checks and reports. Exit 5 (findings) when an error was found.
pub fn command(args: Args) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(args.root.as_deref())?;
    let config = Config::load(&root, Some(&args.app)).map_err(CliError::failure)?;
    let opts = RunOptions {
        root,
        config,
        scope: None,
        only: args.only.map(|v| v.iter().map(|s| s.trim().to_uppercase()).collect()),
        files: args.files,
        today: today_utc(),
        base_ref: None,
        ci: None,
    };
    let stage = growth_approval::stage_from_env(&|k| std::env::var(k).ok()).map_err(CliError::usage)?;
    let result = run_checks_at(&opts, &registry(), stage).map_err(|u| {
        let known: Vec<&str> = registry().iter().map(|c| c.id()).collect();
        CliError::usage(format!("unknown check: {}.", u.0.join(", "))).with_hint(format!(
            "`./dev check run --only` knows {} so far; the rest still run in conformance/.",
            known.join(", ")
        ))
    })?;
    let json = result.json();
    if let Some(out) = &args.out {
        std::fs::write(out, format!("{}\n", serde_json::to_string_pretty(&json).unwrap_or_default())).map_err(|e| {
            CliError::failure(format!("::error::cannot write {}: {e}.", out.display())).with_hint("Choose a folder you can write to.")
        })?;
    }
    let exit = if result.errors() > 0 { Exit::Findings } else { Exit::Ok };
    Ok(Report::new(json, result.text()).with_exit(exit))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A check that reads every `.rs` file and finds nothing.
    struct Reader;

    impl Check for Reader {
        fn id(&self) -> &'static str {
            "S1"
        }
        fn rule(&self) -> u32 {
            1
        }
        fn title(&self) -> &'static str {
            "reader"
        }
        fn control(&self) -> Control {
            Control {
                files: vec![("c.rs", "x")],
                expect: vec![],
            }
        }
        fn run(&self, ctx: &Ctx) -> CheckOutput {
            CheckOutput {
                findings: vec![],
                probes: ctx.files().iter().filter(|f| f.ends_with(".rs")).count(),
                completed: true,
                precondition: Precondition {
                    met: true,
                    detail: String::new(),
                },
            }
        }
    }

    fn run_over_unlisted(files: Option<Vec<String>>, unlisted: &[&str]) -> RunResult {
        let tree = Tree::in_memory_with_unlisted(&[("a.rs", "x")], unlisted);
        let opts = RunOptions {
            root: PathBuf::new(),
            config: Config::bare("t"),
            scope: None,
            only: None,
            files,
            today: "2026-11-10".into(),
            base_ref: None,
            ci: None,
        };
        run_checks_in(&tree, &opts, &[Box::new(Reader)]).unwrap()
    }

    #[test]
    fn a_tree_that_could_not_be_listed_is_an_unwaivable_error_next_to_a_clean_looking_run() {
        let r = run_over_unlisted(None, &["locked/dir"]);
        let broken: Vec<&Finding> = r.findings.iter().filter(|f| f.unwaivable).collect();
        assert_eq!(broken.len(), 1, "{:?}", r.findings);
        assert!(broken[0].message.contains("could not be listed"), "{}", broken[0].message);
        assert!(
            broken[0].message.contains("locked/dir"),
            "the folder is named: {}",
            broken[0].message
        );
        assert!(r.errors() >= 1);
        assert_eq!(r.runs[0].record.status(r.runs[0].kept > 0), record::Status::NotMeasured);
        assert_eq!(
            run_over_unlisted(None, &[]).errors(),
            0,
            "the same run over a listable tree is clean"
        );
    }

    #[test]
    fn a_scoped_run_fails_closed_on_an_unlistable_folder_and_names_it() {
        let r = run_over_unlisted(Some(vec!["a.rs".into()]), &["elsewhere"]);
        let broken: Vec<&Finding> = r.findings.iter().filter(|f| f.unwaivable).collect();
        assert_eq!(broken.len(), 1, "{:?}", r.findings);
        let m = &broken[0].message;
        assert!(m.contains("elsewhere") && m.contains("outside the scoped files"), "{m}");
    }
}

#[cfg(test)]
mod thread_tests {
    use super::{parallel_map, threads_for};

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
    }

    #[test]
    fn threads_are_the_cores_minus_one_at_most_eight_and_two_inside_a_gate_row() {
        assert_eq!(threads_for(&env(&[]), 14, 38), 8, "cores minus one, capped at 8");
        assert_eq!(threads_for(&env(&[]), 4, 38), 3);
        assert_eq!(threads_for(&env(&[]), 1, 38), 1, "one core: sequential");
        assert_eq!(
            threads_for(&env(&[("THROTTLE_ROW", "conformance")]), 14, 38),
            2,
            "a gate row's siblings run beside it"
        );
        assert_eq!(
            threads_for(&env(&[("PADDOCK_CHECK_THREADS", "5"), ("THROTTLE_ROW", "x")]), 14, 38),
            5,
            "the variable wins"
        );
        assert_eq!(
            threads_for(&env(&[("PADDOCK_CHECK_THREADS", "0")]), 14, 38),
            8,
            "0 or a non-number is ignored"
        );
        assert_eq!(
            threads_for(&env(&[("PADDOCK_CHECK_THREADS", "x")]), 14, 3),
            3,
            "never more threads than jobs"
        );
    }

    #[test]
    fn parallel_map_keeps_the_order_of_the_items_on_any_thread_count() {
        let items: Vec<usize> = (0..50).collect();
        for threads in [1, 2, 7, 64] {
            assert_eq!(
                parallel_map(&items, threads, |n| n * 2),
                items.iter().map(|n| n * 2).collect::<Vec<_>>()
            );
        }
    }
}
