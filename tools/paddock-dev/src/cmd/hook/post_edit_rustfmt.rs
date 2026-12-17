use crate::cmd::{Flow, Io};
use crate::hook;
use crate::input_hash::Real;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;

/// The PostToolUse formatter: reads one `Edit` or `Write` call as JSON on standard input and runs rustfmt on the `.rs` file it wrote. Never fails the edit: exit 0 always.
#[derive(clap::Args)]
pub(crate) struct Args {}

pub(crate) fn run(_args: Args, io: &mut Io<'_>) -> Flow {
    Flow::Exit(hook::post_edit::post_edit_rustfmt(&mut std::io::stdin(), io.err, &Real))
}
