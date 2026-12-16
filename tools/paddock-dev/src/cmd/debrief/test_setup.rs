use crate::cmd::{Flow, Io};
use crate::debrief_test_setup;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;


/// Make this worktree ready for Debrief's host tests; idempotent (see `debrief_test_setup`).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: debrief_test_setup::TestSetupArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(debrief_test_setup::command(&a))
}
