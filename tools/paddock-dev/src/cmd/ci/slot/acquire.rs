use crate::cmd::{Flow, Io};
use crate::slots;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;


/// Take the first free slot of 1..=N and keep it until the owner folder is gone or `release` is called. Prints sN.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: slots::AcquireArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(slots::acquire(&a))
}
