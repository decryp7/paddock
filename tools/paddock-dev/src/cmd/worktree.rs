use crate::cmd::{Flow, Io};
use crate::worktree;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 150;

/// Agent worktrees (ADR 0083): add, claim, reassign, release, drop, list and clean. The caller's agent id is self-declared
/// until the guard hook (RT-7) passes the real one.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: worktree::WorktreeCommand,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let command = args.command;
    Flow::Report(worktree::command(command, crate::land::real::merges_cleared))
}
