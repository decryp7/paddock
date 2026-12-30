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
//! Shadow running: until the JavaScript host drops C39 and C53 (RT-5 retirement), both run in the conformance job and
//! `tests/it/check.rs` diffs them on the tree and on `tests/fixtures/check`. The wiring is listed in the RT-5 hand-off, not done here.

#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod allow_list;
pub mod base_register;
pub mod baseline;
pub mod c53_liveness;
pub mod c53_parents;
pub mod commit_lint;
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
pub mod sync;
pub mod tree;
pub mod undone;
pub mod util;
pub mod waivers;

// The registry and the `pub mod c<n>;` lines are written by build.rs from the file names `src/check/c<n>.rs` (user decision, 2026-11-28:
// each check declares itself once, in its own `impl Check`, and the lists are generated, ER-40). A new check is one new file whose unit
// struct `C<n>` implements [`Check`]; nothing here names it. The registry is in id order (the order of `conformance/src/checks/index.mjs`).
// generated-mods:begin (`./dev check lists` writes these lines from the file names; never edited by hand, ER-40)
pub mod c06;
pub mod c112;
pub mod c120;
pub mod c123;
pub mod c131;
pub mod c141;
pub mod c145;
pub mod c15;
pub mod c154;
pub mod c155;
pub mod c16;
pub mod c173;
pub mod c174;
pub mod c175;
pub mod c176;
pub mod c177;
pub mod c178;
pub mod c179;
pub mod c180;
pub mod c181;
pub mod c182;
pub mod c183;
pub mod c184;
pub mod c186;
pub mod c187;
pub mod c188;
pub mod c189;
pub mod c190;
pub mod c191;
pub mod c194;
pub mod c195;
pub mod c199;
pub mod c201;
pub mod c202;
pub mod c203;
pub mod c204;
pub mod c24;
pub mod c31;
pub mod c34;
pub mod c39;
pub mod c53;
pub mod c57;
pub mod c58;
pub mod c79;
pub mod c99;
// generated-mods:end
include!(concat!(env!("OUT_DIR"), "/check_registry.rs"));

use config::Config;
use finding::{Finding, Severity, Waived};
use outcome::Outcome;
use paddock_cli::{CliError, Exit, Report};
use paddock_env::{There, there};
use record::{Precondition, RunRecord, Scope};
use serde_json::{Value, json};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use tree::Tree;

/// What a check sees: the tree, narrowed to the run's files, and the run's inputs.
pub struct Ctx<'a> {
    tree: &'a Tree,
    scoped: Rc<Vec<String>>,
    /// The files git tracks, or `None` when every file counts (a tree of memory, a folder that is not a work tree).
    tracked: Option<Rc<HashSet<String>>>,
    files: OnceCell<Rc<Vec<String>>>,
    tree_files: OnceCell<Rc<Vec<String>>>,
    base_ref: Option<String>,
    config: &'a Config,
    scope: Option<String>,
    today: String,
    ci: bool,
    last_word: bool,
    main_run: bool,
    stage: paddock_approvals::Stage,
    workflows: OnceCell<Rc<Vec<util::workflows::Workflow>>>,
    renames: OnceCell<Rc<baseline::Renames>>,
    moves: OnceCell<Result<Rc<Vec<crate::git::Moved>>, String>>,
}

impl<'a> Ctx<'a> {
    /// A context over `tree` for the files `scoped`, with the run's config, `--scope` and today's date.
    pub fn new(
        tree: &'a Tree,
        scoped: Rc<Vec<String>>,
        base_ref: Option<String>,
        config: &'a Config,
        scope: Option<String>,
        today: String,
    ) -> Ctx<'a> {
        Ctx {
            tree,
            scoped,
            tracked: None,
            files: OnceCell::new(),
            tree_files: OnceCell::new(),
            base_ref,
            config,
            scope,
            today,
            ci: false,
            last_word: false,
            main_run: false,
            stage: paddock_approvals::Stage::Landing,
            workflows: OnceCell::new(),
            renames: OnceCell::new(),
            moves: OnceCell::new(),
        }
    }

    /// Marks the run a CI run: a growth check whose target ref cannot be seen is then a not-measured error ([`baseline::unmeasured_finding`]).
    pub fn with_ci(mut self, ci: bool) -> Ctx<'a> {
        self.ci = ci;
        self
    }

    /// Marks the run as the one that judges what lands ([`baseline::has_the_last_word`]).
    pub fn with_last_word(mut self, last_word: bool) -> Ctx<'a> {
        self.last_word = last_word;
        self
    }

    /// Marks the run as the main role's (a push to main). The caller reads the role with `ci_runs::role`, the one reader, which this layer
    /// cannot use: a check that is stricter on main than on a branch asks [`Ctx::main_run`], never a branch name.
    pub fn with_main_run(mut self, main_run: bool) -> Ctx<'a> {
        self.main_run = main_run;
        self
    }

    /// Whether this is the main role's run (`false` outside CI and on every other role).
    pub fn main_run(&self) -> bool {
        self.main_run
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

    /// Whether a target that can't be seen fails the run: in CI and where nobody judges after it.
    pub fn must_see_its_target(&self) -> bool {
        self.ci || self.last_word
    }

    /// Whether what stood on main before is left to the landing: a CI machine's clone doesn't have it.
    pub fn leaves_main_to_the_landing(&self) -> bool {
        self.ci && !self.last_word
    }

    /// The files git tracks, which the run looks at: the checks read this list, so a file a machine adds to its checkout and git ignores
    /// (a CI host's `.cargo/ci.toml` names that machine's disk, nightly 9555) is not judged. Sorted. A `--files` run also reads the files
    /// it names, tracked or not. A check whose input is a file git does not track asks [`Ctx::files_on_disk`].
    pub fn files(&self) -> Rc<Vec<String>> {
        self.files.get_or_init(|| self.tracked_of(&self.scoped)).clone()
    }

    /// The files this run looks at on disk, tracked or not (the walk's list: ignored and untracked files too). Only a check whose input is
    /// such a file asks for it, by this name.
    pub fn files_on_disk(&self) -> Rc<Vec<String>> {
        self.scoped.clone()
    }

    /// `list` narrowed to the tracked files.
    fn tracked_of(&self, list: &Rc<Vec<String>>) -> Rc<Vec<String>> {
        match &self.tracked {
            None => list.clone(),
            Some(t) => Rc::new(list.iter().filter(|f| t.contains(f.as_str())).cloned().collect()),
        }
    }

    /// Marks the files git tracks (`git ls-files`, plus the files a `--files` run names): [`Ctx::files`] and [`Ctx::tree_files`] then hold
    /// only those.
    #[must_use]
    pub fn with_tracked(mut self, tracked: HashSet<String>) -> Ctx<'a> {
        self.tracked = Some(Rc::new(tracked));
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
    pub fn tree_files(&self) -> Rc<Vec<String>> {
        self.tree_files.get_or_init(|| self.tracked_of(&self.tree.files())).clone()
    }

    /// A file's text, or `None` when it cannot be read.
    pub fn read(&self, rel: &str) -> Option<Rc<String>> {
        self.tree.read(rel)
    }

    /// [`Ctx::read`] that tells data without text from a file that could not be read ([`Tree::look`]).
    pub fn look(&self, rel: &str) -> tree::Read {
        self.tree.look(rel)
    }

    /// A file's bytes (an image), or `None` when it cannot be read.
    pub fn read_bytes(&self, rel: &str) -> Option<Vec<u8>> {
        self.tree.read_bytes(rel)
    }

    /// Whether the path exists in the tree.
    pub fn exists(&self, rel: &str) -> bool {
        self.tree.exists(rel)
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
    pub fn renames(&self) -> Rc<baseline::Renames> {
        self.renames
            .get_or_init(|| {
                if self.is_in_memory() || !baseline::is_work_tree(self.root()) {
                    return Rc::new(baseline::Renames::new());
                }
                let base = baseline::merge_base(self.root(), &self.base_ref()).map_err(|(asked, why)| format!("{asked}: {}", why.trim()));
                let base = crate::log_text::or_warn(base, baseline::NO_RENAMES);
                Rc::new(base.map(|b| baseline::renames(self.root(), &b)).unwrap_or_default())
            })
            .clone()
    }

    /// The files git sees renamed or deleted between the run's merge base and the tree, read once through the shared reader
    /// ([`crate::git::Git::moves`]), or why that could not be read (an in-memory tree, a folder that is no work tree, a target git cannot
    /// resolve): a check that needs the list reports "not measured" then, never an empty answer (ER-33).
    pub fn moves(&self) -> Result<Rc<Vec<crate::git::Moved>>, String> {
        self.moves
            .get_or_init(|| {
                if self.is_in_memory() || !baseline::is_work_tree(self.root()) {
                    return Err("the folder is not a git work tree".to_string());
                }
                let base = baseline::merge_base(self.root(), &self.base_ref())
                    .map_err(|(msg, why)| format!("no merge base with {}: {} {}", self.base_ref(), msg, why.trim()))?;
                crate::git::Git::new(self.root())
                    .moves(&[&base])
                    .map(Rc::new)
                    .map_err(|e| e.to_string())
            })
            .clone()
    }

    /// The workflow files (`<workflowsDir>/*.yml|yaml`) with their jobs and steps, read once.
    pub fn workflows(&self) -> Rc<Vec<util::workflows::Workflow>> {
        self.workflows
            .get_or_init(|| {
                let dir = format!("{}/", self.config.str("workflowsDir"));
                Rc::new(
                    self.tree
                        .files()
                        .iter()
                        .filter(|f| f.starts_with(&dir) && (f.ends_with(".yml") || f.ends_with(".yaml")))
                        .map(|f| {
                            let text = self.tree.read(f).map(|t| t.to_string()).unwrap_or_default();
                            util::workflows::read(f, &text)
                        })
                        .collect(),
                )
            })
            .clone()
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
    /// A run that could not look at everything it meant to (a file it listed but could not read, a file it could not parse): what it
    /// found stays, but the run is `not measured` and never a pass (ER-33). `unread` names each thing and why; empty leaves `self` as it is.
    pub fn unless_blind(mut self, unread: &[String]) -> CheckOutput {
        if unread.is_empty() {
            return self;
        }
        self.completed = false;
        self.precondition = Precondition {
            met: false,
            detail: format!("not measured: {}", unread.join("; ")),
        };
        self
    }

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
pub trait Check {
    /// `C39`.
    fn id(&self) -> &'static str;
    /// The rule it enforces.
    fn rule(&self) -> u32;
    /// A short title.
    fn title(&self) -> &'static str;
    /// Runs over the context.
    fn run(&self, ctx: &Ctx) -> CheckOutput;
    /// Its positive control.
    fn control(&self) -> Control;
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
    /// Whether this is a CI run (`None` reads the environment: `CI`, `GITEA_ACTIONS`, `GITHUB_ACTIONS`, and whether the run has the last word,
    /// [`baseline::has_the_last_word`]): a target that cannot be seen is then a not-measured error, not a warning
    /// ([`baseline::unmeasured_finding`]). Tests pin it.
    pub ci: Option<bool>,
    /// Whether this is the main role's run, as the caller read it with `ci_runs::role` ([`Ctx::main_run`]): a NEW- rule placeholder is
    /// then an error (C31). Tests pin it.
    pub main_run: bool,
}

/// The result of a run.
pub struct RunResult {
    /// The app name.
    pub app: String,
    /// The ids that ran.
    pub checks: Vec<String>,
    /// The ids that the CI contract leaves out (`conformance.skip`), each with its reason. None when the run names its checks.
    pub skipped: Vec<(String, String)>,
    /// Kept findings, including the waiver engine's.
    pub findings: Vec<Finding>,
    /// Findings a waiver covered.
    pub waived: Vec<Waived>,
    /// The run records, one per check that ran.
    pub runs: Vec<RunEntry>,
    /// `--files` entries the tree does not have (a deleted file is fine; a typo is not), as given.
    pub unknown_files: Vec<String>,
    /// New files that git doesn't track yet and doesn't ignore: no check that reads the tracked files read them.
    pub new_files: Vec<String>,
    /// The folder that the run looked at.
    pub root: PathBuf,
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
            "newFiles": self.new_files,
            "skipped": self.skipped.iter().map(|(id, why)| json!({"check": id, "reason": why})).collect::<Vec<_>>(),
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
                "{level} file={},line={}::{}{} {} Fix: {}",
                f.file,
                f.line,
                f.check,
                finding::in_rule(f.rule),
                f.message,
                f.fix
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
                "waived {} {}  {} ({})",
                w.finding.check,
                where_(&w.finding),
                w.finding.message,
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
        out.extend(self.left_out());
        out.extend(self.not_run());
        out.join("\n")
    }

    /// A line per check that the CI contract leaves out.
    pub fn not_run(&self) -> Vec<String> {
        self.skipped
            .iter()
            .map(|(id, why)| {
                format!(
                    "not run: {id}, which `conformance.skip` in {} leaves out ({why}). `--only {id}` runs it.",
                    lists::CONTRACT
                )
            })
            .collect()
    }

    /// The line about new files that the run left out, `None` when there are none.
    pub fn left_out(&self) -> Option<String> {
        const NAMED: usize = 20;
        let n = self.new_files.len();
        let more = if n > NAMED {
            format!(" and {} more", n - NAMED)
        } else {
            String::new()
        };
        (n > 0).then(|| {
            format!(
                "::warning::{n} new file(s) not checked, because git doesn't track them yet: {}{more}. Next: `git -C {} add -N -- <file>` for each that you will commit, then run this again.",
                self.new_files[..n.min(NAMED)].iter().map(|f| named(f)).collect::<Vec<_>>().join(", "),
                named(&self.root.to_string_lossy()),
            )
        })
    }
}

/// A path in a line of text: in quotes, as JSON writes it, where a comma, a quote, a blank or a control character could be misread. The
/// JavaScript host has the same (`named` in conformance/src/util/fs.mjs).
fn named(path: &str) -> String {
    if path.chars().any(|c| matches!(c, ',' | '"' | '\'' | '`' | ' ') || c.is_control()) {
        serde_json::Value::from(path).to_string()
    } else {
        path.to_string()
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

/// Runs the check over its own control tree: it must report exactly the expected findings, read at least one file and complete.
fn control_holds(check: &dyn Check) -> bool {
    let c = check.control();
    let tree = Tree::in_memory(&c.files);
    let config = Config::bare("paddock");
    let ctx = Ctx::new(&tree, tree.files(), None, &config, None, String::new());
    // conformance: dropped-error — the panic has printed itself, and the control then counts as failed
    let Ok(out) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check.run(&ctx))) else {
        return false;
    };
    let mut got: Vec<(String, usize)> = out
        .findings
        .iter()
        .filter(|f| f.inline_waiver.is_none() || f.unwaivable)
        .map(|f| (f.file.clone(), f.line))
        .collect();
    got.sort();
    let mut want: Vec<(String, usize)> = c.expect.iter().map(|(f, l)| (f.to_string(), *l)).collect();
    want.sort();
    out.completed && out.precondition.met && out.probes > 0 && got == want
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
    let only = opts.only.clone().unwrap_or_default();
    let unknown: Vec<String> = only
        .iter()
        .filter(|id| !registry.iter().any(|c| c.id() == id.as_str()))
        .cloned()
        .collect();
    if !unknown.is_empty() {
        return Err(UnknownCheck(unknown));
    }
    let mut findings: Vec<Finding> = Vec::new();
    // A check that the run names runs, skipped here or not: the row and the action `keychain` run C99 so.
    let skips = match &opts.only {
        Some(_) => Ok(BTreeMap::new()),
        None => tree.read(lists::CONTRACT).map_or(Ok(BTreeMap::new()), |t| lists::skips(&t)),
    };
    let skips = skips.unwrap_or_else(|why| {
        findings.push(Finding::not_looked_at("FILES", 0, lists::CONTRACT, 1, &why));
        BTreeMap::new()
    });
    let mut skipped = Vec::new();
    let mut selected: Vec<&Box<dyn Check>> = Vec::new();
    for check in registry
        .iter()
        .filter(|c| opts.only.is_none() || only.iter().any(|id| id == c.id()))
    {
        match skips.get(check.id()) {
            Some(why) => skipped.push((check.id().to_string(), why.clone())),
            None => selected.push(check),
        }
    }
    let (scoped, scope, unknown_files) = match &opts.files {
        None => (tree.files(), Scope::Root, Vec::new()),
        Some(wanted) => {
            let norm = |f: &str| f.replace('\\', "/").trim_start_matches("./").to_string();
            let set: BTreeSet<String> = wanted.iter().map(|f| norm(f)).collect();
            let known: Vec<String> = tree.files().iter().filter(|f| set.contains(f.as_str())).cloned().collect();
            let unknown: Vec<String> = wanted.iter().filter(|f| !known.contains(&norm(f))).cloned().collect();
            (Rc::new(known.clone()), Scope::Files(known), unknown)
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
    .with_ci(opts.ci.unwrap_or_else(|| baseline::is_ci(&crate::process_env::var)))
    .with_last_word(opts.ci.is_none() && baseline::has_the_last_word(&crate::process_env::var))
    .with_main_run(opts.main_run)
    .with_stage(stage);
    let mut new_files = Vec::new();
    // One question for both lists: `-t` puts a letter and a blank before each path, `?` for a new file.
    let ask = ["ls-files", "-z", "-t", "--cached", "--others", "--exclude-standard"];
    let is_work_tree = if tree.is_in_memory() {
        Ok(false)
    } else {
        baseline::work_tree(tree.root())
    };
    let listed = match is_work_tree {
        Ok(false) => None,
        Ok(true) => Some(baseline::git(tree.root(), &ask).map_err(|(asked, why)| format!("{asked}: {}", why.trim()))),
        Err(why) => Some(Err(why)),
    };
    let ctx = match listed {
        None => ctx,
        Some(listed) => match listed {
            Ok(out) => {
                let (new, tracked): (Vec<_>, Vec<_>) = out.split('\0').filter_map(|l| l.split_once(' ')).partition(|(tag, _)| *tag == "?");
                let mut tracked: HashSet<String> = tracked.into_iter().map(|(_, f)| f.to_string()).collect();
                tracked.extend(scoped.iter().filter(|_| opts.files.is_some()).cloned());
                // A run over named files has read those, and the others are none of its business.
                if opts.files.is_none() {
                    let new: HashSet<&str> = new.into_iter().map(|(_, f)| f).collect();
                    let seen: HashSet<&str> = scoped.iter().map(String::as_str).collect();
                    // The tree has no links; C57 reads them from git's list. One that can't be looked at is named as well.
                    let link = |f: &str| match there(tree.root().join(f).symlink_metadata()) {
                        There::Yes(m) => m.is_symlink(),
                        There::No => false,
                        There::NotKnown(_) => true,
                    };
                    let left = |f: &&&str| seen.contains(**f) || link(f);
                    new_files = new.iter().filter(left).map(|f| f.to_string()).collect();
                    new_files.sort();
                }
                ctx.with_tracked(tracked)
            }
            // Not held (ER-33): no list, so no check reads the files of a tree it cannot tell from a machine's own.
            Err(why) => {
                findings.push(
                    Finding::error(
                        "FILES",
                        0,
                        ".",
                        1,
                        format!("not measured: the tracked files cannot be listed: {why}"),
                        "Run it in the repository's work tree and fix what git says.",
                    )
                    .unwaivable()
                    .with_outcome(Outcome::NotMeasured),
                );
                ctx.with_tracked(HashSet::new())
            }
        },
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
    // What the looks above could not read is unknown to every check; what one check could not read, to that check.
    let before = tree.failed_looks();
    for check in &selected {
        let start = tree.failed_looks();
        let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check.run(&ctx)));
        let control = control_holds(check.as_ref());
        let mut record = RunRecord {
            check: check.id().into(),
            ran: true,
            completed: false,
            crash: None,
            unlisted: tree.unlisted_but(before, start),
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
                out.findings
            }
            Err(p) => {
                record.crash = Some(panic_text(p.as_ref()));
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
                inline: true,
            }
        }));
        record.matched = found
            .iter()
            .filter(|f| !f.file.is_empty())
            .map(|f| format!("{}:{}", f.file, f.line))
            .collect();
        let raw = found.len();
        // Said once: a check that names the file itself, in a finding that no waiver covers, has said it.
        let said = |at: &str| {
            found
                .iter()
                .any(|f| f.file == at && f.unwaivable && f.outcome == Some(Outcome::NotMeasured))
        };
        record.unlisted.retain(|u| !said(&u.at));
        // ER-33: the record decides its status and the error together; the error is added whatever else the check found, and no
        // waiver covers it (a waived finding next to an unreadable file must not read as a pass).
        if let (status, Some(message)) = record.judge(false) {
            let outcome = if status == record::Status::CheckBroken || record.crash.is_some() {
                Outcome::CheckBroken
            } else {
                Outcome::NotMeasured
            };
            // The first file that could not be read is where the annotation points.
            let (file, fix) = match record.unlisted.first() {
                Some(u) if u.at != "." => (u.at.as_str(), "Repair what can't be read; a run that did not look is not a pass."),
                _ => ("", "Fix the check or its input; a run that did not look is not a pass."),
            };
            found.push(
                Finding::error(check.id(), check.rule(), file, 1, message, fix)
                    .unwaivable()
                    .with_outcome(outcome),
            );
        }
        findings.extend(found);
        runs.push(RunEntry { record, raw, kept: 0 });
    }

    let start = tree.failed_looks();
    let waiver_text = tree.read(waivers::FILE);
    let unread = tree.unlisted_but(0, start);
    findings.extend(unread.iter().map(|u| Finding::not_looked_at("FILES", 0, &u.at, 1, &u.why)));
    let (parsed, problems) = waiver_text.as_ref().map_or((Vec::new(), Vec::new()), |t| waivers::parse(t));
    let checks_run: Vec<String> = selected.iter().map(|c| c.id().to_string()).collect();
    let scoped_set: Rc<Vec<String>> = scoped.clone();
    let narrowed = matches!(scope, Scope::Files(_));
    // A waiver the run could not have used: a scoped run that did not scan any file the waiver covers, or one of C99 outside `--scope`,
    // which only C99 reads.
    let app_scope = opts.scope.clone();
    let skip_unused = move |w: &waivers::Waiver| {
        let path = w.path.as_deref().unwrap_or_default();
        if w.check.as_deref() == Some("C99") && !util::scope::in_scope(app_scope.as_deref(), path) {
            return true;
        }
        narrowed && !scoped_set.iter().any(|f| waivers::path_matches(path, f))
    };
    let (kept, mut waived) = waivers::apply(waivers::Applying {
        findings,
        waivers: &parsed,
        problems: &problems,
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
        skipped,
        findings: kept,
        waived,
        runs,
        unknown_files,
        new_files,
        root: tree.root().to_path_buf(),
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
    /// Whether this is the main role's run (the caller reads it with `ci_runs::role::on_main_env`).
    pub main_run: bool,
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
        main_run: args.main_run,
    };
    let stage = growth_approval::stage_from_env(&crate::process_env::var).map_err(CliError::usage)?;
    let result = run_checks_at(&opts, &registry(), stage).map_err(|u| {
        let known: Vec<&str> = registry().iter().map(|c| c.id()).collect();
        CliError::usage(format!("unknown check: {}.", u.0.join(", "))).with_hint(format!(
            "`./dev check run --only` knows {} so far; the rest still run in conformance/.",
            known.join(", ")
        ))
    })?;
    let json = result.json();
    if let Some(out) = &args.out {
        std::fs::write(out, format!("{json:#}\n")).map_err(|e| {
            CliError::failure(format!("::error::cannot write {}: {e}.", out.display())).with_hint("Choose a folder you can write to.")
        })?;
    }
    // A check that could not look fails the run whatever the severity of its finding, as in `./dev conformance` ([`outcome::exit_status`]).
    let red = result.errors() > 0 || result.findings.iter().any(|f| f.outcome.is_some());
    let exit = if red { Exit::Findings } else { Exit::Ok };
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
            main_run: false,
        };
        run_checks_in(&tree, &opts, &[Box::new(Reader)]).unwrap()
    }

    #[test]
    fn a_tree_that_could_not_be_listed_is_an_unwaivable_error_next_to_a_clean_looking_run() {
        let r = run_over_unlisted(None, &["locked/dir"]);
        let broken: Vec<&Finding> = r.findings.iter().filter(|f| f.unwaivable).collect();
        assert_eq!(broken.len(), 1, "{:?}", r.findings);
        assert!(broken[0].message.contains("could not be read completely"), "{}", broken[0].message);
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

    fn run_with_contract(contract: &str, only: Option<Vec<String>>) -> RunResult {
        let tree = Tree::in_memory(&[("a.rs", "x"), (lists::CONTRACT, contract)]);
        let opts = RunOptions {
            root: PathBuf::new(),
            config: Config::bare("t"),
            scope: None,
            only,
            files: None,
            today: "2026-12-30".into(),
            base_ref: None,
            ci: None,
            main_run: false,
        };
        run_checks_in(&tree, &opts, &[Box::new(Reader)]).unwrap()
    }

    #[test]
    fn a_check_that_the_contract_skips_runs_only_when_it_is_named() {
        let id = Reader.id();
        let contract = json!({"conformance": {"skip": {id: "its own job"}}}).to_string();
        let r = run_with_contract(&contract, None);
        assert_eq!(r.checks, Vec::<String>::new());
        assert!(
            r.text().contains(&format!("not run: {id}, ")) && r.text().contains("(its own job)"),
            "{}",
            r.text()
        );
        assert_eq!(r.json()["skipped"], json!([{"check": id, "reason": "its own job"}]));
        assert_eq!(run_with_contract(&contract, Some(vec![id.into()])).checks, [id]);
        assert_eq!(run_with_contract(r#"{"conformance": {}}"#, None).checks, [id]);
    }

    /// What it skips is not known then: nothing is left out, and the run is no pass.
    #[test]
    fn a_contract_that_cannot_be_read_skips_nothing_and_fails_the_run() {
        for contract in [
            "{",
            r#"{"conformance": {"skip": ["C1"]}}"#,
            r#"{"conformance": {"skip": {"C1": 1}}}"#,
        ] {
            let r = run_with_contract(contract, None);
            assert_eq!(r.checks, [Reader.id()], "{contract}");
            assert!(
                r.findings.iter().any(|f| f.file == lists::CONTRACT && f.unwaivable),
                "{contract}: {:?}",
                r.findings
            );
        }
    }

    /// What one check could not read says nothing about a check that never asked for it, and the check that did is not passed. A file of
    /// waivers in that state is said too: its waivers count for nothing.
    #[test]
    fn a_file_that_cannot_be_read_belongs_to_the_check_that_asked() {
        struct Asks;
        impl Check for Asks {
            fn id(&self) -> &'static str {
                "S2"
            }
            fn title(&self) -> &'static str {
                "reads a.rs"
            }
            fn rule(&self) -> u32 {
                1
            }
            fn control(&self) -> Control {
                Reader.control()
            }
            fn run(&self, ctx: &Ctx) -> CheckOutput {
                let _ = ctx.read("a.rs");
                Reader.run(ctx)
            }
        }
        let run = |folder: &str| {
            let d = tempfile::tempdir().unwrap();
            std::fs::write(d.path().join("b.rs"), "x").unwrap();
            std::fs::create_dir_all(d.path().join(folder)).unwrap();
            let opts = RunOptions {
                root: d.path().to_path_buf(),
                config: Config::bare("t"),
                scope: None,
                only: None,
                files: None,
                today: "2026-12-29".into(),
                base_ref: None,
                ci: None,
                main_run: false,
            };
            let r = run_checks_in(&Tree::open(d.path()), &opts, &[Box::new(Asks), Box::new(Reader)]).unwrap();
            r.findings.iter().map(|f| (f.check.clone(), f.outcome)).collect::<Vec<_>>()
        };
        assert_eq!(run("elsewhere"), []);
        assert_eq!(run("a.rs"), [("S2".to_string(), Some(Outcome::NotMeasured))]);
        assert_eq!(run(waivers::FILE), [("FILES".to_string(), Some(Outcome::NotMeasured))]);
    }

    /// Its finding is a warning ([`allow_list::read`]); the run does not pass.
    #[test]
    fn a_check_with_a_broken_list_fails_check_run() {
        for (list, exit) in [("{\"allow\": []}", Exit::Ok), ("nope", Exit::Findings)] {
            let d = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(d.path().join("conformance")).unwrap();
            std::fs::create_dir_all(d.path().join("x/tests/golden")).unwrap();
            std::fs::write(d.path().join(c131::ALLOW), list).unwrap();
            std::fs::write(d.path().join("x/tests/golden/a.json"), "{}\n").unwrap();
            let args = Args {
                only: Some(vec!["C131".into()]),
                files: None,
                root: Some(d.path().to_path_buf()),
                app: "t".into(),
                out: None,
                main_run: false,
            };
            assert_eq!(command(args).unwrap().exit, exit, "{list}");
        }
    }

    /// There is a repository, and git can't say what it tracks: not known, never "a folder without git".
    #[test]
    fn a_damaged_repository_is_not_a_folder_without_one() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.rs"), "x").unwrap();
        assert_eq!(baseline::work_tree(d.path()), Ok(false));
        std::fs::create_dir(d.path().join(".git")).unwrap();
        assert!(baseline::work_tree(d.path()).is_err());
        let opts = RunOptions {
            root: d.path().to_path_buf(),
            config: Config::bare("t"),
            scope: None,
            only: None,
            files: None,
            today: "2026-12-29".into(),
            base_ref: None,
            ci: None,
            main_run: false,
        };
        let r = run_checks_in(&Tree::open(d.path()), &opts, &[Box::new(Reader)]).unwrap();
        assert!(
            r.findings
                .iter()
                .any(|f| f.check == "FILES" && f.outcome == Some(Outcome::NotMeasured)),
            "{:?}",
            r.findings
        );
    }

    /// Both logs, this one and the shape of the JavaScript host, name the rule of a finding, and none for the number 0.
    #[test]
    fn a_finding_of_no_rule_names_none() {
        let mut r = run_over_unlisted(None, &[]);
        r.findings = vec![
            Finding::error("S1", 0, "a.rs", 1, "of no rule.", "f"),
            Finding::error("S1", 12, "b.rs", 1, "of one.", "f"),
        ];
        for text in [r.text(), report::format_text(&r)] {
            assert!(
                text.contains("::S1 of no rule.") && text.contains("::S1 (rule 12) of one."),
                "{text}"
            );
        }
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
