use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;

/// CI helpers.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: Sub,
}

// `Sub` (one variant per module of this folder) and `Sub::run` are written by build.rs from the file names: a new command is a new file.
// generated-mods:begin (`./dev check lists` writes these lines from the file names; never edited by hand, ER-40)
mod build_env;
mod build_jobs;
mod cache_audit;
mod cancel;
mod conformance_args;
mod deny_flags;
mod dev_tool_store;
mod dispatch;
mod dyno_linux_units;
mod fix_items;
mod flatten_host;
mod fleet;
mod guard_record;
mod isolation;
mod job_model;
mod job_record;
mod landing_held;
mod nextest_exit;
mod nightly_ack;
mod playwright_exit;
mod record_fixture;
mod release_isolation;
mod rerun_check;
mod reuse;
mod rule54;
mod run;
mod runner_health;
mod runner_wait;
mod rust_pin;
mod s3_guard;
mod schedule_skip;
mod scope;
mod scope_record;
mod setup_rust;
mod setup_windows_tests;
mod slot;
mod test_cache;
mod test_cost;
mod test_results;
mod trace;
mod triage;
mod trial_prune;
mod trial_verdict;
mod verdict;
// generated-mods:end
include!(concat!(env!("OUT_DIR"), "/cmd_ci.rs"));

impl Args {
    /// Whether this command runs without the start check of the worktree root (`root_access`, user decision 421): `ci runner-health`,
    /// the program that reports a lost disk, and the CI steps that answer with a contract of their own (plain lines, `::error::`, the
    /// step's own exit code), which the original member answered before the check (review br-ports-review-2026-12-16, P1 1).
    pub(crate) fn skips_the_root_check(&self) -> bool {
        matches!(
            self.command,
            Sub::RunnerHealthCmd(_)
                | Sub::IsolationCmd(_)
                | Sub::SetupRustCmd(_)
                | Sub::S3GuardCmd(_)
                | Sub::BuildJobsCmd(_)
                | Sub::DenyFlagsCmd(_)
                | Sub::FleetCmd(_)
                | Sub::BuildEnvCmd(_)
                | Sub::DevToolStoreCmd(_)
                | Sub::RunCmd(_)
                | Sub::HostCmd(_)
        )
    }
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    args.command.run(io)
}
