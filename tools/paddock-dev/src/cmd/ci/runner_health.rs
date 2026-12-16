use crate::ci_runner_health;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 355;

/// The runner health probe (user decision 412), run every 5 minutes by a LaunchAgent on the developer's Mac (docs/dev-setup.md,
/// "Runner health alert"): reads each runner's status from the Gitea API (`PADDOCK_RUNNER_HEALTH_TOKEN`, never printed) and sends a macOS
/// notification when a runner has been offline more than `--offline-minutes`. Exit 0 well, 5 a runner offline past the limit, 6 not measured.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_runner_health::RunnerHealthArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_runner_health::command(&a))
}
