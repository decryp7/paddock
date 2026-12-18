use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 160;

/// The local sccache for an agent's own cargo calls: `eval "$(./dev sccache env)"` installs the pinned release when needed,
/// starts the one local server and prints the `export` lines (RUSTC_WRAPPER and the cache settings). Warns and prints nothing
/// when sccache cannot be used (the build then runs without it).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: Sub,
}

// `Sub` (one variant per module of this folder) and `Sub::run` are written by build.rs from the file names: a new command is a new file.
// generated-mods:begin (`./dev check lists` writes these lines from the file names; never edited by hand, ER-40)
mod env;
mod restart;
// generated-mods:end
include!(concat!(env!("OUT_DIR"), "/cmd_sccache.rs"));

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    args.command.run(io)
}
