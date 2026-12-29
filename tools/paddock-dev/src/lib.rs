//! The developer and CI tool of the Paddock monorepo (ADR 0022), following `paddock-cli`'s conventions: `--json` makes
//! standard output exactly one JSON object, errors name the next step, and the exit codes are `paddock_cli::Exit`'s.
//!
//! R0 (this package) holds the skeleton and these groups of commands:
//!
//! - `self hash`: the content address of the binary ([`input_hash`]);
//! - `ci slot acquire|release|status`: job-isolation slots over kernel file locks ([`slots`], backed by `paddock-slots`);
//! - `ci isolation`: the CI kit's job isolation ([`ci_isolation`], ADR 0025);
//! - `wait`: one bounded wait for a command of `./dev run`, a process, a log line or a CI run ([`wait`]);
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
//! - `ci build-jobs [<split>]`: logs the load at the start of a job and sets no job, thread or worker number (its shell twin is deleted)
//!   ([`ci_build_jobs`]).
//! - `audit nightly|compare`: advisory audits of every lockfile, main's nightly and a change's new findings only ([`audit`], ER-41).
//! - `locks sync`: the command that regenerates every lockfile and the workspace hack ([`locks`]).
//! - `locks guard [--write]`: a dependency added to a shared crate changes neither the workspace hack, the features of a watched crate
//!   nor a lockfile without that change in the same commit ([`locks_guard`], report-only).
//! - `ci stable-workspace|node-caches|host-tools|sccache-stats|build-folder|prune-build-folder|prune-folder|prune-agent-builds|
//!   host-cleanup`: the host-runner steps of the kit, which the actions of the same names run ([`ci_host`], docs/plans/ci-in-rust.md WP-4). Every deletion goes through its guarded remove.
//! - `ci release-isolation setup|record|verify`: a tag build reads nothing kept ([`release_isolation`], ADR 0085).
//! - `disk check|report|scan|clean|adopt|record`: free-space check, usage tracking (owner records and a SQLite index) and clean-up
//!   of merged and stale-pushed folders ([`disk`]).
//! - `debrief test-setup`: libduckdb, the store worker and the plugins for Debrief's host tests, as CI's `rust tests` job has them
//!   ([`debrief_test_setup`], user decision 245).
//! - `health [check]`: one environment check over disk, load, memory, swap, open files and the kept build folders; `check` warns and, at
//!   85% disk, prunes the oldest build output, and never fails ([`env_health`], decision 805).
//! - `load`: start, hold or stop for new agents, from the load, the free disk and the CI queue ([`load`], ER-24).
//! - `places`: the machine's dev folders, derived from `paddock.worktreeRoot` for the scripts, `--pinned` for the VM guards ([`places`]).
//! - `probe`: the diagnostics that read this machine for real, by name, never in CI ([`probe`]).
//! - `ci triage <run>`: NEW, ALREADY FAILING ON MAIN or FLAKY for each failed test of a run ([`ci_runs::triage`]).
//! - `worktree add|claim|reassign|release|drop|list|clean`: agent worktrees locked with an owner note and
//!   bound to their agent ([`worktree`], ADR 0083).
//! - `roadmap [init|add|edit|move|start|hand-back|back|cleared|done|show|check|find|ask|answered]`: the one place for decisions, work and
//!   todos ([`roadmap`], over the crate `devkit-roadmap`); `worktree add` and `drop` and `land` write into it by themselves.
//! - `pr open|label|list|sync|plan-status`: the branch ledger on Gitea draft pull requests with labels, and plan rows checked
//!   against it ([`pr`], docs/plans/merge-queue.md).

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

// generated-mods:begin (`./dev check lists` writes these lines from the file names; never edited by hand, ER-40)
pub mod active_apps;
pub mod append_driver;
pub mod audit;
pub mod base_ref;
pub mod cargo_target;
pub mod check;
pub mod check_ids;
pub mod child_env;
pub mod ci_build_env;
pub mod ci_build_jobs;
pub mod ci_cargo_downloads;
pub mod ci_dev_tool_store;
pub mod ci_dyno_linux_units;
pub mod ci_files;
pub mod ci_host;
pub mod ci_isolation;
pub mod ci_job_model;
pub mod ci_nextest_exit;
pub mod ci_old_versions;
pub mod ci_run;
pub mod ci_runs;
pub mod ci_rust_pin;
pub mod ci_s3_guard;
pub mod ci_server;
pub mod ci_setup_rust;
pub mod ci_setup_windows;
pub mod ci_tool;
pub mod cmd;
pub mod cmd_scan;
pub mod coverage_gate;
pub mod coverage_profiles;
pub mod curl_config;
pub mod deny_policy;
pub mod disk;
pub mod download;
pub mod env_health;
pub mod escape_ci;
pub mod facts;
pub mod fan_out;
pub mod full_tree;
pub mod gate_rows;
pub mod gates;
pub mod generators;
pub mod git;
pub mod git_ask;
pub mod git_diff;
pub mod git_env;
pub mod hook;
pub mod host_tests;
pub mod http;
pub mod input_hash;
pub mod ipc_endpoints;
pub mod job_outcome;
pub mod js_value;
pub mod kept_names;
pub mod known_copies;
pub mod land;
pub mod land_hold;
pub mod lessons_driver;
pub mod lists_driver;
pub mod load;
pub mod locks;
pub mod locks_guard;
pub mod log_text;
pub mod look;
pub mod looked;
pub mod merge_check;
pub mod merge_drivers;
pub mod next;
pub mod nextest_log;
pub mod npm_allow;
pub mod os_placement;
pub mod overview;
pub mod packages;
pub mod pathfind;
pub mod places;
pub mod plan;
pub mod plan_cargo_lock;
pub mod plan_ci;
pub mod plan_cmd;
pub mod plan_gitea;
pub mod plan_repo;
pub mod plan_since;
pub mod plan_whole_tree;
pub mod port;
pub mod port_retire;
pub mod pr;
pub mod pre_push;
pub mod prerequisites;
pub mod probe;
pub mod process_env;
pub mod queue;
pub mod registers;
pub mod registrations;
pub mod release_isolation;
pub mod repo_inputs;
pub mod repo_root;
pub mod rfc3339;
pub mod roadmap;
pub mod rules_number;
pub mod run_settings;
pub mod run_step;
pub mod runs;
pub mod scaffold;
pub mod sccache_answer;
pub mod sccache_endpoint;
pub mod setup;
pub mod slots;
pub mod start_check;
pub mod stop_signals;
pub mod subject;
pub mod svg_drift;
pub mod test_cache;
pub mod test_cost;
pub mod test_features;
pub mod text_audits;
pub mod tool_cache;
pub mod trailers;
pub mod unresolved_new;
pub mod wait;
pub mod wait_lock;
pub mod worktree;
// generated-mods:end
// The modules written as `<name>.rs` beside a `<name>/` folder of submodules (no mod.rs): a `#[path]` file would look for its submodules
// beside it, so these are declared here, plainly.
pub mod debrief_test_setup;
pub mod deps_cache;
pub mod escape;
pub mod health;
pub mod kept_folders;
pub mod local_sccache;
pub mod mutants_gate;
pub mod plan_graph;
pub mod repo_model;
pub mod run_scope;
pub mod safe_remove;
pub mod secrets;
// Private: its parts are `pub(crate)`, and `run` is re-exported below.
mod cli;
// Unix only: it starts the helper through a POSIX shell, and every test that uses it is `#[cfg(unix)]`.
#[cfg(all(test, unix))]
mod test_sleeper;

/// The number of a process that surely doesn't run: 2147483647. That of a process that has ended is no substitute: Windows gives it to
/// somebody else a moment later (CI run 13247).
///
/// macOS counts to 99,999, and Linux to 4,194,304 at most. Windows gives out multiples of 4, and this is none. Should it leave out the last
/// two bits when it looks a number up, it looks for 2147483644, which would need over 500 million numbers in use. Each system answers here as
/// for a process that is gone: "no such process" (Unix), "invalid parameter" (Windows, where that means the same).
#[cfg(test)]
pub(crate) const NOBODY: u32 = i32::MAX.unsigned_abs();

pub use cli::run;
