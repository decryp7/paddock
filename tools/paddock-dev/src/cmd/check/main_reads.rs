use crate::cmd::{Flow, Io};
use crate::pre_push::main_reads;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 66;

/// The push row `main-reads`: warns when origin/main's own tool can't read what the branch brings. It stops no push.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The commit range of the push (`<base>..<commit>`); the commit is the one that is checked out.
    #[arg(long)]
    range: String,
    /// The repository root (default: the folder containing .git).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(main_reads::command(&args.range, args.root.as_deref()))
}
