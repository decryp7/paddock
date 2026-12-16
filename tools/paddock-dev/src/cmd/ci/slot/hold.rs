use crate::cmd::{Flow, Io};
use crate::slots;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 60;


/// The detached holder that `acquire` starts. Not for people.
#[derive(clap::Args)]
#[command(hide = true)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: slots::HoldArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(slots::hold(&a))
}
