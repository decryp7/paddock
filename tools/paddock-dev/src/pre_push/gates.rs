//! The gates of one push, as data: which of ER-9's fast gates the change reaches (the planner's answer) and the exact command of each.
//! Pure: no process is started and no file is read here, so every verdict is tested with a plan and a list of files.
//!
//! Extension point for the per-commit gate (`./dev check --commits`, ADR 0038's 2026-11-08 amendment, X-3 in
//! docs/plans/ci-in-rust.md; it needs the user's yes and is not built): it calls [`plan_gates`] once per commit with that commit's
//! files and no ranges, in a worktree of its own. Nothing in this file depends on the push as a whole.

use super::skip::{self, NotHere, NotReachedWhat, ReachProof, SkipReason, Untouched};
use crate::cargo_target;
use paddock_ci_config::settings::PADDOCK_TEST_CONCURRENCY;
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
    /// The run is the member gate of `./dev merge check --gates` (`--member-gate`): the repository-wide audits run too.
    pub member_gate: bool,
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

/// The developer tools whose Clippy also runs for Windows here, through xwin on the Mac like `crates` (user, 2026-11-26): four Windows-only
/// CI failures in `tools/paddock-dev` in one day, the latest an import used only by `cfg(unix)` tests (dead code on Windows), found
/// only by CI's Windows leg. Selected by the plan like every other row: a tool the change reaches.
pub const WINDOWS_LINTED_TOOLS: &[&str] = &["tools/paddock-dev", "tools/throttle"];

/// Why a workspace gets no Windows lint here. An app opts in with `windowsClippy` in its `paddock.ci.json`; a workspace with no
/// such contract (a tool other than [`WINDOWS_LINTED_TOOLS`]) is linted by CI's own job on every OS leg, so on Windows natively.
pub(super) fn windows_skip_reason(ws: &str) -> String {
    if ws.starts_with("apps/") {
        "CI lints this workspace on the host OSes only (no windowsClippy in its paddock.ci.json)".into()
    } else {
        format!("{ws} has no paddock.ci.json contract: CI's own job runs cargo clippy on its Windows leg natively, so no xwin lint here")
    }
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
    let own = own_workspaces(plan, &change.files);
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
                next: "restore the script tests or remove this gate from pre_push/gates.rs".into(),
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
    out.push(merged_revert_intake(change, facts));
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

/// The host-target Clippy of a workspace (`cargo clippy`, `-D warnings`): the row of an active app, and of an inactive app the push
/// reaches too (the row table's `Inactive::Runs`, decision 229). A heavy row through sccache that runs beside the others (rank 2).
fn host_clippy_row(ws: &str, all_features: bool, facts: &Facts) -> Planned {
    let mut clippy: Vec<&str> = vec!["clippy", "--workspace", "--all-targets"];
    if all_features {
        clippy.push("--all-features");
    }
    clippy.extend(["--locked", "--", "-D", "warnings"]);
    let mut g = gate(
        format!("clippy {ws}"),
        ws,
        "cargo",
        &clippy,
        2,
        "fix the lints it printed (a Clippy that needs `--fix` runs on your own files only)".into(),
    );
    g.heavy = true;
    // The build folder goes in as cargo configuration, never as `CARGO_TARGET_DIR` (sccache hashes it: crate::cargo_target).
    match (&facts.target_dir, &facts.kept_targets) {
        (Some(dir), _) => g.args = cargo_target::with_target_dir(&g.args, dir.trim_end_matches('/')),
        (None, Some(k)) => g.args = cargo_target::with_target_dir(&g.args, &format!("{}/{}", k.trim_end_matches('/'), slug(ws))),
        (None, None) => {}
    }
    g.progress = super::progress::Progress::CargoJson;
    g.build_dir = Some(build_dir(facts, ws, None));
    Planned::Run(g)
}

/// The Windows Clippy of a workspace (`cargo xwin clippy`, `-D warnings`), or the skip that says why it has none: it exists for `crates`,
/// an app that opts in with `windowsClippy` and the developer tools of [`WINDOWS_LINTED_TOOLS`]. An inactive app's workspace gets it
/// too (the row table's `Inactive::Runs`, decision 218). A heavy row through sccache that runs beside the others (rank 3).
fn windows_clippy_row(ws: &str, all_features: bool, facts: &Facts) -> Planned {
    if !(all_features || facts.windows_clippy.contains(ws) || WINDOWS_LINTED_TOOLS.contains(&ws)) {
        return Planned::Skip {
            id: format!("clippy-windows {ws}"),
            reason: SkipReason::NotHere(NotHere::NoWindowsLint(ws.to_string())),
        };
    }
    let mut args: Vec<&str> = vec![
        "xwin",
        "clippy",
        "--target",
        "x86_64-pc-windows-msvc",
        "--workspace",
        "--all-targets",
    ];
    if all_features {
        args.push("--all-features");
    }
    args.extend(["--locked", "--", "-D", "warnings"]);
    let mut g = gate(
        format!("clippy-windows {ws}"),
        ws,
        "cargo",
        &args,
        3,
        "an import or helper used only by a unix-gated test is dead code on Windows (lessons.md, \"Windows-only assumptions in tests\"): gate it with cfg too. If rustup says the target is not installed: `rustup target add x86_64-pc-windows-msvc --toolchain <the channel in rust-toolchain.toml>` (the pinned toolchain has no extra targets until you add one)".into(),
    );
    g.heavy = true;
    g.need = Need::Tool("cargo-xwin".into());
    match (&facts.target_dir, &facts.kept_targets) {
        (Some(dir), _) => g.args = cargo_target::with_target_dir(&g.args, &format!("{}/xwin", dir.trim_end_matches('/'))),
        (None, Some(k)) => {
            g.args = cargo_target::with_target_dir(&g.args, &format!("{}/{}/xwin", k.trim_end_matches('/'), slug(ws)));
        }
        (None, None) => {}
    }
    g.progress = super::progress::Progress::CargoJson;
    g.build_dir = Some(build_dir(facts, ws, Some("xwin")));
    Planned::Run(g)
}

/// The Windows Clippy rows of the inactive apps that opt in (`windowsClippy`) and that the push's own rows do not name: one that the
/// plan does not reach is a skip with its reason, and when the plan lists no reach at all the row is NOT MEASURED, never a pass
/// (ER-33; the same stance as the `tests` row). An app reached through dependencies only is in the aggregate `clippy dependents` skip.
fn inactive_windows_unreached(plan: &Value, facts: &Facts) -> Vec<Planned> {
    let proof = ReachProof::of(plan);
    let reached = workspaces(plan);
    facts
        .windows_clippy
        .iter()
        .filter(|ws| inactive_app(facts, ws).is_some() && is_gate_workspace(ws))
        .filter_map(|ws| {
            let id = format!("clippy-windows {ws}");
            if proof.is_ok() && reached.contains(ws) {
                None
            } else {
                Some(skip::not_reached(&proof, id, &NotReachedWhat::InactiveWindowsClippy(ws.clone())))
            }
        })
        .collect()
}

/// The workspaces the member gate tests: every Cargo workspace with a changed file of its own (documentation aside), `crates` when only
/// `.cargo/` (which every build of it reads) changed, and every workspace the plan reaches in full. Pure.
pub fn touched_workspaces(plan: &Value, change: &Change) -> BTreeSet<String> {
    let code: Vec<String> = change.files.iter().filter(|f| !docs_only(f)).cloned().collect();
    let mut out = own_workspaces(plan, &code);
    if workspaces(plan).iter().any(|w| w == "crates") && code.iter().any(|f| f.starts_with(".cargo/")) {
        out.insert("crates".into());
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

/// The active set cannot be read (or names an app the tree does not have): every app's rows run (nothing is left out on a guess),
/// and this row is broken, so the push does not pass on it (ER-33). `None` when the set was read.
fn active_apps_row(facts: &Facts) -> Option<Planned> {
    facts.inactive.as_ref().err().map(|why| Planned::Broken {
        id: "active-apps".into(),
        cause: why.clone(),
        next: format!(
            "fix {} (`./dev plan --ci` reads the same file and stops on it too); every app's rows ran meanwhile",
            crate::active_apps::FILE
        ),
    })
}

/// Conformance's npm install is not usable: the row did not look (exit 6), which is not a finding in the change.
fn conformance_not_ready(id: &str, facts: &Facts) -> Option<Planned> {
    facts.conformance_env.as_ref().map(|cause| Planned::NotMeasured {
        id: id.to_string(),
        reason: format!("environment not ready: {cause}"),
        next: "run `npm ci --ignore-scripts -w conformance` in the main checkout, then re-run `./dev check --pre-push`; this is not a finding in your change".into(),
    })
}

/// Where this run is for the approvals ([`paddock_approvals::Stage`]): a developer's push is a branch push, the member gate of
/// `./dev merge check --gates` is the member gate. The rows that judge approvals (the Rust conformance checks and C100) read it from
/// the environment ([`crate::check::growth_approval::STAGE_ENV`]); a caller that sets nothing (CI) gets landing, the strictest.
fn approval_stage_env(facts: &Facts) -> Vec<(String, String)> {
    let stage = if facts.member_gate {
        paddock_approvals::Stage::MemberGate
    } else {
        paddock_approvals::Stage::BranchPush
    };
    vec![(crate::check::growth_approval::STAGE_ENV.to_string(), stage.name().to_string())]
}

/// The conformance row runs on every push, whatever changed and whatever the plan says (ER-41, user 2026-11-14): its checks read
/// app code, specs and workflows, and a check skipped on the change that brings in its class never sees it. The planner marks
/// conformance on every plan too (`conformance always runs`); this gate does not depend on that.
fn conformance(facts: &Facts) -> Planned {
    let id = "conformance".to_string();
    if let Some(p) = conformance_not_ready(&id, facts) {
        return p;
    }
    match &facts.conformance {
        // The contract was read and is well-formed; the gate runs it through the executor, as CI does (`./dev ci run conformance paddock`),
        // so a flag or field added to the contract reaches the push gate with no change here.
        Some(Ok(_)) => dev_run(facts, Gate {
            args: strs(&["ci", "run", "conformance", "paddock"]),
            env: approval_stage_env(facts),
            ..gate(id, "", "", &[], 0, "fix the finding it printed; the list of checks is the `conformance` field of conformance/paddock.ci.json (CI's \"Paddock itself\" step runs the same)".into())
        }),
        Some(Err(e)) => Planned::Broken { id, cause: e.clone(), next: "fix the `conformance` object in conformance/paddock.ci.json (app, root, only, strict)".into() },
        None => Planned::Broken { id, cause: "the conformance contract was not read".into(), next: "report this: the caller of plan_gates must fill Facts::conformance".into() },
    }
}

/// The conformance package's own tests (`cd conformance && npm test`), run through the executor as CI's conformance job does
/// (`./dev ci run conformance tests`, the `tests` list of conformance/paddock.ci.json). In a developer's push only when the change
/// reaches the conformance project for a reason of its own (the planner's reach, [`crate::plan::reaches_conformance`]: conformance/**,
/// a check's declared input, a workflow); the member gate runs them whatever changed, because a test there reads the whole tree
/// (lib-usage.test.mjs failed on fix/spotter-release-plan-verdict, 2026-11-14, while its touched-file tests passed). User,
/// 2026-11-24: the row was 154 of the push gate's ~575 row-minutes a day.
///
/// Blocking since its first green run on the real tree (ER-41): `./dev check --pre-push --refs-from-stdin --remote origin` on
/// ci/conformance-every-change, 2026-11-14 (6002697d3: 71.1 s; the hook's run on the push of c84694951: 70.6 s), recorded in
/// docs/benchmarks.md, "Conformance tests in the push gate". A local gate has no CI run id; the benchmark section is its record.
///
/// [`CONFORMANCE_TEST_CONCURRENCY`] caps the test processes (conformance/test/run-tests.mjs reads it; CI leaves it unset).
/// The conformance tests' share of the machine in the push gate (ER-24): uncapped, `node --test` starts one process per core
/// (about 13 on the 14-core Mac mini) beside the Clippy rows; the gate runs at most three rows at a time.
const CONFORMANCE_TEST_CONCURRENCY: &str = "4";

fn conformance_tests(plan: &Value, facts: &Facts) -> Planned {
    let id = "conformance-tests";
    if !facts.member_gate && !crate::plan::reaches_conformance(plan) {
        return Planned::Skip {
            id: id.into(),
            reason: SkipReason::Untouched(Untouched::Conformance),
        };
    }
    // The phase also compiles paddock-dev's contracts tests: the executor puts this build folder on that line as cargo configuration
    // (never a CARGO_* variable) and the gate runs through heavy (ER-24), compiling through the local sccache.
    let mut env: Vec<(String, String)> = vec![(PADDOCK_TEST_CONCURRENCY.name.into(), CONFORMANCE_TEST_CONCURRENCY.into())];
    match (&facts.target_dir, &facts.kept_targets) {
        (Some(d), _) => env.push((crate::ci_run::GATE_TARGET_DIR.into(), d.trim_end_matches('/').to_string())),
        (None, Some(k)) => env.push((
            crate::ci_run::GATE_TARGET_DIR.into(),
            format!("{}/tools-paddock-dev", k.trim_end_matches('/')),
        )),
        (None, None) => {}
    }
    conformance_not_ready(id, facts).unwrap_or_else(|| {
        dev_run(
            facts,
            Gate {
                args: strs(&["ci", "run", "conformance", "tests"]),
                heavy: true,
                env,
                ..gate(
                    id.into(),
                    "",
                    "",
                    &[],
                    0,
                    "fix the test it names (`cd conformance && npm test`; CI's conformance job runs the same)".into(),
                )
            },
        )
    })
}

/// The nextest profile that selects the repository-wide audits (`tools/paddock-dev/.config/nextest.toml`, its `default-filter`): the
/// one place that lists them (ER-42), so a new audit is one line there and the gate and its tests read the same list.
pub const AUDIT_PROFILE: &str = "member-audits";

/// The two parts of the audit profile's `default-filter`: the leading `(binary(it) & ( ... ))` group (the audits of `tests/it`) and the
/// rest (clauses that select tests of the tool's own modules by name: the source audits `no_source_file_*`). Pure text in, text out;
/// `None` when the filter does not start with such a group (the guards of both parts read the filter through this one function, ER-42).
pub fn split_audit_filter(filter: &str) -> Option<(String, String)> {
    let f = filter.trim();
    if !f.starts_with("(binary(it)") {
        return None;
    }
    let mut depth = 0usize;
    for (i, c) in f.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((f[..=i].to_string(), f[i + 1..].trim().to_string()));
                }
            }
            _ => {}
        }
    }
    None
}

/// The only paths no audit reads, declared once: prose of the design record. Every audit that scans the tree
/// (`safe_remove_lint`, `cargo_target_lint`, the live checks, the plan against the real graph, the registers) reads code, config,
/// registers or workflows, so a change outside this list can reach one. A path is added here only with the audit's test showing it.
pub const AUDIT_BLIND: &[&str] = &["docs/adr/", "docs/research/", "docs/plans/", "docs/planned/", "docs/wiki/"];

/// The nextest filter of a developer's push: the profile's audits minus the whole-repository cost classes (`graph_`, `tree_`), by the
/// one definition of the classes ([`crate::test_cost::Class`], ER-22). The profile's `default-filter` still applies (nextest ANDs them).
pub fn audit_dev_filter() -> String {
    let classes: Vec<String> = crate::test_cost::Class::ALL.iter().map(|c| c.filter()).collect();
    format!("not ({})", classes.join(" | "))
}

/// True when the change is known (a base is set), has files, and every file is under [`AUDIT_BLIND`]: then no audit can see it.
/// An unknown base or an empty list is never blind (fail closed, ER-33).
fn audit_blind(change: &Change) -> bool {
    change.base.is_some() && !change.files.is_empty() && change.files.iter().all(|f| AUDIT_BLIND.iter().any(|p| f.starts_with(p)))
}

/// The audits of `tools/paddock-dev/tests/it`: tests that read the whole tree (the allow-list parity, the cargo-target lint, the
/// parity corpus, the plan against the tree, the golden checks). A member's own touched-file tests never see a clash between two
/// members' changes in them; on the merged tree they do (train 13: local-sccache's audits against golden-checked-when-made's code, the
/// allow-list parity against C135, the parity corpus against test-env-builder; each first showed in the train-wide nextest run, ER-8).
///
/// Runs in the member gate whatever changed (ER-41), and in a developer's push unless every changed file is prose no audit reads
/// ([`AUDIT_BLIND`]): the audits scan the whole tree (the tool's sources, the shared crates, conformance, the registers, the
/// workflows), so a push that skipped them let `safe_remove_lint` fail only in the train, twice on 2026-11-28 (ER-9, ER-53).
/// A developer's push runs the source audits only ([`audit_dev_filter`]: not the `graph_` and `tree_` cost classes, which are
/// about 90% of the 105 s the profile takes warm and are the planner's own reading of the real graph); the member gate runs all of
/// them (docs/benchmarks.md, "Member audits in a developer's push"). Blocking: the audits are established tests, not a new check
/// (user, 2026-11-17). `--no-tests=fail` makes a filter that selects nothing a
/// failure, never a pass (ER-33); `RUSTUP_AUTO_INSTALL=0` stops a probe from installing a toolchain (ER-45).
fn member_audits(change: &Change, facts: &Facts) -> Planned {
    if !facts.member_gate && audit_blind(change) {
        return Planned::Skip {
            id: "member-audits".into(),
            reason: SkipReason::ProseOnly,
        };
    }
    let mut g = Gate {
        heavy: true,
        need: Need::Tool("cargo-nextest".into()),
        env: vec![("RUSTUP_AUTO_INSTALL".into(), "0".into())],
        ..gate(
            "member-audits".into(),
            "tools/paddock-dev",
            "cargo",
            &["nextest", "run", "--profile", AUDIT_PROFILE, "--locked", "--no-tests=fail"],
            4,
            format!(
                "fix the audit it names, or the change that clashes with it; re-run `cd tools/paddock-dev && cargo nextest run --profile {AUDIT_PROFILE}` (the list is the profile's default-filter in tools/paddock-dev/.config/nextest.toml)"
            ),
        )
    };
    // The build folder goes in as cargo configuration, never as `CARGO_TARGET_DIR` (sccache hashes it: crate::cargo_target). `cargo nextest`
    // is not a builtin cargo subcommand, so `with_target_dir` would not place it; nextest takes `--config` itself, after `run`.
    let dir = match (&facts.target_dir, &facts.kept_targets) {
        (Some(d), _) => Some(d.trim_end_matches('/').to_string()),
        (None, Some(k)) => Some(format!("{}/tools-paddock-dev", k.trim_end_matches('/'))),
        (None, None) => None,
    };
    if let Some(dir) = dir {
        g.args.splice(2..2, ["--config".to_string(), cargo_target::config_value(&dir)]);
    }
    if !facts.member_gate {
        g.args.extend(["-E".to_string(), audit_dev_filter()]);
    }
    Planned::Run(g)
}

/// The member gate's test row: this program's `ci test-cache run` (ADR 0116, ER-49), which runs CI's `ci` profile nextest command ([`crate::test_cache::cmd`], `--no-tests=fail` unless reuse left nothing to run, every feature in `crates`, an app's own nextest configuration) with each package
/// whose inputs did not change since a green run left out and its pass stored when it passes whole. Reuse is on only when
/// `docs/test-cache.toml` has recorded two clean shadow runs; until then every package runs and the passes are recorded (shadow). The build
/// folder goes in as cargo configuration (`--build-dir`), never as `CARGO_TARGET_DIR` (sccache hashes it).
fn test_cache_args(ws: &str, facts: &Facts, filter: &str) -> Vec<String> {
    let mut args = strs(&["ci", "test-cache", "run", "--workspace", ws]);
    if facts.target_dir.is_some() || facts.kept_targets.is_some() {
        args.extend(["--build-dir".to_string(), build_dir(facts, ws, None)]);
    }
    if let Some(cfg) = facts.nextest_config.get(ws) {
        let up = "../".repeat(ws.split('/').filter(|p| !p.is_empty()).count());
        args.extend(["--nextest-config".to_string(), format!("{up}{cfg}")]);
    }
    if !filter.trim().is_empty() {
        args.extend(["--filter".to_string(), filter.to_string()]);
    }
    args
}

/// The tests of `ws` its host run selects: the plan's reached packages as CI's member run narrows them ([`Facts::test_filters`]).
fn reached_filter<'a>(ws: &str, facts: &'a Facts) -> &'a str {
    facts.test_filters.get(ws).map(String::as_str).unwrap_or("")
}

/// One workspace's host tests through the test cache (`ci test-cache run`), narrowed by `filter` (empty: the whole workspace): the one
/// builder of the `tests <ws>` and `overlap-tests <ws>` rows (ER-22).
fn tests_gate(id: String, ws: &str, facts: &Facts, filter: &str, next: String) -> Gate {
    let mut g = Gate {
        heavy: true,
        need: Need::Tool("cargo-nextest".into()),
        // The stage too: a host test may judge an approval (the real-time-window register's growth test reads the user's record).
        env: [("RUSTUP_AUTO_INSTALL".to_string(), "0".to_string())]
            .into_iter()
            .chain(approval_stage_env(facts))
            .collect(),
        ci_env: true,
        ..gate(id, "", "", &[], 5, next)
    };
    g.args = test_cache_args(ws, facts, filter);
    g.build_dir = Some(build_dir(facts, ws, None));
    // The row's tests may record that they could not look (`paddock_testkit::not_measured`); the executor reads the file after the run.
    g.reads_not_measured = true;
    g.flaky = Some(Box::new(super::flaky::Grading {
        workspace: ws.to_string(),
        reach: facts.flaky_reach.clone(),
    }));
    g
}

/// The `overlap-tests` rows (ER-21: three times a member green alone broke on the combined tree): `merge sync-member` names the
/// packages the member and main both changed ([`Facts::overlap`]), and the sync tip runs exactly those packages' tests, one row per
/// workspace, on this host. No package in common skips the row with the reason; an overlap that could not be told is not measured
/// (ER-33), never a pass. A developer's push does not ask, so it skips. Only workspaces
/// the push gate tests ([`is_gate_workspace`], the same set as `tests <ws>`) are targets: a cargo-fuzz workspace has no nextest `ci`
/// profile. Blocking from the start (user, 2026-11-28, in chat): a failing row ends sync-member non-zero; the tests are CI's own
/// established tests, not a new check. Measured in docs/benchmarks.md, "the overlap-tests row in sync-member".
fn overlap_tests(facts: &Facts) -> Vec<Planned> {
    use super::overlap::Overlap;
    let id = || "overlap-tests".to_string();
    match &facts.overlap {
        Overlap::NotAsked => vec![Planned::Skip {
            id: id(),
            reason: SkipReason::NotHere(NotHere::SyncMemberOnly),
        }],
        Overlap::Unknown(why) => vec![Planned::NotMeasured {
            id: id(),
            reason: format!("the packages both the member and main changed could not be told: {why}"),
            next: "run the tests of the packages both sides changed yourself (`./dev plan <fork point> --explain` and the member's plan name them); this is not a finding in your change".into(),
        }],
        Overlap::Packages(by_ws) if !by_ws.keys().any(|ws| is_gate_workspace(ws)) => vec![Planned::Skip {
            id: id(),
            reason: SkipReason::NotHere(NotHere::OverlapDisjoint),
        }],
        Overlap::Packages(by_ws) => by_ws
            .iter()
            .filter(|(ws, _)| is_gate_workspace(ws))
            .map(|(ws, names)| {
                if let Some(reason) = inactive_app(facts, ws).map(|_| SkipReason::InactiveApp(app_of_workspace(ws).unwrap_or(ws).to_string())) {
                    return Planned::Skip { id: format!("overlap-tests {ws}"), reason };
                }
                // `All` (the other side reaches the whole workspace and so does this one): no filter, every test of it.
                let list = names.names().map(|n| n.iter().cloned().collect::<Vec<_>>());
                let (filter, what) = match &list {
                    Some(l) => (crate::plan_ci::package_filterset(l), l.join(", ")),
                    None => (String::new(), format!("the whole {ws} workspace")),
                };
                dev_run(
                    facts,
                    tests_gate(
                        format!("overlap-tests {ws}"),
                        ws,
                        facts,
                        &filter,
                        format!("a test of {what} fails on the sync tip (the member merged with main): fix it on the member, then re-sync"),
                    ),
                )
            })
            .collect(),
    }
}

/// The member gate's tests (user, 2026-11-25): the full nextest `ci` profile of every Cargo workspace the member touches (a workspace
/// with a changed file of its own, documentation aside), on this host (`tests <ws>`). The Linux tests, with the orphan guardian's
/// acting tests as uid 65534, are CI's Linux jobs on the Linux runner: no VM or container starts on this Mac (user, 2026-11-26;
/// docs/rules.md rule 101), so there is no `tests-linux` row. A developer's push runs the same rows (user decision 164, 2026-11-29: four
/// times a branch passed its author's push and failed the train's member gate on a host test the push skipped), narrowed to the packages
/// the change reaches ([`Facts::test_filters`]) and through the test cache, which reuses a trusted pass record. A docs-only change skips
/// them with the reason; a plan without a reach is not measured. An inactive app's rows are skipped and named. A missing nextest is not measured, never a pass.
/// Blocking from the start: the tests are CI's own established tests, not a new check (user, 2026-11-25). Measured in
/// docs/benchmarks.md, "Member gate: CI tests of the touched workspaces".
fn member_tests(plan: &Value, change: &Change, facts: &Facts) -> Vec<Planned> {
    // The reach cannot be read (the plan has no per-workspace package list): nothing is known about what to test, which is
    // "not measured" and never a pass or a skip (ER-33).
    if !crate::plan::reached_workspaces(plan).listed {
        return vec![Planned::NotMeasured {
            id: "tests".into(),
            reason: "the planner gave no per-workspace package list, so the packages the change reaches are unknown".into(),
            next: "run `./dev plan origin/main --explain` to see the plan's error, or run the nextest `ci` profile of the touched workspaces yourself; this is not a finding in your change".into(),
        }];
    }
    let (candidates, off): (BTreeSet<String>, BTreeSet<String>) = touched_workspaces(plan, change)
        .into_iter()
        .partition(|ws| inactive_app(facts, ws).is_none());
    let mut out: Vec<Planned> = Vec::new();
    for ws in &off {
        out.push(Planned::Skip {
            id: format!("tests {ws}"),
            reason: SkipReason::InactiveApp(app_of_workspace(ws).unwrap_or(ws).to_string()),
        });
    }
    if candidates.is_empty() {
        if off.is_empty() {
            out.push(Planned::Skip {
                id: "tests".into(),
                reason: SkipReason::DocsOnly,
            });
        }
        return out;
    }
    for ws in &candidates {
        out.push(dev_run(
            facts,
            tests_gate(
                format!("tests {ws}"),
                ws,
                facts,
                reached_filter(ws, facts),
                "fix the test it names (its failed tests and first panic are above), then re-run the member gate".into(),
            ),
        ));
    }
    out
}

/// The `text-audits` rows (user decision 270, 2026-12-05, option B; ER-33, ER-52): an inactive app's tests that read the source text of
/// files outside the app (`textAudits` in its `paddock.ci.json`, [`crate::text_audits`]) run here when the change touches a file they
/// read, because CI plans nothing of an inactive app (the shared change passed its own trial and failed only on the rule-54 run). One row
/// per app workspace runs exactly those tests (`package(=p) & test(=t)`) on this host through the one tests builder ([`tests_gate`]). An
/// active app's audits are left to its CI jobs and the `tests` row; a change that touches no read file skips the row with the reason.
/// A missing nextest is not measured, never a pass. Blocking from the start: these are the app's own established tests, not a new check; the
/// completeness of the declarations is C189's, which is report-only (ER-41). Cost measured in docs/benchmarks.md, "text-audits row".
fn text_audits(plan: &Value, facts: &Facts) -> Vec<Planned> {
    let mut by_ws: std::collections::BTreeMap<String, Vec<crate::text_audits::Reached>> = std::collections::BTreeMap::new();
    for hit in crate::text_audits::from_plan(plan) {
        if app_inactive(facts, &hit.app) {
            by_ws.entry(hit.workspace.clone()).or_default().push(hit);
        }
    }
    if by_ws.is_empty() {
        return vec![Planned::Skip {
            id: "text-audits".into(),
            reason: SkipReason::Untouched(Untouched::TextAudits),
        }];
    }
    by_ws
        .into_iter()
        .map(|(ws, hits)| {
            let filter = hits
                .iter()
                .map(|h| format!("(package(={}) & test(={}))", h.package, h.test))
                .collect::<Vec<_>>()
                .join(" | ");
            let names: Vec<&str> = hits.iter().map(|h| h.test.as_str()).collect();
            dev_run(
                facts,
                tests_gate(
                    format!("text-audits {ws}"),
                    &ws,
                    facts,
                    &filter,
                    format!(
                        "a test that reads shared files as text failed ({}): fix the shared file or the test, then run the row again; CI does not run this app's tests (it is inactive)",
                        names.join(", ")
                    ),
                ),
            )
        })
        .collect()
}

/// The rule54 row (user decision 340, 2026-12-09; ER-21, third instance): a branch that reaches a release app through a shared crate or an
/// inactive app's build inputs and holds no green apps-on trial of its head says `rule54: needed (<apps>)` with the command that makes
/// it, NOT MEASURED and never a pass (ER-33). The member gate (`merge check --gates`) is what refuses the member; this is the early
/// notice, in a developer's push and in `merge ready-check`, so the trial is made before the train and not after it (the paddock-proc fix,
/// `fix/ci-nextest-not-measured` and `feat/setup-tests-seam-accounts` arrived without one). A push cannot hold the trial of its own
/// pushed head, so the push gate does not stop on it ([`crate::gate_rows::RowKind::advisory_at_push`]).
fn rule54(facts: &Facts) -> Planned {
    use crate::merge_check::member_rule54::Reach;
    let id = "rule54".to_string();
    match &facts.rule54 {
        Rule54Fact::NotAsked => Planned::Skip {
            id,
            reason: SkipReason::NotHere(NotHere::Rule54Elsewhere),
        },
        Rule54Fact::Read(Err(why)) => Planned::NotMeasured {
            id,
            reason: format!("rule54: not measured ({why})"),
            next: "run `./dev plan origin/main --explain` and `./dev ci trial-verdict --help`; this is not a finding in your change".into(),
        },
        Rule54Fact::Read(Ok(Reach::NotApplicable)) => Planned::Skip {
            id,
            reason: SkipReason::Untouched(Untouched::ReleaseReach),
        },
        Rule54Fact::Read(Ok(Reach::Held(run))) => Planned::Skip {
            id,
            reason: SkipReason::Held(format!(
                "a green trial of this head with the apps it reaches switched on is held{} (decision 306)",
                run.map_or(String::new(), |r| format!(", run {r}"))
            )),
        },
        Rule54Fact::Read(Ok(Reach::Needed { apps, why, next } | Reach::Unstarted { apps, why, next })) => Planned::NotMeasured {
            id,
            reason: Reach::needed_line(apps, why),
            next: next.clone(),
        },
        Rule54Fact::Read(Ok(Reach::Running { run, apps })) => Planned::NotMeasured {
            id,
            reason: Reach::needed_line(
                apps,
                &format!(
                    "its apps-on trial is still running{}",
                    run.map_or(String::new(), |r| format!(" (run {r})"))
                ),
            ),
            next: "wait for it (`./dev wait --ci-run <id> --max <duration>`), then run this again; a running trial is not a pass".into(),
        },
    }
}

/// The shared-crate dependency guard (`./dev locks guard`): the workspace hack, the resolved features of the watched crates and every
/// lockfile agree with the manifests. A dependency added to a shared crate changed all three twice (`toml`, then `oxc` and `syn` in
/// paddock-repo-graph), found only in CI each time. Runs when a manifest, a lockfile, the hack config or its pins file changed (the
/// files that can bring in its class, ER-41); a push of other files skips it with the reason. Report-only until its first green run on
/// the real tree (`locks_guard::MODE`, where its first green run is recorded): the guard prints warnings and exits 0, so this row passes.
fn locks_guard(change: &Change, facts: &Facts) -> Planned {
    let reaches = |f: &str| {
        let name = f.rsplit('/').next().unwrap_or(f);
        name == "Cargo.toml" || name == "Cargo.lock" || name == "hakari.toml" || f == crate::locks_guard::PINS_FILE
    };
    if !change.files.iter().any(|f| reaches(f)) {
        return Planned::Skip {
            id: "locks-guard".into(),
            reason: SkipReason::Untouched(Untouched::Manifests),
        };
    }
    dev_run(
        facts,
        Gate {
            args: strs(&["locks", "guard"]),
            ..gate(
                "locks-guard".into(),
                "",
                "",
                &[],
                1,
                "read the warning it printed: a dependency added to a shared crate changed the workspace hack, a watched crate's features or a lockfile; regenerate with `./dev locks sync` and `./dev locks guard --write` and commit them with the change".into(),
            )
        },
    )
}

/// The moved-path row (C183, user decision 2026-11-28): a push that renames or deletes a file runs the one check that finds the path
/// registers still naming it, in seconds, before the full conformance run would (ER-9, ER-53: only a full conformance run caught it,
/// twice in the paddock-dev split, one gate round each). Report-only until its first green run (ER-41): the check prints warnings and
/// the row passes. The row is `./dev check run --only C183`; the same check also runs in the conformance row on every push.
fn moved_paths(change: &Change, facts: &Facts) -> Planned {
    if !change.moved {
        return Planned::Skip {
            id: "moved-paths".into(),
            reason: SkipReason::Untouched(Untouched::Renames),
        };
    }
    dev_run(
        facts,
        Gate {
            args: strs(&["check", "run", "--only", "C183"]),
            env: approval_stage_env(facts),
            ..gate(
                "moved-paths".into(),
                "",
                "",
                &[],
                0,
                "a path register still names a file this push renamed or deleted: the warning names the register line and `moved to <new path>` or `deleted`; edit that line (C183, docs/gates.toml)".into(),
            )
        },
    )
}

/// The merged-revert-intake row (user decision 224, 2026-12-02; ER-21, train au): a merge in the pushed range that brings in a revert of
/// a merge its own branch held took that work out (a branch merged two fixes, then main, which had reverted them). One `::warning::` per
/// lost merge, from the reader the train merge check uses (`./dev merge intake-reverts`, one process for every pushed range). Whatever
/// changed (ER-41): the class comes from history, not from files. Report-only until its first green run on the real tree is recorded
/// (`merged_intake::REVIEW_BY`, review 2026-12-16): the command exits 0, so this row passes.
fn merged_revert_intake(change: &Change, facts: &Facts) -> Planned {
    if change.ranges.is_empty() {
        return Planned::Skip {
            id: "merged-revert-intake".into(),
            reason: SkipReason::Untouched(Untouched::NoMergeToRead),
        };
    }
    let mut args = strs(&["merge", "intake-reverts"]);
    for r in &change.ranges {
        args.extend(["--range".to_string(), r.clone()]);
    }
    dev_run(
        facts,
        Gate {
            args,
            ..gate(
                "merged-revert-intake".into(),
                "",
                "",
                &[],
                0,
                "read the warning it printed: a merge of this push brought in a revert of work this branch had merged; re-merge that branch or `git revert` the revert after the merge".into(),
            )
        },
    )
}

/// The golden row, widened (ER-21: three times in two days a change altered what a generated golden records and only a CI trial went red;
/// decision 228, 2026-12-03: the yank train regenerated 20 Cargo.lock files, THIRD_PARTY_NOTICES went stale and neither the push nor the
/// member gate ran `gen check`): `./dev gen check --only <ids>` for the entries of `docs/generators.toml` the change reaches
/// ([`Facts::goldens`]): lockfiles, notices, catalogues and goldens, only those the change touches, each by its declared inputs. A golden
/// prints the exact bless command from its `regenerate` line, a stale generated file its regenerate command. A change that reaches none
/// skips the row with the reason. The row keeps its id `goldens` (one mechanism, ER-22; the member gate's `sync-member` runs the same
/// row). Whatever changed (ER-41): the inputs are declared next to the generator, not guessed here. Blocking from the start: `gen check` is
/// CI's own check. Measured in docs/benchmarks.md, "Golden row in the push gate".
fn goldens(facts: &Facts) -> Planned {
    match &facts.goldens {
        Err(why) => Planned::NotMeasured {
            id: "goldens".into(),
            reason: format!("which generators the change reaches could not be told: {why}"),
            next: "run `./dev gen check --all` (it runs every generator and golden), or fix the cause above; this is not a finding in your change".into(),
        },
        Ok(ids) if ids.is_empty() => Planned::Skip {
            id: "goldens".into(),
            reason: SkipReason::Untouched(Untouched::Goldens),
        },
        Ok(ids) => dev_run(
            facts,
            slot_child(
                facts,
                Gate {
                    args: strs(&["gen", "check", "--only", &ids.join(",")]),
                    ..gate(
                        "goldens".into(),
                        "",
                        "",
                        &[],
                        3,
                        format!(
                            "a generated file or golden is stale: the line above names it and its regenerate or bless command (the `regenerate` of {} in docs/generators.toml); run it on your machine, review the diff and commit it with the change",
                            ids.join(", ")
                        ),
                    )
                },
            ),
        ),
    }
}

/// ADR 0123 §7: `./dev ci job-model check`, the member gate's copy of the plan job's step, so a layout change in ci.yml (a job without
/// the rerun gate, a name two legs share) fails before a train and not in its CI run (ER-9, ER-53). Whatever changed (ER-41): the
/// planner's legs and the action files can break it as well as ci.yml. Report-only until its first green run on the real tree is
/// recorded (`ci_job_model::BLOCKING`): the command prints warnings and exits 0, so this row passes.
fn job_model(facts: &Facts) -> Planned {
    if !facts.member_gate {
        return Planned::Skip {
            id: "job-model".into(),
            reason: SkipReason::NotHere(NotHere::MemberGateOnly),
        };
    }
    dev_run(
        facts,
        Gate {
            args: strs(&["ci", "job-model", "check"]),
            ..gate(
                "job-model".into(),
                "",
                "",
                &[],
                1,
                "read the warning it printed: ci.yml's job layout broke a convention or two legs render one name (ADR 0123 section 7); fix ci.yml, docs/repo-graph.toml [ci.jobs] or the planner".into(),
            )
        },
    )
}

/// User decision 400: the registrations a module or setting needs (C175 settings declaration, C178 layers.toml, the declaration table's
/// order), read together in seconds and planned before every build, so a layer-rule break (C178 caught one builder's branches three
/// times) fails first. The conformance row still runs the same checks on the whole tree.
fn registrations(facts: &Facts) -> Planned {
    dev_run(
        facts,
        Gate {
            args: strs(&["check", "registrations"]),
            ..gate(
                "registrations".into(),
                "",
                "",
                &[],
                0,
                "read the list it printed: each line names the register, the place and the writer (`./dev new module <path>`, `./dev new setting <NAME>`) or the layer move to make".into(),
            )
        },
    )
}

/// Decision 402: a push that deletes a JavaScript or shell tooling file needs a claim on origin for it (`./dev port guard`). One row
/// per pushed range; nothing deleted is a pass with no network use. An unreadable origin is not measured (the command exits 6).
fn port_claims(change: &Change, facts: &Facts) -> Vec<Planned> {
    if change.ranges.is_empty() {
        return vec![Planned::Skip {
            id: "port-claims".into(),
            reason: SkipReason::Untouched(Untouched::OwnCommits),
        }];
    }
    change
        .ranges
        .iter()
        .map(|range| {
            let id = if change.ranges.len() == 1 {
                "port-claims".to_string()
            } else {
                format!("port-claims {range}")
            };
            dev_run(
                facts,
                Gate {
                    args: strs(&["port", "guard", "--range", range]),
                    ..gate(
                        id,
                        "",
                        "",
                        &[],
                        0,
                        "claim the port first: `./dev port claim <check id or file>` (one builder ports one file), then push again".into(),
                    )
                },
            )
        })
        .collect()
}

fn commit_lint(change: &Change) -> Vec<Planned> {
    if change.ranges.is_empty() {
        return vec![Planned::Skip {
            id: "commit-lint".into(),
            reason: SkipReason::Untouched(Untouched::OwnCommits),
        }];
    }
    change
        .ranges
        .iter()
        .map(|range| {
            let id = if change.ranges.len() == 1 {
                "commit-lint".to_string()
            } else {
                format!("commit-lint {range}")
            };
            Planned::Run(gate(
                id,
                "",
                "node",
                &["conformance/bin/paddock-conformance.mjs", "commit-lint", "--range", range],
                0,
                "reword the commit it names (a Conventional Commit subject of at most 100 characters; no trailers the rules forbid)".into(),
            ))
        })
        .collect()
}

/// A file that cannot change what Clippy says: documentation next to the code.
fn docs_only(path: &str) -> bool {
    [".md", ".txt", ".adoc"].iter().any(|e| path.ends_with(e))
}

/// What CI runs on a branch that the push gate does not, with the reason; printed with every run (ADR 0038 §3: the gate prints
/// the difference). Each line is a gap to close by a work package or a decision, not a promise that CI will not find it.
pub const NOT_RUN: &[(&str, &str)] = &[
    (
        "cargo hakari verify (workspace hack)",
        "needs the CI image's pinned cargo-hakari; WP-3 moves it into the contract. The `locks-guard` row runs `cargo hakari generate --diff` when a manifest changed (report-only)",
    ),
    (
        "cargo machete (unused dependencies)",
        "needs the CI image's pinned cargo-machete; WP-3",
    ),
    (
        "cargo deny outside Pitwall",
        "each workspace's deny.toml is checked by CI only; WP-3",
    ),
    (
        "lint and type-check of touched TypeScript (eslint, tsc)",
        "per-project commands live in YAML until WP-3's contracts",
    ),
    (
        "Linux Clippy and Linux tests, the guardian's acting tests as uid 65534",
        "CI-owned: the Linux jobs on the Linux runner; no VM or container starts on this Mac (user, 2026-11-26)",
    ),
    (
        "Clippy and the Windows lint of workspaces reached only through dependencies",
        "CI covers them (ER-9 overlap); only workspaces with a changed file of their own are linted here",
    ),
    (
        "vitest and Playwright in a developer's push; Windows tests anywhere locally",
        "slower local checks run beside CI after dispatch (ER-9); the nextest `ci` profile of every touched Cargo workspace runs on this host (`tests <ws>`, narrowed to the reached packages, through the test cache; a developer's push too since user decision 164, 2026-11-29) with the repository-wide audits (`member-audits`); Windows stays CI's. Doctests run nowhere (the `doctests` row)",
    ),
];
