//! The gates of one push, as data: which of ER-9's fast gates the change reaches (the planner's answer) and the exact command of each.
//! Pure: no process is started and no file is read here, so every verdict is tested with a plan and a list of files.
//!
//! Extension point for the per-commit gate (`./dev check --commits`, ADR 0038's 2026-11-08 amendment, X-3 in
//! docs/plans/ci-in-rust.md; it needs the user's yes and is not built): it calls [`plan_gates`] once per commit with that commit's
//! files and no ranges, in a worktree of its own. Nothing in this file depends on the push as a whole.

mod active_apps;
mod audits;
mod clippy;
mod commit_lint;
mod conformance;
mod goldens;
mod job_model;
mod locks_guard;
mod merge_check;
mod moved_paths;
mod not_run;
mod port_claims;
mod registrations;
mod rule54;
mod tests_rows;
mod text_audits;
mod unresolved_imports;
mod whole_tree;

use active_apps::active_apps_row;
use audits::member_audits;
pub use audits::{AUDIT_BLIND, AUDIT_PROFILE, audit_dev_filter, split_audit_filter};
pub use clippy::WINDOWS_LINTED_TOOLS;
pub(super) use clippy::windows_skip_reason;
use clippy::{host_clippy_row, inactive_windows_unreached, windows_clippy_row};
use commit_lint::commit_lint;
use conformance::{approval_stage_env, conformance, conformance_tests};
use goldens::goldens;
use job_model::job_model;
use locks_guard::locks_guard;
use merge_check::merge_check;
use moved_paths::moved_paths;
pub use not_run::NOT_RUN;
use port_claims::port_claims;
use registrations::registrations;
use rule54::rule54;
pub use tests_rows::test_cache_command;
pub use tests_rows::with_filter;
use tests_rows::{member_tests, overlap_tests, tests_gate};
use text_audits::text_audits;
use unresolved_imports::unresolved_imports;
pub use whole_tree::{COST_CLASS_WORKSPACES, WHOLE_TREE_INPUTS};

use super::skip::{self, NotHere, NotReachedWhat, ReachProof, SkipReason, Untouched};
use serde_json::Value;
use std::collections::BTreeSet;

/// What a gate needs on the machine before it can say anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Need {
    /// Nothing beyond the program itself (checked when it starts).
    Nothing,
    /// A program on PATH (`cargo-xwin`, `cargo-deny`): without it the gate is "not measured", never a pass (ER-33).
    Tool(String),
}

/// One command of the push gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gate {
    /// The row of the table: `fmt crates`, `clippy-windows apps/dyno`, `conformance`.
    pub id: String,
    /// The folder it runs in, relative to the repository root (empty: the root).
    pub cwd: String,
    /// The program and its arguments, exactly as CI runs them.
    pub program: String,
    /// The arguments.
    pub args: Vec<String>,
    /// Variables this gate alone sets.
    pub env: Vec<(String, String)>,
    /// Runs through `heavy` (ER-24) with a core cap: compiles and lints.
    pub heavy: bool,
    /// What must exist before it can run.
    pub need: Need,
    /// Cheap gates first (0), compiles later: the common failures surface in seconds.
    pub rank: u8,
    /// What to do when it fails, in one clause.
    pub next: String,
    /// The Cargo workspace folders it lints (the host Clippy), for the steps that name them; empty for the other gates.
    pub workspaces: Vec<String>,
    /// One line the push prints when the gate checks less than its full command (the deny row without advisories); `None` otherwise.
    pub notice: Option<String>,
    /// How its output is read for progress ([`super::progress`]): cargo's JSON messages for the host and xwin Clippy
    /// (the executor adds the flag to the cargo command), every output line for the rest.
    pub progress: super::progress::Progress,
    /// The cargo build folder it uses, relative to the repository root or absolute (`None`: not a cargo build, or not known): a step
    /// whose folder holds no build yet is COLD, and the history keeps cold and warm apart.
    pub build_dir: Option<String>,
    /// The row runs CI's own tests (the member gate's `tests <ws>`): its child gets CI's job environment
    /// ([`crate::ci_run::job_env`]) less the secrets, not the [`crate::child_env::PASS`] list of the other rows.
    pub ci_env: bool,
    /// The row starts a `./dev` child that queues for a `throttle` slot of its own ([`SLOT_TAKING_DEV_COMMANDS`]): the executor names a
    /// queue status file for it ([`paddock_throttle::status`]) so its wait is told from its run. Never set with [`Gate::heavy`]: a row that
    /// holds a slot while its child waits for another breaks ER-43.
    pub children_queue: bool,
    /// The row runs nextest (`tests <ws>`, `overlap-tests <ws>`): the executor names a not-measured file for it
    /// ([`paddock_env::not_measured`]) and reads it after the run. A test that recorded itself there could not look: the row is
    /// reported `not measured`, never passed (ER-33; nextest has no such state).
    pub reads_not_measured: bool,
    /// The row runs the host tests and grades a FLAKY test against the change's reach ([`super::flaky`], user decision 292): the
    /// workspace and the reach. `None` for every other row.
    pub flaky: Option<Box<super::flaky::Grading>>,
    /// The row may be split between an idle CI runner and this machine ([`crate::gate_rows::Remote::Split`]): its workspace and nextest
    /// filterset, so the split reads them from here and never from the argument list. `None` for every other row.
    pub remote: Option<Box<RemoteInfo>>,
}

/// What a splittable row needs to be asked of the runner: the Cargo workspace and the nextest filterset it ran with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteInfo {
    /// The Cargo workspace folder.
    pub workspace: String,
    /// The nextest filterset (empty: every test).
    pub filter: String,
}

impl Gate {
    /// The command line a person re-runs, with its folder.
    pub fn rerun(&self) -> String {
        let line = std::iter::once(self.program.as_str())
            .chain(self.args.iter().map(String::as_str))
            .map(shell_quote)
            .collect::<Vec<_>>()
            .join(" ");
        if self.cwd.is_empty() {
            line
        } else {
            format!("cd {} && {line}", self.cwd)
        }
    }
}

/// `word` as one shell word: unchanged when it holds only safe characters, else in single quotes, so a printed command can be
/// pasted.
pub fn shell_quote(word: &str) -> String {
    let safe = !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=+@%,".contains(c));
    if safe {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// A gate the change reaches, or the reason it does not, or a check that cannot be trusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Planned {
    /// Run it.
    Run(Gate),
    /// Not reached by this change, with the reason (printed in the table).
    Skip {
        /// The row.
        id: String,
        /// Why: a closed reason, never free text ([`super::skip::SkipReason`]).
        reason: SkipReason,
    },
    /// The environment is not ready (a missing or stale install): the check did not look, which is not a finding in the change and
    /// not a broken check (ADR 0089 amendment A2): exit 6, never a pass.
    NotMeasured {
        /// The row.
        id: String,
        /// What is not ready.
        reason: String,
        /// What to do.
        next: String,
    },
    /// The check itself is broken (its input cannot be read): the push does not pass (ER-33).
    Broken {
        /// The row.
        id: String,
        /// What is wrong.
        cause: String,
        /// What to do.
        next: String,
    },
}

/// What the plan alone cannot say; read from the repository once by the caller.
#[derive(Debug, Clone)]
pub struct Facts {
    /// The conformance command's arguments after `node`, read from conformance/paddock.ci.json, or why that failed.
    pub conformance: Option<Result<Vec<String>, String>>,
    /// Why conformance's npm dependencies are not installed (the environment is not ready), or None when they are.
    pub conformance_env: Option<String>,
    /// Workspace folders whose CI lints Windows too (`apps/<app>`, from `windowsClippy`); `crates` always does.
    pub windows_clippy: BTreeSet<String>,
    /// Pitwall's script tests (`scripts/ci/*.test.mjs`, relative to `apps/pitwall`): no shell expands a glob here.
    pub pitwall_tests: Vec<String>,
    /// This program, for the checks `./dev` runs itself ([`crate::tool_cache::self_exe`]), or why it cannot be started again (a test
    /// program is never started as paddock-dev: its harness would run its tests again).
    pub dev_exe: Result<String, String>,
    /// The checked tree's own tool (`--tree-tool`, decision 766 a): the self-check rows ([`crate::gate_rows::runs_with_tree_tool`]) run
    /// with it instead of [`Facts::dev_exe`]. `None`: every row runs with this program.
    pub tree_exe: Option<String>,
    /// The run is the member gate of `./dev merge check --gates` (`--member-gate`): the repository-wide audits run too.
    pub member_gate: bool,
    /// The run is `./dev land`'s push check (`--set land`): the dev tool's `tests` row runs whole in it, never narrowed (decision 840).
    pub land_set: bool,
    /// A kept build folder per workspace (`<it>/<workspace>`), used when the caller sets no `CARGO_TARGET_DIR`: the throw-away
    /// worktree of a pushed commit must not hold the builds (they would start cold every run).
    pub kept_targets: Option<String>,
    /// The caller's `CARGO_TARGET_DIR`: the Windows lint gets `<it>/xwin` (ADR 0021 §3).
    pub target_dir: Option<String>,
    /// The apps whose own build checks this run leaves out ([`crate::active_apps`]: the apps `docs/ci-active-apps.toml` does not
    /// name; none with `--all-apps`), or why the set cannot be read (then every row runs and the `active-apps` row is broken).
    pub inactive: Result<BTreeSet<String>, String>,
    /// The nextest filterset of the packages each workspace's change reaches, as CI's member run narrows it
    /// ([`crate::plan_ci::package_filter`], the one copy); a workspace with none (or an empty one) runs every test.
    pub test_filters: std::collections::BTreeMap<String, String>,
    /// The nextest configuration file an app's contract names (`nextestConfig`, repository-relative), by workspace.
    pub nextest_config: std::collections::BTreeMap<String, String>,
    /// The packages each workspace's change reaches, where [`Facts::test_filters`] narrows to them (absent: every package).
    pub reached: std::collections::BTreeMap<String, BTreeSet<String>>,
    /// The ids of the generator entries of `docs/generators.toml` the change reaches ([`crate::generators::row_due_in`]), or why they
    /// cannot be told (the `goldens` row is then not measured, never a pass).
    pub goldens: Result<Vec<String>, String>,
    /// What a FLAKY test of a host-test row is graded against ([`super::flaky`]): the change's reach from the plan the row's narrowing
    /// also comes from, or why it cannot be told.
    pub flaky_reach: Result<crate::ci_runs::green::Touched, String>,
    /// The packages both the member and main changed, when `merge sync-member` asked (`--overlap-since`; [`super::overlap`]).
    pub overlap: super::overlap::Overlap,
    /// Who this run's steps are for: a train run's rows pass it on to every `./dev` child that takes a `throttle` slot of its own
    /// ([`SLOT_TAKING_DEV_COMMANDS`]), so the child queues in the lane of its row and not behind it.
    pub priority: crate::priority::Priority,
    /// What rule 54 says of the pushed branch (user decision 340): read only for a developer's push.
    pub rule54: Rule54Fact,
    /// The declared inputs of `docs/repo-graph.toml`, read through [`crate::repo_inputs`] (ER-42), or why they cannot be: the inputs that
    /// bring the whole-tree test classes back into a developer's push ([`whole_tree::reaches_whole_tree`]).
    pub repo_inputs: Result<paddock_repo_graph::model::inputs::Inputs, String>,
}

/// The `rule54` row's input: the apps the pushed branch reaches through a shared crate or an inactive app and whether a green apps-on trial
/// of its head is held ([`crate::merge_check::member_rule54::reach_in_plan`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Rule54Fact {
    /// Not a developer's push (a landing, a scratch ref, the member gate): the row is skipped with the reason.
    #[default]
    NotAsked,
    /// What was read, or why it could not be.
    Read(Result<crate::merge_check::member_rule54::Reach, String>),
}

/// The reason of every row an inactive app's set leaves out: a skip with this reason is never a pass ([`super::render_timed`]
/// counts it apart).
pub fn inactive_reason(app: &str) -> String {
    format!(
        "{}: {app} is not an active app; its own build checks run in the nightly (and in `./dev check --pre-push --all-apps`)",
        inactive_label()
    )
}

/// The first words of [`inactive_reason`], `inactive (docs/ci-active-apps.toml)`: how the table and its tests tell an inactive app's
/// row from another skip. The file's name comes from its one accessor ([`crate::active_apps::FILE`]).
pub fn inactive_label() -> String {
    format!("inactive ({})", crate::active_apps::FILE)
}

/// The app a Cargo workspace belongs to (`apps/<app>` and every workspace below it), `None` for the foundation (`crates`,
/// `tools/...`).
pub fn app_of_workspace(ws: &str) -> Option<&str> {
    ws.strip_prefix("apps/").and_then(|r| r.split('/').next()).filter(|a| !a.is_empty())
}

/// The inactive app `ws` belongs to, when this run leaves that app out.
pub fn inactive_app(facts: &Facts, ws: &str) -> Option<String> {
    let app = app_of_workspace(ws)?;
    facts.inactive.as_ref().ok().filter(|s| s.contains(app)).map(|_| app.to_string())
}

/// Whether an app's own rows are left out of this run.
fn app_inactive(facts: &Facts, app: &str) -> bool {
    facts.inactive.as_ref().is_ok_and(|s| s.contains(app))
}

/// The push: its changed files and the commits to lint.
#[derive(Debug, Clone, Default)]
pub struct Change {
    /// Repository-relative files: committed since the merge base, modified and untracked.
    pub files: Vec<String>,
    /// The commit ranges to lint (`<merge base>..<pushed commit>`, one per pushed ref); none when there is no commit of its own.
    pub ranges: Vec<String>,
    /// The commit the files were measured from. `None`: unknown, and the checks that judge only what the push adds run in full.
    pub base: Option<String>,
    /// The change renames or deletes at least one file (git's `-M` against the base): the `moved-paths` row runs only then. `false` for a
    /// list of files the caller gave (`--files`), which has no base to measure from.
    pub moved: bool,
}

/// Workspaces whose lints are not a push gate: they have a CI job of their own that is not part of a branch run.
const OWN_JOB: &[&str] = &["/fuzz", "/templates/"];

/// The `./dev` subcommands whose own steps take a `throttle` slot (they start builds through [`crate::heavy_tool`]): the one list of
/// the rows that have to pass the run's priority on and that are watched by the queue status channel ([`Gate::children_queue`]). A
/// subcommand is added here when it starts `throttle run`; `./dev gen check` does (its heavy generators, generators/run.rs). A test
/// reads the planner's rows against it, so a row added with a slot-taking child and no priority is a red test, not a slow gate.
pub const SLOT_TAKING_DEV_COMMANDS: &[&[&str]] = &[&["gen", "check"]];

/// `g`, a `./dev` row whose child takes a `throttle` slot of its own: the run's priority is passed on (`--priority train`, nothing for a
/// normal run) so the child queues in the lane of the row's run, and the executor is told to watch its queue
/// ([`Gate::children_queue`]). The row is never heavy itself (ER-43: it would hold a slot while its child waits for another).
fn slot_child(facts: &Facts, mut g: Gate) -> Gate {
    debug_assert!(!g.heavy, "a row with a slot-taking child must not hold a slot itself (ER-43)");
    g.args.extend(facts.priority.args().iter().map(|a| a.to_string()));
    g.children_queue = true;
    g
}

/// `g` run by this program ([`Facts::dev_exe`]), or not measured when it cannot be started again: never a guessed `./dev`, never
/// a test program (whose harness would take the arguments as test filters and run its tests again).
fn dev_run(facts: &Facts, g: Gate) -> Planned {
    if let Some(tree) = facts.tree_exe.as_ref().filter(|_| crate::gate_rows::runs_with_tree_tool(&g.id)) {
        return Planned::Run(Gate {
            program: tree.clone(),
            ..g
        });
    }
    match &facts.dev_exe {
        Ok(program) => Planned::Run(Gate {
            program: program.clone(),
            ..g
        }),
        Err(why) => Planned::NotMeasured {
            id: g.id,
            reason: format!("this program cannot be started again: {why}"),
            next: "run the push gate through ./dev (the paddock-dev binary); this is not a finding in your change".into(),
        },
    }
}

pub(crate) fn gate(id: String, cwd: &str, program: &str, args: &[&str], rank: u8, next: String) -> Gate {
    Gate {
        id,
        cwd: cwd.to_string(),
        program: program.to_string(),
        args: args.iter().map(|a| a.to_string()).collect(),
        env: Vec::new(),
        heavy: false,
        need: Need::Nothing,
        rank,
        next,
        workspaces: Vec::new(),
        notice: None,
        progress: super::progress::Progress::Lines,
        build_dir: None,
        ci_env: false,
        children_queue: false,
        reads_not_measured: false,
        flaky: None,
        remote: None,
    }
}

/// A workspace folder as one folder name: `apps/dyno` is `apps-dyno`.
fn slug(ws: &str) -> String {
    ws.replace('/', "-")
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// Whether a Cargo workspace is one the push gate lints and tests: not one with a CI job of its own ([`OWN_JOB`]: a cargo-fuzz
/// workspace has no nextest `ci` profile). The one definition for `tests <ws>` and `overlap-tests <ws>` (ER-22).
pub fn is_gate_workspace(ws: &str) -> bool {
    !OWN_JOB.iter().any(|s| ws.contains(s))
}

/// The affected Cargo workspaces, in the planner's order: the ones [`crate::plan::reached_workspaces`] names (the one reader of the
/// plan's package lists, which also names a workspace whose only reached tests are its own test files, ER-21).
pub fn workspaces(plan: &Value) -> Vec<String> {
    crate::plan::reached_workspaces(plan)
        .names()
        .filter(|k| is_gate_workspace(k))
        .cloned()
        .collect()
}

/// The workspaces that hold a changed file themselves (the longest workspace folder that is a prefix of the file): the ones whose
/// own Clippy and format the change can break. The others that the plan reaches are dependents, which CI lints.
pub fn own_workspaces(plan: &Value, files: &[String]) -> std::collections::BTreeSet<String> {
    let all = workspaces(plan);
    files
        .iter()
        .filter_map(|f| {
            all.iter()
                .filter(|w| f.starts_with(&format!("{w}/")))
                .max_by_key(|w| w.len())
                .cloned()
        })
        .collect()
}

/// The cargo build folder a workspace's host (or, with `suffix`, xwin) row builds in, as the rows are told it: the caller's
/// `CARGO_TARGET_DIR`, else the kept folder of the workspace, else cargo's own `<workspace>/target`.
fn build_dir(facts: &Facts, ws: &str, suffix: Option<&str>) -> String {
    let base = match (&facts.target_dir, &facts.kept_targets) {
        (Some(dir), _) => dir.trim_end_matches('/').to_string(),
        (None, Some(k)) => format!("{}/{}", k.trim_end_matches('/'), slug(ws)),
        (None, None) => format!("{ws}/target"),
    };
    match suffix {
        Some(s) => format!("{base}/{s}"),
        None => base,
    }
}

/// The row that says the doctests are off: `cargo test --doc` runs nowhere, here, in CI or in the nightly (user 2026-11-24: the APIs
/// are unstable; every library target says `doctest = false` and doc examples are text blocks, crates/README.md "Doctests"). Named in
/// every run that reaches a Cargo workspace, so the table says what is not checked; a skip, never a pass.
pub const DOCTESTS_OFF: &str = "doctests: off (user 2026-11-24; crates/README.md, \"Doctests\"): every library target has `doctest = false` and doc examples are text, so no `cargo test --doc` runs here, in CI or in the nightly";

/// The gates `change` reaches under `plan`, in table order. Each is CI's own command (the one source is named in `next` or the
/// doc of the check that reads it).
pub fn plan_gates(plan: &Value, change: &Change, facts: &Facts) -> Vec<Planned> {
    plan_rows(plan, change, facts)
}

fn plan_rows(plan: &Value, change: &Change, facts: &Facts) -> Vec<Planned> {
    let proof = ReachProof::of(plan);
    let mut out = Vec::new();
    // The workspaces whose own code changed: an AGENTS.md, a README.md or a file under a docs/ folder cannot change what Clippy or rustfmt say.
    let code: Vec<String> = change.files.iter().filter(|f| !lint_docs_only(f)).cloned().collect();
    let own = own_workspaces(plan, &code);
    let mut dependents = Vec::new();
    // First, so a missing registration (a module with no layer, a setting with no declaration) fails in seconds, before any build.
    out.push(registrations(facts));
    for ws in workspaces(plan) {
        let all_features = ws == "crates";
        out.push(Planned::Run(gate(
            format!("lockfile {ws}"),
            &ws,
            "cargo",
            &["metadata", "--locked", "--format-version", "1"],
            1,
            format!("Cargo.lock in {ws} is out of date: run `cargo metadata` there without --locked, review the lock change and commit it"),
        )));
        if !own.contains(&ws) {
            dependents.push(ws);
            continue;
        }
        // An inactive app's own build checks the row table marks `Skipped` (format) are left out and named; its lockfile row
        // above still runs: Cargo.lock is a generated file and stays current (ER-40), in seconds. The Windows Clippy is `Runs` for an
        // inactive app too (decision 218, 2026-12-02): CI's rule-54 throwaway run was the only place that saw its Windows-only errors;
        // so is the host Clippy (decision 229, 2026-12-03), for the same reason on the host target.
        if let Some(app) = inactive_app(facts, &ws) {
            for kind in crate::gate_rows::inactive_skipped_lint_kinds() {
                out.push(Planned::Skip {
                    id: format!("{kind} {ws}"),
                    reason: SkipReason::InactiveApp(app.to_string()),
                });
            }
            out.push(host_clippy_row(&ws, all_features, facts));
            out.push(windows_clippy_row(&ws, all_features, facts));
            continue;
        }
        out.push(Planned::Run(gate(
            format!("fmt {ws}"),
            &ws,
            "cargo",
            &["fmt", "--all", "--check"],
            0,
            "format your own files (`rustfmt --edition 2024 <file>`; never `cargo fmt --all` while others edit), then re-run `./dev check --pre-push`".to_string(),
        )));
        out.push(host_clippy_row(&ws, all_features, facts));
        out.push(windows_clippy_row(&ws, all_features, facts));
    }
    if workspaces(plan).is_empty() {
        out.push(skip::not_reached(
            &proof,
            "fmt, clippy, lockfiles".into(),
            &NotReachedWhat::NoCargoWorkspace,
        ));
    } else {
        out.push(Planned::Skip {
            id: "doctests".into(),
            reason: SkipReason::NotHere(NotHere::DoctestsOff),
        });
    }
    if !dependents.is_empty() {
        out.push(Planned::Skip {
            id: "clippy dependents".into(),
            reason: SkipReason::NotHere(NotHere::CiCoversDependents(dependents.clone())),
        });
    }
    out.push(rule54(facts));
    out.extend(inactive_windows_unreached(plan, facts));
    out.extend(active_apps_row(facts));
    out.push(conformance(facts));
    out.push(conformance_tests(plan, facts));
    out.extend(commit_lint(change));
    out.extend(port_claims(change, facts));
    out.extend(unresolved_imports(change, facts));
    out.push(member_audits(change, facts));
    out.push(job_model(facts));
    out.push(goldens(facts));
    out.extend(overlap_tests(facts));
    out.extend(member_tests(plan, change, facts));
    out.extend(text_audits(plan, facts));
    let reaches_pitwall = plan["apps"].as_array().is_some_and(|a| a.iter().any(|x| x == "pitwall"));
    if reaches_pitwall && app_inactive(facts, "pitwall") {
        out.push(Planned::Skip {
            id: "pitwall-scripts, pitwall-deny".into(),
            reason: SkipReason::InactiveApp("pitwall".into()),
        });
    } else if reaches_pitwall {
        let mut args = vec!["--test".to_string()];
        args.extend(facts.pitwall_tests.iter().cloned());
        let mut g = gate(
            "pitwall-scripts".into(),
            "apps/pitwall",
            "node",
            &[],
            0,
            "run `cd apps/pitwall && node --test scripts/ci/*.test.mjs` and fix the test it names".into(),
        );
        g.args = args;
        out.push(if facts.pitwall_tests.is_empty() {
            Planned::Broken {
                id: "pitwall-scripts".into(),
                cause: "apps/pitwall/scripts/ci has no *.test.mjs file".into(),
                next: "restore the script tests or remove this gate from pre_push/gates/".into(),
            }
        } else {
            Planned::Run(g)
        });
        let mut d = gate("pitwall-deny".into(), "apps/pitwall", "cargo", &[], 1, String::new());
        let scope = super::deny::scope(change, "apps/pitwall");
        d.id = scope.label(&d.id);
        d.next = format!(
            "`cargo {}` in apps/pitwall names the finding; fix it or record it in deny.toml",
            scope.args().join(" ")
        );
        d.args = scope.args();
        d.notice = scope.notice("apps/pitwall");
        d.need = Need::Tool("cargo-deny".into());
        out.push(Planned::Run(d));
    } else {
        out.push(Planned::Skip {
            id: "pitwall-scripts, pitwall-deny".into(),
            reason: SkipReason::Untouched(Untouched::Pitwall),
        });
    }
    out.push(locks_guard(change, facts));
    out.push(moved_paths(change, facts));
    out.push(merge_check(change, facts));
    // C100 (ADR 0060) on every push, like the conformance row (ER-41; ER-42: a hand list of its inputs missed apps/*/paddock.ci.json,
    // so that is not kept). Checks landed unwired on 2026-11-12 (four) and 2026-11-17 (C138). `./dev gates check` is CI's own command;
    // 5 to 8 s, in parallel with the conformance tests (docs/benchmarks.md, "C100 in the push gate"). It blocks from its first run:
    // C100 is long established (0 findings on the real tree at 97176067c, `./dev gates check`, 2026-11-17) and the user asked for the
    // refusal (2026-11-17).
    out.push(dev_run(
        facts,
        Gate {
            args: strs(&["gates", "check"]),
            env: approval_stage_env(facts),
            ..gate(
                "gates-register".into(),
                "",
                "",
                &[],
                0,
                "fix the C100 finding printed above: its ::error line names the check and the fix (ADR 0060)".into(),
            )
        },
    ));
    // Dyno's wire fixtures (the UI contract) are regenerated from the Rust types when dyno-core's sources changed; a stale one
    // fails the push with the files named (apps/dyno/scripts/regen-wire-fixtures.sh runs cargo test). A generator: it runs whether
    // Dyno is active or not, as generated files stay current (ER-40).
    if change
        .files
        .iter()
        .any(|f| f.starts_with("apps/dyno/crates/dyno-core/src/") && f.ends_with(".rs"))
    {
        out.push(Planned::Run(Gate {
            heavy: true,
            ..gate(
                "dyno-wire-fixtures".into(),
                "",
                "sh",
                &["apps/dyno/scripts/regen-wire-fixtures.sh"],
                1,
                "update the *.contract.spec.ts the script names and commit the regenerated *.wire.json with it".into(),
            )
        }));
    } else {
        out.push(Planned::Skip {
            id: "dyno-wire-fixtures".into(),
            reason: SkipReason::Untouched(Untouched::DynoCore),
        });
    }
    out
}

/// The workspace of the developer tool itself.
pub const DEV_TOOL_WORKSPACE: &str = "tools/paddock-dev";

/// The workspaces the member gate tests: every Cargo workspace with a changed file of its own (documentation aside), `crates` when only
/// `.cargo/` (which every build of it reads) changed, and every workspace the plan reaches in full. Pure.
pub fn touched_workspaces(
    plan: &Value,
    change: &Change,
    declared: &Result<paddock_repo_graph::model::inputs::Inputs, String>,
) -> BTreeSet<String> {
    let code: Vec<String> = change.files.iter().filter(|f| !docs_only(f)).cloned().collect();
    let mut out = own_workspaces(plan, &code);
    if workspaces(plan).iter().any(|w| w == "crates") && code.iter().any(|f| f.starts_with(".cargo/")) {
        out.insert("crates".into());
    }
    // A file the declared inputs of `docs/repo-graph.toml` say reach paddock-dev (the workflows, actions and app contracts of
    // `ci-files-planner`) is a change of the tool's tests too, though no file of the workspace changed (decision 837 of 2026-12-21;
    // landings 58 and 59 and the reds of that night were such cases). Declarations that cannot be read: every code file counts (ER-33).
    if workspaces(plan).iter().any(|w| w == DEV_TOOL_WORKSPACE) && code.iter().any(|f| whole_tree::reaches_dev_project(f, declared)) {
        out.insert(DEV_TOOL_WORKSPACE.into());
    }
    // A workspace the plan reaches in full (`Members::All`: a file outside it, such as `dev` or a register under `docs/`, that its tests
    // read; the packages of one reached through Cargo alone are named) is tested whole, as CI runs it (ER-33, ER-8).
    if !code.is_empty() {
        let reach = crate::plan::reached_workspaces(plan);
        out.extend(
            workspaces(plan)
                .into_iter()
                .filter(|w| reach.members(w) == Some(crate::plan::Members::All)),
        );
    }
    out
}

/// A file that cannot change what Clippy or rustfmt say, narrowly (review P2-5): an `AGENTS.md`, a `README.md` or a file under a `docs/` folder.
/// A CHANGELOG, a notices file, a `.txt` or anything else stays a change (an `include_str!` can read it, and doc lints read doc comments).
fn lint_docs_only(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    matches!(name, "AGENTS.md" | "README.md") || path.starts_with("docs/") || path.contains("/docs/")
}

/// A file that cannot change what the tests say: documentation next to the code.
fn docs_only(path: &str) -> bool {
    [".md", ".txt", ".adoc"].iter().any(|e| path.ends_with(e))
}
