use crate::cmd::{Flow, Io};
use crate::registrations;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 35;

/// What a new module or setting still lacks, in one list (decision 400): C175, C178 and the declaration table's order together,
/// each with its writer (`./dev new module|setting`). Exits 1 when something is missing.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let Args { root } = args;
    Flow::Report(registrations::command(root))
}
