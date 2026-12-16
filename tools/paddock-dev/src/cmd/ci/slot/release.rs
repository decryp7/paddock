use crate::cmd::{Flow, Io};
use crate::slots;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;


/// Let a slot go and wait until it is free.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: slots::ReleaseArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(slots::release(&a))
}
