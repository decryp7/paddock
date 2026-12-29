//! The gate rows as ONE declared table (user decision 220, 2026-12-02; ER-22, ER-40, ER-42): which rows exist, which are slow, which
//! a scratch push leaves out, which read the base's files, which `merge sync-member` selects, requires or expects, and how an
//! inactive app's set treats each. Every list that used to name rows by hand (the pass record's row set, the per-workspace id prefixes,
//! the slow-row test, the scratch push's skipped rows, the two reuse classes, the sync-member selectors) is read from [`ROWS`].
//!
//! A new row is one entry here (open/closed); the planner's own test (`the_row_set_of_a_pass_record_...`) fails when a row the planner
//! can plan has no entry, so a missing entry is a red test and not a silent default. Pure data and lookups: no process, no file.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

/// Whether a repository-wide row's reuse key holds the base's tip ([`crate::pre_push::reuse::Class`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reads {
    /// Not a repository-wide row (its class comes from its workspace, or its result is never reused).
    Nothing,
    /// It reads the base's files (baselines, allow lists, the gate register's date history): a landing that moves the base runs it again.
    Base,
    /// It reads only the tree: the merge base is in its key, so a landing that moves only the base's tip keeps its pass.
    Tree,
}

/// What `./dev merge sync-member` does with a row ([`crate::merge_check::static_rows`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sync {
    /// Not one of the fast static rows run on the sync tip.
    No,
    /// Run on the sync tip (an `--only` selector).
    Selected,
    /// Run on the sync tip, and a pass needs this row to say `passed` (an answer without it is not measured, ER-33).
    Required,
    /// Run on the sync tip, and the answer must name it, passed or skipped with a reason (an answer without it is not measured, ER-33).
    Present,
}

/// How an inactive app's set ([`crate::pre_push::gates::Facts::inactive`]) treats the row of one of its workspaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inactive {
    /// The row runs for an inactive app too (a generated file stays current, ER-40).
    Runs,
    /// The row is left out and named with [`crate::pre_push::gates::inactive_reason`], never a pass.
    Skipped,
}

/// Where a row may run (user decision 481a, 2026-12-16; docs/plans/remote-gate-rows.md): the Mac, or also an idle CI runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remote {
    /// Local only: a fast static row, or one that needs the Mac.
    No,
    /// Split (ER-52): the Linux job runs every reached package, the Mac only the packages the derived OS placement marks for macOS. The
    /// row passes only when both halves are measured and pass.
    Split,
}

/// One kind of gate row.
#[derive(Debug, Clone, Copy)]
pub struct RowKind {
    /// A fixed row's whole id, or a per-workspace row's first word (its id is `<name> <workspace>`).
    pub name: &'static str,
    /// The row is planned once per Cargo workspace (`clippy crates`); the bare name may also stand for the skip of all of them.
    pub per_workspace: bool,
    /// A slow row (`--set slow`: the host tests): left out of `--set fast` and of a developer's push, because CI runs the same tests on
    /// the same commit. Only where the row has a [`CiHome`] ([`is_slow`]); a row CI does not run is never slow.
    pub slow: bool,
    /// A push to `main` runs this row when it is due, because CI does not run it for the reach (decision 550): `text-audits` (CI plans nothing
    /// of an inactive app), `goldens` (CI runs only some generators) and `member-audits` (CI runs them only when it plans paddock-dev; the
    /// push drops it then, `push_shape::skip_for_main`), and `conformance` (CI leaves a part of its judgement to the landing). A `tests` row with no [`CiHome`] counts too ([`runs_at_main_push`]).
    pub main_push: bool,
    /// A row besides the slow ones that a push to a scratch ref (`sync/*`, `trial/sync/*`) leaves to the train's member gate.
    pub scratch_skipped: bool,
    /// What its reuse key reads (fixed repository-wide rows only).
    pub reads: Reads,
    /// What `merge sync-member` does with it.
    pub sync: Sync,
    /// `merge member` runs it on the new train commit right after its merge check (user decision 333): a check one member made blocking
    /// sees the code another member synced against the same train tip added ([`crate::merge_check::join_rows`]).
    pub join: bool,
    /// The row is planned by the per-workspace lint loop (`fmt`, `clippy`, `clippy-windows`), where an inactive app's rows are named.
    pub lint: bool,
    /// How an inactive app's workspace is treated (per-workspace rows only; a fixed row has no workspace).
    pub inactive: Inactive,
    /// A developer's push reports this row's not-measured and goes on (it never stops the push, though the row is still not proven, never a
    /// pass, ER-33): the `rule54` row asks for a trial of the pushed head, which cannot exist before the push, so a blocking row would deadlock (the trial needs the pushed branch, the push would need the trial; user decision 340). `merge ready-check` and the member gate stay strict.
    pub advisory_at_push: bool,
    /// A cheap static row that decides first (speed lever 4, 2026-12-17): no heavy row of the push starts before every such row has
    /// ended, and none starts once one of them is red (the heavy rows are then reported skipped, never passed). 12.2 % of
    /// `conformance`, 8.6 % of `fmt` and 4.7 % of `gates-register` rows were red, and each red push still ran the compiles and the host
    /// tests beside them. Only a row that takes no `run` slot and runs in seconds belongs here (a row that waits for a slot cannot
    /// decide first, ER-43).
    pub static_first: bool,
    /// Where the row may run besides the Mac ([`Remote`]); read through [`remote_of`].
    pub remote: Remote,
    /// A self-check row (decision 766 a): it reads the tree's own registers (the gate register, the generators and their goldens), so
    /// when the caller names the tree's own tool (`--tree-tool`, `./dev land` on a merged tree) the row runs with that tool, which knows
    /// every key the tree's registers use; every other row stays with the program that plans it. Read through [`runs_with_tree_tool`].
    pub tree_tool: bool,
    /// The row only reads the checked tree: it starts none of its programs, scripts, build scripts or tests. A red proof (`measure/*`, whose
    /// guards may be taken out) runs these rows and no other ([`runs_on_red_proof`]). Without this mark a new row is left out there; every
    /// other push runs it.
    pub reads_only: bool,
}

const fn fixed(name: &'static str) -> RowKind {
    RowKind {
        name,
        per_workspace: false,
        slow: false,
        scratch_skipped: false,
        main_push: false,
        reads: Reads::Nothing,
        sync: Sync::No,
        join: false,
        lint: false,
        inactive: Inactive::Runs,
        advisory_at_push: false,
        static_first: false,
        remote: Remote::No,
        tree_tool: false,
        reads_only: false,
    }
}

const fn per_workspace(name: &'static str) -> RowKind {
    RowKind {
        per_workspace: true,
        inactive: Inactive::Skipped,
        ..fixed(name)
    }
}

/// THE table. Order is the order of the `merge sync-member` selectors; the pass record's row set is sorted by name.
pub const ROWS: &[RowKind] = &[
    RowKind {
        sync: Sync::Selected,
        lint: true,
        static_first: true,
        reads_only: true,
        ..per_workspace("fmt")
    },
    RowKind {
        reads: Reads::Base,
        sync: Sync::Required,
        join: true,
        static_first: true,
        // CI runs it too, but whether an entry ever stood on main it leaves to the landing (`check::undone`).
        main_push: true,
        ..fixed("conformance")
    },
    RowKind {
        reads: Reads::Base,
        sync: Sync::Required,
        static_first: true,
        tree_tool: true,
        // Not `reads_only`: to count a check's findings it may start the tree's own checks, and C37 starts the tree's `./dev`.
        ..fixed("gates-register")
    },
    // Decision 229 (2026-12-03): the host-target Clippy runs for an inactive app too, beside its Windows Clippy (decision 218).
    RowKind {
        sync: Sync::Selected,
        lint: true,
        inactive: Inactive::Runs,
        ..per_workspace("clippy")
    },
    // Decision 218 (2026-12-02): the Windows Clippy runs for an inactive app too, as CI's rule-54 throwaway run is otherwise the only
    // place that sees an app's Windows-only errors.
    RowKind {
        sync: Sync::Selected,
        lint: true,
        inactive: Inactive::Runs,
        ..per_workspace("clippy-windows")
    },
    // A landing stopped on it on 28 December 2026: only CI asked (roadmap 1835). Not `reads_only`: it compiles the tree.
    per_workspace("dropped-errors"),
    RowKind {
        sync: Sync::Present,
        main_push: true,
        tree_tool: true,
        ..fixed("goldens")
    },
    RowKind {
        sync: Sync::Present,
        remote: Remote::Split,
        ..per_workspace("overlap-tests")
    },
    RowKind {
        inactive: Inactive::Runs,
        static_first: true,
        main_push: true,
        reads_only: true,
        ..per_workspace("lockfile")
    },
    RowKind {
        slow: true,
        remote: Remote::Split,
        ..per_workspace("tests")
    },
    // The four rows below run at a push to main too: CI runs none of them (decision 550, review); 0.1 to 0.5 s each.
    RowKind {
        static_first: true,
        main_push: true,
        ..fixed("commit-lint")
    },
    // Roadmap 703: what CI's gitleaks and C99 steps would find, before the commits leave this machine. 0.3 s and no run slot.
    RowKind {
        static_first: true,
        reads_only: true,
        ..fixed("secrets")
    },
    fixed("keychain"),
    RowKind {
        static_first: true,
        main_push: true,
        reads_only: true,
        ..fixed("port-claims")
    },
    // Decision 400: C175 and C178 and the declaration table's order, read together, first in the plan and in seconds.
    RowKind {
        reads: Reads::Tree,
        static_first: true,
        reads_only: true,
        ..fixed("registrations")
    },
    // Decision 270 (2026-12-05): an inactive app's tests that read outside files as text run here (CI runs nothing of that app).
    // Not slow (branch perf/land-on-ci-verdict): CI plans nothing of an inactive app, so the row has no CI home and stays required locally.
    RowKind {
        inactive: Inactive::Runs,
        scratch_skipped: true,
        main_push: true,
        remote: Remote::Split,
        ..per_workspace("text-audits")
    },
    RowKind {
        reads: Reads::Tree,
        ..fixed("conformance-tests")
    },
    RowKind {
        main_push: true,
        ..fixed("dyno-wire-fixtures")
    },
    fixed("job-model"),
    RowKind {
        static_first: true,
        reads_only: true,
        ..fixed("locks-guard")
    },
    RowKind {
        scratch_skipped: true,
        main_push: true,
        reads: Reads::Base,
        ..fixed("member-audits")
    },
    // ER-21 (2026-12-20, three landings): a merge check red only at the landing. Runs on `sync/*` pushes too (not `scratch_skipped`) and
    // decides before the heavy rows start: a bad merge makes every later row's time wasted.
    RowKind {
        main_push: true,
        static_first: true,
        reads_only: true,
        ..fixed("merge-check")
    },
    // Decision 340 (2026-12-09; ER-21, third instance): a branch that reaches a release app must hold its apps-on trial before the train.
    RowKind {
        advisory_at_push: true,
        ..fixed("rule54")
    },
    RowKind {
        static_first: true,
        reads_only: true,
        ..fixed("moved-paths")
    },
    // ER-21 (landing run 11113): a new unresolved reference of the planner's model, read at the merge base and the tip; no compile.
    RowKind {
        reads_only: true,
        ..fixed("unresolved-imports")
    },
    fixed("pitwall-deny"),
    RowKind {
        reads: Reads::Tree,
        ..fixed("pitwall-scripts")
    },
];

/// The CI job and step that run the same tests as a slow row for the same reach: the one reason a row may leave the required local set
/// (`--set fast`; ER-33). A row of a kind marked `slow` with no home for its workspace stays required locally. The jobs and steps are read
/// from `.gitea/workflows/ci.yml` by a test (`tests/it/gate_rows_in_ci.rs`), so a renamed step turns it red.
#[derive(Debug, Clone, Copy)]
pub struct CiHome {
    /// The row kind (`tests`).
    pub kind: &'static str,
    /// The workspace the home covers: whole, or a folder prefix ending in `/`.
    pub workspace: &'static str,
    /// The job's key in ci.yml.
    pub job: &'static str,
    /// The step's `name:` or its `uses:` in that job.
    pub step: &'static str,
}

/// The homes.
pub const CI_HOMES: &[CiHome] = &[
    CiHome {
        kind: "tests",
        workspace: "crates",
        job: "crate",
        step: "Tests (workspace, every feature)",
    },
    CiHome {
        kind: "tests",
        workspace: "tools/paddock-dev",
        job: "paddock-dev",
        step: "Tests",
    },
    // The apps are inactive today (docs/ci-active-apps.toml), so the local row is skipped too; an active app's tests are its app job's.
    CiHome {
        kind: "tests",
        workspace: "apps/",
        job: "app",
        step: "./.gitea/actions/app-gates",
    },
];

/// Rows `./dev land`'s push check (`--set land`) leaves to the landing's own CI run, which runs the same command once on the exact commit
/// (ER-8, ER-33): the row is shown as skipped with that reason, never as passed. Only `--set land` reads this; a developer's push, the
/// train's member gate and `--set fast`/`slow` run the row as before (it is not [`RowKind::slow`]), because the slow set also drives the
/// scratch-push and detached-run shapes.
///
/// The home is a job and step of ci.yml that runs the row's command in every plan: `conformance` is in every plan (`conformance always
/// runs`, [`crate::plan::CONFORMANCE_ALWAYS`]), so the job runs in a full run and in a landing run narrowed to the diff alike, and
/// `landing-held` accepts a run only when every job its plan declared ran (`run_scope::check_ran`). A test reads ci.yml for the step, its
/// command and the job's condition (`tests/it/gate_rows_in_ci.rs`); `./dev land` dispatches `ci.yml --landing` with no `since_run` for its
/// first run (`land::dispatch_args`, a test).
///
/// What CI's Linux job does not run: a few conformance tests run on macOS only (`c99-clippy-fixture.test.mjs:70`, `ci-scripts.test.mjs:171` and
/// `:532`, `dyno-helper-sign.test.mjs:197`, `macos-verify-bundle.test.mjs`). They run in a builder's push only when the change reaches conformance, on
/// the branch as pushed. On a merge made by `land` they don't run.
pub const LANDING_CI_HOMES: &[CiHome] = &[CiHome {
    kind: "conformance-tests",
    workspace: "",
    job: "conformance",
    step: "Tests",
}];

/// Whether `./dev land`'s push check leaves the row `id` to the landing CI run ([`LANDING_CI_HOMES`]).
pub fn left_to_landing_ci(id: &str) -> bool {
    LANDING_CI_HOMES.iter().any(|h| h.kind == id)
}

/// The home of the row `id` (`<kind> <workspace>`), if CI runs the same tests for it.
pub fn ci_home(id: &str) -> Option<&'static CiHome> {
    let (kind, ws) = id.split_once(' ')?;
    CI_HOMES
        .iter()
        .find(|h| h.kind == kind && (h.workspace == ws || (h.workspace.ends_with('/') && ws.starts_with(h.workspace))))
}

/// The kind of the row `id`: a fixed row by its whole id, a per-workspace row by `<name>` or `<name> <workspace>`.
pub fn kind_of(id: &str) -> Option<&'static RowKind> {
    ROWS.iter()
        .find(|k| id == k.name || (k.per_workspace && id.strip_prefix(k.name).is_some_and(|rest| rest.starts_with(' '))))
}

/// Whether the row `id` runs with the tree's own tool when the caller names one ([`RowKind::tree_tool`]).
pub fn runs_with_tree_tool(id: &str) -> bool {
    kind_of(id).is_some_and(|k| k.tree_tool)
}

/// Whether a red proof (`measure/*`) runs the row `id` ([`RowKind::reads_only`]); an unknown row is left out.
pub fn runs_on_red_proof(id: &str) -> bool {
    kind_of(id).is_some_and(|k| k.reads_only)
}

/// The kind named `name` exactly (a first word of an id, or a whole fixed id).
pub fn kind_named(name: &str) -> Option<&'static RowKind> {
    ROWS.iter().find(|k| k.name == name)
}

/// The fixed rows (those not planned per workspace), sorted by name: what a pass record is compared with (`known::write_record`), so
/// a row added to the table never leaves an older pass usable.
pub fn row_set() -> Vec<&'static str> {
    let mut v: Vec<&str> = ROWS.iter().filter(|k| !k.per_workspace).map(|k| k.name).collect();
    v.sort_unstable();
    v
}

/// Every kind's name: the bare selectors `--only` accepts for a row kind (a fixed row, or the first word of a per-workspace one).
pub fn kind_names() -> Vec<&'static str> {
    ROWS.iter().map(|k| k.name).collect()
}

/// Whether the row `id` is a slow row: the host tests CI runs on the same commit, `tests` and `tests <workspace>` with a [`CiHome`]. A row
/// of a slow kind that CI does not run for its workspace is not slow: it is required locally.
pub fn is_slow(id: &str) -> bool {
    kind_of(id).is_some_and(|k| k.slow && (id == k.name || ci_home(id).is_some()))
}

/// Whether a push to a scratch ref leaves the row `id` to the train's member gate: the slow rows and the rows marked `scratch_skipped`.
pub fn scratch_leaves(id: &str) -> bool {
    is_slow(id) || kind_of(id).is_some_and(|k| k.scratch_skipped)
}

/// Whether a push to `main` runs the row `id` when it is due: a row CI does not run for its reach (decision 550, review P1-3): the kinds
/// marked `main_push`, and a `tests <ws>` row of a workspace with no [`CiHome`]. Every other row ran on the branch and
/// the train and is CI's on the landing commit.
pub fn runs_at_main_push(id: &str) -> bool {
    kind_of(id).is_some_and(|k| k.main_push || (k.slow && id != k.name && ci_home(id).is_none()))
}

/// Whether the row `id` is a cheap static row that decides before any heavy row starts ([`RowKind::static_first`]).
pub fn is_static_first(id: &str) -> bool {
    kind_of(id).is_some_and(|k| k.static_first)
}

/// Whether a developer's push goes on when the row `id` is not measured ([`RowKind::advisory_at_push`]).
pub fn advisory_at_push(id: &str) -> bool {
    kind_of(id).is_some_and(|k| k.advisory_at_push)
}

/// Where the row `id` may run besides the Mac ([`Remote::No`] for an unknown row: fail closed to local).
pub fn remote_of(id: &str) -> Remote {
    kind_of(id).map_or(Remote::No, |k| k.remote)
}

/// What the reuse key of the repository-wide row named `first` (an id's first word) reads.
pub fn reads_of(first: &str) -> Reads {
    kind_named(first).filter(|k| !k.per_workspace).map_or(Reads::Nothing, |k| k.reads)
}

/// The `--only` selectors of the fast static rows `merge sync-member` runs, in table order.
pub fn sync_selectors() -> Vec<&'static str> {
    ROWS.iter().filter(|k| k.sync != Sync::No).map(|k| k.name).collect()
}

/// The `--only` selectors of the rows `merge member` runs on the new train commit, in table order (decision 333); a pass needs each to
/// say `passed`.
pub fn join_selectors() -> Vec<&'static str> {
    ROWS.iter().filter(|k| k.join).map(|k| k.name).collect()
}

/// The sync rows whose `passed` a pass needs.
pub fn sync_required() -> Vec<&'static str> {
    ROWS.iter().filter(|k| k.sync == Sync::Required).map(|k| k.name).collect()
}

/// The sync rows the answer must name, passed or skipped.
pub fn sync_present() -> Vec<&'static str> {
    ROWS.iter().filter(|k| k.sync == Sync::Present).map(|k| k.name).collect()
}

/// The per-workspace lint rows (`fmt`, `clippy`, `clippy-windows`) an inactive app's workspace has left out, in table order.
pub fn inactive_skipped_lint_kinds() -> Vec<&'static str> {
    ROWS.iter()
        .filter(|k| k.lint && k.inactive == Inactive::Skipped)
        .map(|k| k.name)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_the_table_is_not_empty() {
        let mut names = kind_names();
        assert!(names.len() >= 18, "the table lost rows: {names:?}");
        names.sort_unstable();
        let n = names.len();
        names.dedup();
        assert_eq!(names.len(), n, "a row kind is declared twice");
    }

    #[test]
    fn a_kind_is_found_by_whole_id_or_by_name_and_workspace_and_never_by_a_longer_look_alike() {
        assert_eq!(kind_of("clippy crates").map(|k| k.name), Some("clippy"));
        assert_eq!(kind_of("clippy-windows apps/dyno").map(|k| k.name), Some("clippy-windows"));
        assert_eq!(kind_of("tests").map(|k| k.name), Some("tests"));
        assert_eq!(kind_of("overlap-tests crates").map(|k| k.name), Some("overlap-tests"));
        assert_eq!(kind_of("member-audits").map(|k| k.name), Some("member-audits"));
        for id in [
            "member-audits x",
            "tests-x",
            "testsx",
            "clippyx crates",
            "commit-lint crates",
            "",
            "nothing",
        ] {
            assert!(kind_of(id).is_none(), "{id:?}");
        }
    }

    #[test]
    fn only_the_host_test_rows_may_run_remotely_and_an_unknown_row_never_does() {
        for id in ["tests crates", "overlap-tests apps/dyno", "text-audits apps/pitwall"] {
            assert_eq!(remote_of(id), Remote::Split, "{id}");
        }
        for id in [
            "fmt crates",
            "clippy crates",
            "clippy-windows crates",
            "conformance",
            "member-audits",
            "rule54",
            "nothing",
            "",
        ] {
            assert_eq!(remote_of(id), Remote::No, "{id}");
        }
    }

    #[test]
    fn the_slow_and_scratch_views_are_what_they_were() {
        for id in ["tests", "tests crates", "tests apps/dyno"] {
            assert!(is_slow(id) && scratch_leaves(id), "{id}");
        }
        // CI runs nothing for these, so they are required locally (`tests/it/gate_rows_in_ci.rs`), though a scratch push leaves them out.
        for id in ["tests tools/x", "text-audits apps/pitwall"] {
            assert!(!is_slow(id), "{id}");
        }
        assert!(scratch_leaves("text-audits apps/pitwall") && !scratch_leaves("tests tools/x"));
        assert!(!is_slow("overlap-tests crates") && !is_slow("member-audits"));
        assert!(scratch_leaves("member-audits"));
        for id in [
            "fmt crates",
            "clippy crates",
            "conformance",
            "gates-register",
            "overlap-tests crates",
            "lockfile crates",
        ] {
            assert!(!scratch_leaves(id), "{id}");
        }
    }

    #[test]
    fn a_push_to_main_runs_exactly_the_rows_ci_does_not_run_for_their_reach() {
        for id in [
            "text-audits apps/pitwall",
            "goldens",
            "member-audits",
            "tests tools/x",
            "dyno-wire-fixtures",
            "lockfile crates",
            "commit-lint",
            "port-claims",
            "merge-check",
            "conformance",
        ] {
            assert!(runs_at_main_push(id), "{id}");
        }
        for id in [
            "tests crates",
            "tests tools/paddock-dev",
            "fmt crates",
            "clippy crates",
            "conformance-tests",
            "gates-register",
        ] {
            assert!(!runs_at_main_push(id), "{id}");
        }
    }

    #[test]
    fn the_sync_member_rows_are_the_ones_it_always_ran() {
        let sel = sync_selectors();
        let mut sorted = sel.clone();
        sorted.sort_unstable();
        let mut want = vec![
            "clippy",
            "clippy-windows",
            "conformance",
            "fmt",
            "gates-register",
            "goldens",
            "overlap-tests",
        ];
        want.sort_unstable();
        assert_eq!(sorted, want);
        assert_eq!(sync_required(), ["conformance", "gates-register"]);
        assert_eq!(sync_present(), ["goldens", "overlap-tests"]);
        assert!(
            sync_required().iter().chain(&sync_present()).all(|r| sel.contains(r)),
            "a required row is selected"
        );
    }

    #[test]
    fn the_reuse_classes_and_the_inactive_lint_rows_are_what_they_were() {
        for first in ["conformance", "gates-register", "member-audits"] {
            assert_eq!(reads_of(first), Reads::Base, "{first}");
        }
        for first in ["conformance-tests", "pitwall-scripts"] {
            assert_eq!(reads_of(first), Reads::Tree, "{first}");
        }
        for first in ["fmt", "tests", "commit-lint", "unknown"] {
            assert_eq!(reads_of(first), Reads::Nothing, "{first}");
        }
        assert_eq!(inactive_skipped_lint_kinds(), ["fmt"]);
        assert_eq!(
            kind_named("clippy-windows").map(|k| k.inactive),
            Some(Inactive::Runs),
            "decision 218"
        );
        assert_eq!(kind_named("clippy").map(|k| k.inactive), Some(Inactive::Runs), "decision 229");
        assert_eq!(
            kind_named("lockfile").map(|k| k.inactive),
            Some(Inactive::Runs),
            "a lockfile stays current (ER-40)"
        );
    }

    /// The pass record's row set is the fixed names, sorted (a stable text), and holds no per-workspace kind.
    #[test]
    fn the_join_rows_are_conformance_alone() {
        assert_eq!(join_selectors(), ["conformance"]);
    }

    #[test]
    fn the_row_set_is_the_sorted_fixed_names() {
        let set = row_set();
        assert!(set.windows(2).all(|w| w[0] < w[1]), "{set:?}");
        assert!(
            set.contains(&"conformance") && !set.contains(&"clippy") && !set.contains(&"tests"),
            "{set:?}"
        );
    }
}
