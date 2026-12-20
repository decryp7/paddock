use crate::cmd::{Flow, Io};
use crate::unresolved_new;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 60;

/// The push row `unresolved-imports`: a new import the planner cannot resolve is red (the model is read; nothing is compiled or run).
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
