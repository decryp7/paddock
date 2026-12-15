use crate::ci_runs;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 430;


/// Whether a scheduled run ends early because a train's dispatch run is queued or running (skip=true|false to
/// GITHUB_OUTPUT). Fails open: an unreadable API lets the run proceed, with a warning.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_runs::ScheduleSkipArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_runs::schedule_skip(&a))
}
