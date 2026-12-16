use crate::cmd::{Flow, Io};
use crate::gates;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 40;


/// The globs whose files change C100's answer (the planner's inputs).
#[derive(clap::Args)]
pub(crate) struct Args {}

pub(crate) fn run(_args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(gates::command::inputs())
}
