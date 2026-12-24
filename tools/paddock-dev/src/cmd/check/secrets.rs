use crate::cmd::{Flow, Io};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 36;

/// Searches commits for secrets with the gitleaks version and settings of CI's job, before they are pushed. Exit 1: something was found;
/// 6: this machine does not have that version (nothing is downloaded).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The commits, as `<base>..<tip>`.
    #[arg(long)]
    range: String,
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(crate::secrets::command(args.root, &args.range))
}
