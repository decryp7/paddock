use crate::ci_runs;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 480;


/// Dispatch a workflow once no other run is on its single-machine runner (macOS, Windows): waits like `wait --ci-run`, at
/// most --max, then ends with an `::error::` naming the busy run. Linux-only workflows dispatch at once, and so does a train
/// (`train/*`) whose workflow waits in its own first job (the runner-wait action), so scheduled runs see it queued.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_runs::DispatchArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_runs::dispatch(&a))
}
