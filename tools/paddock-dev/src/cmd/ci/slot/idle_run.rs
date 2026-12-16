use crate::cmd::{Flow, Io};
use crate::slots;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 50;


/// Run a command only while a slot is idle, holding its lock until the command ends (skips a busy slot).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: slots::IdleRunArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(slots::idle_run(&a))
}
