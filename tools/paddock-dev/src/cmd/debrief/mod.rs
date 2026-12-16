use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 190;


/// Debrief's developer chores. `test-setup` gives the worktree what the host tests need (the pinned libduckdb, the store worker and
/// the plugins in the worktree's own build folder, and a git-ignored cargo config with `DUCKDB_LIB_DIR` and `DEBRIEF_PLUGINS`).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: Sub,
}

// `Sub` (one variant per module of this folder) and `Sub::run` are written by build.rs from the file names: a new command is a new file.
// generated-mods:begin (`./dev check lists` writes these lines from the file names; never edited by hand, ER-40)
mod test_setup;
// generated-mods:end
include!(concat!(env!("OUT_DIR"), "/cmd_debrief.rs"));

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    args.command.run(io)
}
