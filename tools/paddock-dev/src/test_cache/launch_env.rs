//! The environment the tests start with, as one digest (ADR 0116 §2, amendment 2026-12-21; review of `bbab25824e`, P1-1). A key that lists what
//! it sees by hand misses the next input nobody listed (twice now: the job text, then the header and the exported variables), so the class
//! is removed instead: the digest is of the effective environment of the process that launches nextest, less the short declared list of
//! variables that differ in every run ([`PER_RUN`], [`PER_RUN_PREFIXES`], [`PER_RUN_SUFFIXES`]). This is Bazel's action environment practice: what
//! the action is started with is what the action's key sees. It covers the workflow header's `env:`, a job's and a step's `env:`, every
//! `GITHUB_ENV` export of an action, the image's variables and a runner's own, in one place.
//!
//! Two sides, one function. The Tests step of a leg runs `ci test-cache launch`, which calls [`of_process`] and writes the digest to a file;
//! the record step reads that file into the record (the record step's own environment is not the tests' own), and the leg's launch compares it
//! with the digest each reusable record carries ([`super::plan::kept`]). A record without a digest is never reused (ER-33).
//!
//! An over-wide environment only costs reuse (a variable that differs in every run keeps the digest moving, so nothing is reused and the
//! shadow line says `matched 0`); a variable missing from the declared list is added there, in this file, by a change that names the run it
//! was read from. The tests hold the list.

use crate::input_hash::digest;
use paddock_ci_config::settings::{
    PADDOCK_APPROVAL_STAGE_FROM_REF, PADDOCK_DISPATCH_ID, PADDOCK_JOB_NAME, PADDOCK_RUN_ATTEMPT, PADDOCK_TEST_COST_REPORT,
    PADDOCK_WORKSPACE,
};

/// Variables that differ in every run or on every runner slot, whatever they hold: the run, the commit, the attempt, the temp paths, the slot's
/// folders and the per-step files of the runner. Declared once, here.
pub const PER_RUN: &[&str] = &[
    "GITHUB_RUN_ID",
    "GITHUB_RUN_NUMBER",
    "GITHUB_RUN_ATTEMPT",
    "GITHUB_SHA",
    "GITHUB_REF",
    "GITHUB_REF_NAME",
    "GITHUB_REF_TYPE",
    "GITHUB_HEAD_REF",
    "GITHUB_BASE_REF",
    "GITHUB_EVENT_NAME",
    "GITHUB_EVENT_PATH",
    "GITHUB_ACTOR",
    "GITHUB_TRIGGERING_ACTOR",
    "GITHUB_JOB",
    "GITHUB_WORKSPACE",
    "GITHUB_ENV",
    "GITHUB_PATH",
    "GITHUB_OUTPUT",
    "GITHUB_STATE",
    "GITHUB_STEP_SUMMARY",
    "GITHUB_ACTION",
    "GITHUB_ACTION_PATH",
    "GITHUB_ACTION_REF",
    "GITHUB_ACTION_REPOSITORY",
    "RUNNER_TEMP",
    "RUNNER_WORKSPACE",
    "RUNNER_NAME",
    "TMPDIR",
    "TMP",
    "TEMP",
    "PWD",
    "OLDPWD",
    "SHLVL",
    "_",
    // What the steps hand each other about this very launch: the leg's filters are in the key, the rest is per run.
    "FILTER",
    "TEST_FILTER",
    "TEST_SKIP",
    "TEST_PACKAGES",
    "TEST_CACHE_EXCLUDE",
    "TEST_CACHE_ENV",
    "PART_LABEL",
    "RERUN",
    // Derived from the ref, the dispatch or the slot, never from what the tests are; named through their declarations (C175).
    PADDOCK_APPROVAL_STAGE_FROM_REF.name,
    PADDOCK_DISPATCH_ID.name,
    PADDOCK_WORKSPACE.name,
    PADDOCK_TEST_COST_REPORT.name,
    PADDOCK_JOB_NAME.name,
    PADDOCK_RUN_ATTEMPT.name,
];

/// Variables whose name starts with one of these differ per slot, per step or per run (the slot's lanes and folders, the sccache state, an
/// action's inputs, the runner's own bookkeeping).
pub const PER_RUN_PREFIXES: &[&str] = &[
    "INPUT_",
    "PADDOCK_CI_",
    "PADDOCK_SCCACHE_",
    "PADDOCK_TEST_CACHE_",
    // The job's own bookkeeping (its name, its abort flag) and the ref-dependent download tier.
    "PADDOCK_JOB_",
    "PADDOCK_DEV_CI_",
    // The build folder, set as a variable by an action: a per-slot path.
    "CARGO_TARGET_",
    "RUNNER_",
    "GITEA_",
    "ACTIONS_",
];

/// Variables whose name ends with one of these are credentials: they differ per run and are never hashed.
pub const PER_RUN_SUFFIXES: &[&str] = &["_TOKEN", "_SECRET", "_PASSWORD", "_KEY_ID", "_SECRET_ACCESS_KEY", "_ACCESS_KEY_ID"];

/// Whether `name` is declared as differing per run.
pub fn is_per_run(name: &str) -> bool {
    PER_RUN.contains(&name) || PER_RUN_PREFIXES.iter().any(|p| name.starts_with(p)) || PER_RUN_SUFFIXES.iter().any(|s| name.ends_with(s))
}

/// The digest of `vars` less the per-run ones: name and value of each, sorted by name. The one function both sides call.
pub fn digest_of(vars: &[(String, String)]) -> String {
    let mut kept: Vec<&(String, String)> = vars.iter().filter(|(k, _)| !is_per_run(k)).collect();
    kept.sort();
    kept.dedup();
    let mut parts = vec!["paddock-test-launch-env".to_string()];
    parts.extend(kept.iter().map(|(k, v)| format!("{k}={v}")));
    digest(&parts)
}

/// The digest of this process's environment: what a nextest started from here is started with.
pub fn of_process() -> String {
    digest_of(&crate::process_env::vars().collect::<Vec<_>>())
}
