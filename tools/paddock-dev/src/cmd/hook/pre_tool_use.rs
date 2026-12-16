use crate::cmd::{Flow, Io};
use crate::hook;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;


/// The PreToolUse guard: reads one tool call as JSON on standard input, prints a deny decision or nothing. Exit 0 always.
#[derive(clap::Args)]
pub(crate) struct Args {}

pub(crate) fn run(_args: Args, io: &mut Io<'_>) -> Flow {
    Flow::Exit(hook::pre_tool_use(&mut std::io::stdin(), io.out, io.err))
}
