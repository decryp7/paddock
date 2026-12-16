use crate::cmd::{Flow, Io};
use crate::queue;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 220;


/// The merge queue (docs/plans/merge-queue.md): `queue tick` takes one step. Reads GITEA_TOKEN (queue-bot's).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: queue::QueueCommand,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let command = args.command;
    Flow::Report(queue::command(command))
}
