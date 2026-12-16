use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;


/// Remove the holds under `<cache>/held` whose run no longer exists (pid plus start time, never by name), and print
/// `swept <removed> <unverified>`; `./dev`'s prune runs it before it decides what to evict.
#[derive(clap::Args)]
pub(crate) struct Args {}

pub(crate) fn run(_args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(crate::tool_cache::sweep_command())
}
