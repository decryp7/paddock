use crate::cmd::{Flow, Io};
use crate::release_isolation;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 310;


/// Release mode (ADR 0085): a tag build reads nothing kept. `setup` makes the job's folders, `record` is the only
/// ledger writer, `verify` proves it.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: release_isolation::Command,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let command = args.command;
    Flow::Report(release_isolation::command(command))
}
