use crate::cmd::{Flow, Io};
use crate::slots;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 40;


/// Check that this job still holds its slot (the lock file is the one it locked, its holder lives; a lost lane is an error).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: slots::CheckArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(slots::check(&a))
}
