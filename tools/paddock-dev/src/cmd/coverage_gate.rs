use crate::cmd::{Flow, Io};
use crate::coverage_gate;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 72;

/// The line-coverage gate over an lcov file: `coverage-gate <lcov.info> [minimum percent]` (default 90); the security code's 99% target is report-only.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: coverage_gate::CoverageGateArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(coverage_gate::command(&a))
}
