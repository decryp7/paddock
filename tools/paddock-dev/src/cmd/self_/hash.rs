use crate::cmd::{Flow, Io};
use crate::input_hash;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;


/// Print the input hash this binary's sources, dependencies and compiler give, and the hash it was built from.
#[derive(clap::Args)]
pub(crate) struct Args {}

pub(crate) fn run(_args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(input_hash::command())
}
