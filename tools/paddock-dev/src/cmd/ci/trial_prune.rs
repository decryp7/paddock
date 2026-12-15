use crate::ci_runs;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 500;


/// Delete the `trial/*` refs (`ci dispatch --trial`) of branches that are gone or landed on main (ADR 0098 WP-4).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_runs::TrialPruneArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_runs::trial_prune(&a))
}
