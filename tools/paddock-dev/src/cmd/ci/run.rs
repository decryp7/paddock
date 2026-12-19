use crate::ci_run;
use crate::cmd::{Flow, Io};
use std::io::Write;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 180;

/// The gate executor (ADR 0038 §1): the commands of one phase of a project's `paddock.ci.json`, one per line, a `cd` holds for the
/// lines after it, each logged with its duration and exit; the port of conformance/ci/run-commands.sh for every project (an app
/// under apps/, or crates, ui, conformance, tools, icons, eslint). `--list` prints the lines and runs nothing.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_run::RunArgs,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let mut a = args.inner;
    // The nightly tier (user decision 797): the plan job decided which conformance checks this run leaves to the nightly and handed the
    // list over (`PADDOCK_TIER_SKIP_CHECKS`); this reads it and says so, deciding nothing itself (one decision, read by both halves).
    if a.project == "conformance" && !a.list {
        let listed = crate::process_env::vars().find(|(k, _)| k == paddock_ci_config::settings::PADDOCK_TIER_SKIP_CHECKS.name);
        a.skip_checks = crate::nightly_tier::skip_ids(listed.as_ref().map_or("", |(_, v)| v.as_str()));
        if !a.skip_checks.is_empty() {
            let _ = writeln!(
                io.out,
                "::notice::{}: conformance checks left to the nightly (decided by the plan job, docs/nightly-tier.toml): {}",
                crate::nightly_tier::SKIPPED,
                a.skip_checks.iter().cloned().collect::<Vec<_>>().join(", ")
            );
        }
    }
    Flow::Exit(ci_run::run(&a, io.out, io.err))
}
