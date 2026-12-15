use crate::ci_runs;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 490;


/// The first job of a train run (the runner-wait action): wait, at most --max, until no older run has an unfinished job on this run's
/// single-machine runner (macOS, Windows). Fails open when the runs cannot be read; ends with an `::error::` at --max.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_runs::RunnerWaitArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_runs::runner_wait(&a))
}
