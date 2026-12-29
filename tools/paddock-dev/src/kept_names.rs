//! What a caller has to say before it gets the root of our kept folders ([`For`]), and one name for each entry of their register,
//! `docs/kept-folders.toml` ([`Kept`]).
//!
//! The functions that give a root ([`crate::places`], [`crate::git::state_dir`], [`crate::tool_cache::home`], [`crate::worktree::ops`]) ask for it
//! first, so a new caller can't forget the register, whatever name it reaches them by. A test compares [`Kept`] with the register both ways
//! (`kept_folders/tests.rs`). The list is not generated from the register, because then every changed word there would build the tool anew.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

/// What somebody asks for the root of kept folders for. Nothing is done with it: it is there so that nobody can leave it out.
///
/// The type can't stop a caller that says one thing and does another. So a review looks at each new `Reading` and `NothingKept`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum For {
    /// This folder of the register is below it.
    Kept(Kept),
    /// It is only read, or handed on; the text says what for. A caller that makes, writes or deletes something there must not say this.
    Reading(&'static str),
    /// Something is written or deleted there, and nothing stays that the register has to name; the text says why.
    NothingKept(&'static str),
}

macro_rules! kept {
    ($($name:ident $id:literal,)*) => {
        /// The entries of the register, in its order.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        #[allow(missing_docs)] // the register describes them
        pub enum Kept { $($name,)* }

        impl Kept {
            /// All of them.
            pub const ALL: &[Self] = &[$(Self::$name,)*];

            /// The entry's `id`.
            pub fn id(self) -> &'static str {
                match self { $(Self::$name => $id,)* }
            }
        }
    };
}

kept! {
    RecurringGuard "recurring-guard",
    Worktrees "worktrees",
    GenCheck "gen-check",
    WorktreeBuild "worktree-build",
    ReadyCheckLaneBuilds "ready-check-lane-builds",
    LandSlotBuilds "land-slot-builds",
    WorktreeReady "worktree-ready",
    TestTmp "test-tmp",
    PrePushTargets "pre-push-targets",
    PrePushTrees "pre-push-trees",
    PrePushState "pre-push-state",
    LandFixNotes "land-fix-notes",
    DevToolCache "dev-tool-cache",
    DevSelfBuild "dev-self-build",
    NewToolchain "new-toolchain",
    OwnToolchain "own-toolchain",
    DepsCache "deps-cache",
    SccacheLocal "sccache-local",
    SccacheLauncher "sccache-launcher",
    SccacheRun "sccache-run",
    SccacheLane "sccache-lane",
    CargoDownloads "cargo-downloads",
    TrialClone "trial-clone",
    MutantsScratch "mutants-scratch",
    RunState "run-state",
    RunLogs "run-logs",
    DiskCleanSchedule "disk-clean-schedule",
    HealthPruneSchedule "health-prune-schedule",
    OrphanBuildOutputs "orphan-build-outputs",
    CiRunnerKept "ci-runner-kept",
    CiRunnerGoing "ci-runner-going",
    ScriptBuildOutputs "script-build-outputs",
    WaitLocks "wait-locks",
    CommandRules "command-rules",
    RunFront "run-front",
    LandLock "land-lock",
    NextWatch "next-watch",
    RunLatest "run-latest",
    RunLatestLauncher "run-latest-launcher",
    WindowsGitCopy "windows-git-copy",
}
