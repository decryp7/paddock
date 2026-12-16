use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 80;


/// C100 and the gate register (ADR 0060): is every check run somewhere?
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: Sub,
}

// `Sub` (one variant per module of this folder) and `Sub::run` are written by build.rs from the file names: a new command is a new file.
// generated-mods:begin (`./dev check lists` writes these lines from the file names; never edited by hand, ER-40)
mod check;
mod crate_coverage;
mod due;
mod inputs;
mod list;
mod model;
mod ratchet;
mod review_ahead;
// generated-mods:end
include!(concat!(env!("OUT_DIR"), "/cmd_gates.rs"));

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    args.command.run(io)
}

/// The repository root, for the commands of `gates` that take nothing else.
#[derive(clap::Args)]
pub(crate) struct RootArgs {
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    pub(crate) root: Option<std::path::PathBuf>,
}
