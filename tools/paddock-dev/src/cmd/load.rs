use crate::cmd::{Flow, Io};
use crate::load;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 60;


/// One line for the coordinator: start, hold or stop for new agents, from the load, the free disk of the dev-targets folder and the CI queue (ER-24).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: load::LoadArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(load::command(&a))
}
