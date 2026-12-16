use crate::cmd::{Flow, Io};
use crate::deps_cache;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 170;


/// The shared cache of `node_modules` and `ui/dist`: `install` and `ui` give this worktree a copy-on-write clone of a result built
/// once per content key under `<dev-targets>/cache/npm`, or build it once.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: deps_cache::DepsCommand,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let command = args.command;
    Flow::Report(deps_cache::command(command))
}
