//! The developer and CI tool of the Paddock monorepo (ADR 0022), following `paddock-cli`'s conventions: `--json` makes
//! standard output exactly one JSON object, errors name the next step, and the exit codes are `paddock_cli::Exit`'s.
//!
//! R0 (this package) holds the skeleton and these groups of commands:
//!
//! - `self hash`: the content address of the binary ([`input_hash`]);
//! - `ci slot acquire|release|status`: job-isolation slots over kernel file locks ([`slots`], backed by `paddock-slots`);
//! - `ci isolation`: the CI kit's job isolation (the port of `conformance/ci/job-isolation.sh`, `job-tmpdir.sh` and `ci-home.sh`,
//!   [`ci_isolation`], ADR 0025);
//! - `wait`: one bounded wait for a plock job, a process, a log line or a CI run ([`wait`]);
//! - `check run`: the host of the repository checks in Rust, C39 and C53 first ([`check`], RT-5);
//! - `check ipc-endpoints`: C102, the register of every listen site and the ratchet of connection endings
//!   ([`ipc_endpoints`], ADR 0072);
//! - `hook pre-tool-use` and `hooks install`: Claude Code's PreToolUse guard and its installer ([`hook`], ADR 0083);
//! - `merge check`: did a merge silently drop one side's hunks or tests? ([`merge_check`], ADR 0089 outcomes);
//! - `gen check`: the checks of the generated and pinned files a change touches, from `docs/generators.toml`
//!   ([`generators`], ER-40); `merge check` runs the ones a merge makes due;
//! - `plan`: the CI planner, the whole command line of the retired `scripts/affected.mjs` (`<base> [<head>]`, `--files`, `--all`, `--ci
//!   [--app]`, `--explain`): the affected closure of a change set, the first consumer of `paddock-repo-graph` ([`plan`], with the
//!   `.gitea` narrowing in [`plan_gitea`] and the git reader in [`plan_repo`]), the matrix and the base of a run in [`plan_ci`], the
//!   command in [`plan_cmd`]. Tested against recorded answers (the script was retired 2026-11-18, ADR 0022 R4). `plan --since-run <run>`
//!   reruns only what failed in a finished run ([`plan_since`]).
//! - `ci setup-rust`: the compile cache and the Tauri Linux libraries of a CI job, the port of the setup-rust action's shell steps
//!   ([`ci_setup_rust`]), over [`ci_tool`], the wrapper contract for third-party programs a CI step runs (docs/plans/ci-in-rust.md);
//! - `ci build-jobs [<split>]`: CARGO_BUILD_JOBS and NEXTEST_TEST_THREADS for a job, the port of `conformance/ci/build-jobs.sh`
//!   ([`ci_build_jobs`]).
//! - `ci fleet <class>`: the declared per-class CI layout (`docs/ci-fleet.toml`), the one accessor ([`ci_fleet`]).
//! - `audit nightly|compare`: advisory audits of every lockfile, main's nightly and a change's new findings only ([`audit`], ER-41).
//! - `locks sync`: the command that regenerates every lockfile and the workspace hack ([`locks`]).
//! - `locks guard [--write]`: a dependency added to a shared crate changes neither the workspace hack, the features of a watched crate
//!   nor a lockfile without that change in the same commit ([`locks_guard`], report-only).
//! - `ci stable-workspace|node-caches|host-tools|sccache-stats|build-folder|prune-build-folder|prune-folder|prune-agent-builds|
//!   host-cleanup`: the host-runner steps of the kit, the ports of the actions of the same names and of `build-folder.sh`, the prune
//!   scripts and `host-cleanup.sh` ([`ci_host`], docs/plans/ci-in-rust.md WP-4). Every deletion goes through its guarded remove.
//! - `ci release-isolation setup|record|verify`: a tag build reads nothing kept ([`release_isolation`], ADR 0085).
//! - `disk check|report|scan|clean|adopt|record`: free-space check, usage tracking (owner records and a SQLite index) and clean-up
//!   of merged and stale-pushed folders ([`disk`]).
//! - `debrief test-setup`: libduckdb, the store worker and the plugins for Debrief's host tests, as CI's `rust tests` job has them
//!   ([`debrief_test_setup`], user decision 245).
//! - `load`: start, hold or stop for new agents, from the load, the free disk and the CI queue ([`load`], ER-24).
//! - `places`: the machine's dev folders, derived from `paddock.worktreeRoot` for the scripts, `--pinned` for the VM guards ([`places`]).
//! - `ci triage <run>`: NEW, ALREADY FAILING ON MAIN or FLAKY for each failed test of a run ([`ci_runs::triage`]).
//! - `worktree add|claim|reassign|release|drop|list|clean`: agent worktrees locked with an owner note and
//!   bound to their agent ([`worktree`], ADR 0083).
//! - `pr open|label|list|sync|plan-status`: the branch ledger on Gitea draft pull requests with labels, and plan rows checked
//!   against it ([`pr`], docs/plans/merge-queue.md).

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

// `pub mod <name>;` for every file of src/ (and every folder with a mod.rs): written by build.rs from the file names (user decision 417,
// ER-40), so a new module edits no list here. The one module with an attribute is declared below.
include!(concat!(env!("OUT_DIR"), "/lib_mods.rs"));
// The modules written as `<name>.rs` beside a `<name>/` folder of submodules (no mod.rs): a `#[path]` file would look for its submodules
// beside it, so these are declared here, plainly.
pub mod ci_runner_health;
pub mod debrief_test_setup;
pub mod deps_cache;
pub mod escape;
pub mod health;
pub mod kept_folders;
pub mod mutants_gate;
pub mod plan_graph;
pub mod repo_model;
pub mod run_scope;
pub mod safe_remove;
// Private: its parts are `pub(crate)`, and `run` is re-exported below.
mod cli;
// Unix only: it starts the helper through a POSIX shell, and every test that uses it is `#[cfg(unix)]`.
#[cfg(all(test, unix))]
mod test_sleeper;

pub use cli::run;
