//! Why a gate row was skipped: a closed reason, never a bare skip (decision 221, 2026-12-02; ER-33).
//!
//! Every row of the push gate ends in exactly one of passed, failed, not measured or skipped
//! with a [`SkipReason`] (`Row::skipped` takes nothing else). The reason is an enum so that "skipped" always says which of the known
//! causes it is, and the text a person reads comes from one place ([`SkipReason::text`]).
//!
//! [`SkipReason::NotReached`] says the plan's reach of a Cargo workspace is empty. It can only be made through [`not_reached`], which
//! needs a [`ReachProof`]: the plan names its reach per workspace and names it soundly. A plan without that reads **not measured**
//! (exit 6, never "Safe to push"), so a plan that says nothing about the reach never turns into a skip.

use super::gates::{self, Planned};
use serde_json::Value;

/// Proof that a plan names its reach of the Cargo workspaces: a per-workspace package list is present and, where the plan reaches a
/// project in full, names that project's workspaces. Only [`ReachProof::of`] makes one.
#[derive(Debug, Clone, Copy)]
pub struct ReachProof(());

impl ReachProof {
    /// The proof for `plan`, or the cause it has none (a missing or unreadable plan has no per-workspace list at all).
    pub fn of(plan: &Value) -> Result<ReachProof, String> {
        if !crate::plan::reached_workspaces(plan).listed {
            return Err("the planner gave no per-workspace package list, so the workspaces the change reaches are unknown".into());
        }
        // A plan that reaches a project in full and names none of its workspaces says nothing about the reach (`dev` once planned
        // `packages: {}` beside `crates: true`): no proof, never a skip.
        let whole = crate::plan::whole_reach_without_workspace(plan);
        if !whole.is_empty() {
            return Err(format!(
                "the plan reaches {} in full but names none of their Cargo workspaces",
                whole.join(", ")
            ));
        }
        Ok(ReachProof(()))
    }
}

/// A workspace's reach that is empty, as the plan names it. Private payload: made only by [`not_reached`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreached(Unreach);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Unreach {
    NoCargoWorkspace,
    InactiveWindowsClippy(String),
}

/// What a change did not touch (read from the changed files or a project flag, not from the per-workspace reach).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Untouched {
    /// The change does not reach Pitwall.
    Pitwall,
    /// The change does not reach the conformance project (CI runs them in every run).
    Conformance,
    /// No file under `apps/dyno/crates/dyno-core/src` changed.
    DynoCore,
    /// No manifest, lock or hakari file changed.
    Manifests,
    /// The push renames and deletes no file.
    Renames,
    /// No golden's declared inputs changed.
    Goldens,
    /// No commit of the branch's own since the base.
    OwnCommits,
    /// No commit of the branch's own since the base, so there is no merge to read (the merge-check row).
    NoMergeToRead,
    /// No file that a declared text audit of an inactive app reads changed (the `text-audits` row).
    TextAudits,
    /// The plan does not reach conformance C99 (the `keychain` row).
    Keychain,
}

/// The words every [`NotHere::LandingCi`] reason starts with: the one thing `./dev land` reads back from the table to name the rows left out.
pub const LANDING_CI_PREFIX: &str = "left to the landing CI run";

/// A row this gate does not run in this shape of run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotHere {
    /// Doctests are off for the family.
    DoctestsOff,
    /// Workspaces reached through dependencies only: CI covers their Clippy (the names are listed).
    CiCoversDependents(Vec<String>),
    /// A red proof (`measure/*`) runs only rows that start nothing of the checked tree.
    RedProof,
    /// `./dev land`'s own push check (`--set land`) leaves the host tests and `conformance-tests` to the landing CI run, which runs them once on the exact commit.
    LandingCi,
    /// The landing check's own pass record (`--set land`, the record id) says this row passed on this exact commit.
    LandingRecord(String),
    /// A developer's push leaves the slow rows (the host tests) to CI on the landing commit (user decision 550); no detached run is started.
    DeveloperPush,
    /// A push to main leaves out the rows CI runs on the landing commit.
    CiRunsIt,
    /// `./dev land` and a push to main are judged by main's tool anyway (the `main-reads` row).
    MainJudges,
    /// This program is main's own tool, so every other row is its answer already (the `main-reads` row).
    MainsToolRuns,
    /// `--only` names a known row kind this change plans no row for.
    NoRowPlanned(String),
    /// `--warm-linux` has no Cargo workspace to warm.
    NothingToWarm,
    /// The workspace has no Windows Clippy row of its own (the cause is [`gates::windows_skip_reason`]).
    NoWindowsLint(String),
    /// Only Tauri crates are left in the workspace for the container.
    TauriOnly,
    /// A cheap static row (the named one) is red: no heavy row starts after it (speed lever 4, 2026-12-17).
    StaticRed(String),
}

/// Why a row was skipped. Closed: a new cause is a new variant, mapped here once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    /// Only documentation (or no Cargo workspace of its own) changed.
    DocsOnly,
    /// Every changed file is prose no audit reads.
    ProseOnly,
    /// The app is not active ([`gates::inactive_reason`]); the named app.
    InactiveApp(String),
    /// The plan names the workspace's reach and it is empty (only through [`not_reached`]).
    NotReached(Unreached),
    /// The change did not touch what the row checks.
    Untouched(Untouched),
    /// The gate does not run the row in this shape of run.
    NotHere(NotHere),
    /// What the row checks is already held by a measured result, named in the text (not a pass of this run).
    Held(String),
}

impl SkipReason {
    /// The line the table prints (unchanged from the free text the rows carried before the enum).
    pub fn text(&self) -> String {
        match self {
            SkipReason::DocsOnly => "nothing but documentation, or no Cargo workspace of its own, changed".into(),
            SkipReason::ProseOnly => "every changed file is prose no audit reads (docs/adr, research, plans, planned, wiki)".into(),
            SkipReason::InactiveApp(app) => gates::inactive_reason(app),
            SkipReason::NotReached(Unreached(u)) => match u {
                Unreach::NoCargoWorkspace => "the change reaches no Cargo workspace".into(),
                Unreach::InactiveWindowsClippy(ws) => format!("the change does not reach {ws}, so its Windows Clippy has nothing to check (inactive apps are linted for Windows when reached)"),
            },
            SkipReason::Untouched(u) => match u {
                Untouched::Pitwall => "the change does not reach Pitwall".into(),
                Untouched::Conformance => "the change does not reach the conformance project (CI runs them in every run)".into(),
                Untouched::DynoCore => "no file under apps/dyno/crates/dyno-core/src changed".into(),
                Untouched::Manifests => "no Cargo.toml, Cargo.lock, hakari.toml or docs/shared-crate-features.toml changed".into(),
                Untouched::Renames => "the push renames and deletes no file (git rename detection against the base)".into(),
                Untouched::Goldens => "no generator's declared inputs changed (the entries of docs/generators.toml: lockfiles, notices, catalogues and goldens, and their paths)".into(),
                Untouched::OwnCommits => "no commit of its own since the base".into(),
                Untouched::NoMergeToRead => "no commit of its own since the base, so no merge to read".into(),
                Untouched::Keychain => "the change reaches nothing that conformance C99 reads (`c99-reads` in docs/repo-graph.toml)".into(),
                Untouched::TextAudits => "no file changed that a declared text audit of an inactive app reads (`textAudits` in apps/<app>/paddock.ci.json)".into(),
            },
            SkipReason::NotHere(n) => match n {
                NotHere::DoctestsOff => gates::DOCTESTS_OFF.into(),
                NotHere::CiCoversDependents(names) => format!(
                    "{} workspace(s) reached through dependencies, none with a changed file of its own ({}): CI covers their Clippy (ER-9 overlap)",
                    names.len(),
                    names.join(", ")
                ),
                NotHere::RedProof => "NOT run: this is a red proof (measure/*), whose guards may be taken out, and the row starts programs, scripts, build scripts or tests of the checked tree; run them on a CI machine: `./dev ci run-test` (roadmap 1810)".into(),
                NotHere::LandingCi => format!("{LANDING_CI_PREFIX}: the row runs once, in the landing CI run on this exact commit (the host tests and `conformance-tests`; ER-8: a check runs once per input; `./dev land`'s push check runs the other rows only); not passed here, run it by hand with `./dev check --pre-push` (the host tests: `--set slow`)"),
                NotHere::CiRunsIt => "a push to main runs only the rows CI does not run for their reach (`text-audits`, `goldens`, `member-audits` when paddock-dev is not planned); this row ran at the branch's push, and CI runs it on the landing commit (user decision 550)".into(),
                NotHere::LandingRecord(id) => format!("`./dev land`'s push check passed this row on this exact commit (pass record {id}, scope land, measured from main's old tip or older): a check runs once per input (ER-8)"),
                NotHere::DeveloperPush => format!("a developer's push runs only the fast rows; CI runs the host tests (`tests <ws>`) on the landing commit and landing reads only that run (user decision 550; ER-33). The branch's new and changed tests: `{}`; all of them here: `./dev check --pre-push --set slow`", super::push_shape::NEW_TESTS),
                NotHere::MainJudges => "at a landing main's own tool judges the branch, so there is nothing to warn of".into(),
                NotHere::MainsToolRuns => "this push is checked by the same build as main's tool, which would give the same answers".into(),
                NotHere::NoRowPlanned(w) => format!("this change plans no `{w}` row: nothing it touches reaches one"),
                NotHere::NothingToWarm => "no Cargo workspace to warm".into(),
                NotHere::NoWindowsLint(ws) => gates::windows_skip_reason(ws),
                NotHere::TauriOnly => "only Tauri crates are left in this workspace: the container cannot lint them and CI's Linux legs do".into(),
                NotHere::StaticRed(row) => format!("{row} is red: no heavy row starts while a cheap static row has failed (fix {row} first; the heavy rows run on the next push)"),
            },
            SkipReason::Held(what) => what.clone(),
        }
    }

    /// The reason's short code, for the JSON beside the text.
    pub fn code(&self) -> &'static str {
        match self {
            SkipReason::DocsOnly => "docs-only",
            SkipReason::ProseOnly => "prose-only",
            SkipReason::InactiveApp(_) => "inactive-app",
            SkipReason::NotReached(_) => "not-reached",
            SkipReason::Untouched(_) => "untouched",
            SkipReason::NotHere(_) => "not-here",
            SkipReason::Held(_) => "held",
        }
    }

    /// Whether the row was skipped because the app is not active.
    pub fn is_inactive_app(&self) -> bool {
        matches!(self, SkipReason::InactiveApp(_))
    }
}

/// The row `id` for a workspace reach that is empty: a skip when `proof` shows the plan names its reach, otherwise **not measured**
/// with the cause the proof lacks (ER-33). The one place that makes [`SkipReason::NotReached`].
pub fn not_reached(proof: &Result<ReachProof, String>, id: String, what: &NotReachedWhat) -> Planned {
    match proof {
        Ok(_) => Planned::Skip {
            id,
            reason: SkipReason::NotReached(Unreached(match what {
                NotReachedWhat::NoCargoWorkspace => Unreach::NoCargoWorkspace,
                NotReachedWhat::InactiveWindowsClippy(ws) => Unreach::InactiveWindowsClippy(ws.clone()),
            })),
        },
        Err(cause) => Planned::NotMeasured {
            id,
            reason: cause.clone(),
            next: "run `./dev plan origin/main --explain` to see the plan's error, or run the checks of the touched workspaces yourself; this is not a finding in your change".into(),
        },
    }
}

/// Which empty reach [`not_reached`] states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotReachedWhat {
    /// The plan reaches no Cargo workspace at all.
    NoCargoWorkspace,
    /// An inactive app's workspace the plan does not reach.
    InactiveWindowsClippy(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Covers `gates::plan_rows`' call of [`not_reached`]: the proof is the plan's own per-workspace list.
    #[test]
    fn a_plan_without_a_per_workspace_list_gives_no_proof_and_the_row_is_not_measured() {
        let none = ReachProof::of(&json!({"conformance": true, "apps": []}));
        assert!(none.is_err());
        assert!(ReachProof::of(&json!(null)).is_err(), "a missing plan has none either");
        let row = not_reached(&none, "x".into(), &NotReachedWhat::NoCargoWorkspace);
        assert!(matches!(row, Planned::NotMeasured { .. }), "{row:?}");
    }

    /// Positive control: a plan that names its reach (even an empty workspace list) gives the proof and the row is the skip.
    #[test]
    fn a_plan_that_names_its_reach_gives_the_proof_and_the_row_is_a_skip() {
        let some = ReachProof::of(&json!({"apps": [], "packages": {}}));
        assert!(some.is_ok());
        let row = not_reached(&some, "x".into(), &NotReachedWhat::NoCargoWorkspace);
        assert!(
            matches!(
                row,
                Planned::Skip {
                    reason: SkipReason::NotReached(_),
                    ..
                }
            ),
            "{row:?}"
        );
    }

    /// Covers `gates::plan_rows` and `gates::inactive_windows_unreached`, which both ask [`ReachProof::of`]: a plan that reaches a project
    /// in full and names none of its workspaces (`dev` once planned `packages: {}` beside `crates: true`) names no reach, so it gives no
    /// proof, the cause names the projects, and the row is not measured, never a skip (ER-33). Positive control: a narrowed project
    /// (a graph record) and a plan that reaches no project are still sound plans.
    #[test]
    fn a_whole_reach_with_no_named_workspace_gives_no_proof() {
        let broken = json!({"crates": true, "paddockDev": true, "apps": ["x"], "packages": {}});
        let cause = ReachProof::of(&broken).unwrap_err();
        assert!(cause.contains("crates, paddock-dev, app:x"), "{cause}");
        let row = not_reached(&ReachProof::of(&broken), "x".into(), &NotReachedWhat::NoCargoWorkspace);
        assert!(matches!(row, Planned::NotMeasured { .. }), "{row:?}");
        let narrowed = json!({"crates": true, "apps": [], "packages": {}, "graph": {"crates": {"targets": []}}});
        assert!(ReachProof::of(&narrowed).is_ok());
        assert!(ReachProof::of(&json!({"crates": false, "apps": [], "packages": {}})).is_ok());
    }

    /// Every reason has a text and a code, and a skipped row keeps its reason (no bare skip).
    #[test]
    fn every_reason_has_a_text_a_code_and_a_skipped_row_keeps_it() {
        let all = [
            SkipReason::DocsOnly,
            SkipReason::ProseOnly,
            SkipReason::InactiveApp("dyno".into()),
            SkipReason::Untouched(Untouched::Goldens),
            SkipReason::Untouched(Untouched::NoMergeToRead),
            SkipReason::NotReached(Unreached(Unreach::NoCargoWorkspace)),
            SkipReason::NotReached(Unreached(Unreach::InactiveWindowsClippy("dyno".into()))),
            SkipReason::NotHere(NotHere::NoWindowsLint("crates".into())),
            SkipReason::NotHere(NotHere::DoctestsOff),
            SkipReason::NotHere(NotHere::CiCoversDependents(vec!["crates".into()])),
        ];
        for r in all {
            assert!(!r.text().is_empty() && !r.code().is_empty());
            let row = super::super::exec::Row::skipped(r.clone());
            assert_eq!(row.skip, Some(r.clone()));
            assert_eq!(row.reason(), r.text());
        }
    }

    /// The texts train aw widened keep their words: the goldens row names every generator kind, the intake row says why it has no merge.
    #[test]
    fn the_texts_of_the_rows_train_aw_widened_say_what_they_check() {
        let goldens = SkipReason::Untouched(Untouched::Goldens).text();
        for word in ["lockfiles", "notices", "catalogues", "goldens"] {
            assert!(goldens.contains(word), "{goldens}");
        }
        assert!(SkipReason::Untouched(Untouched::NoMergeToRead).text().contains("no merge to read"));
    }
}
