use crate::cmd::{Flow, Io};
use crate::unresolved_new;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 60;

/// The push row `unresolved-imports`: an import the planner cannot resolve (computed, of no tracked file, or in a file it cannot read) that
/// the range's tip has and its merge base has not is red; the model is read, nothing is compiled or run. One side unreadable: not measured (exit 6).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The commit range of the push (`<base>..<head>`).
    #[arg(long)]
    range: String,
    /// The repository root (default: the folder containing .git).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let Args { range, root } = args;
    Flow::Report(unresolved_new::command(&range, root))
}
