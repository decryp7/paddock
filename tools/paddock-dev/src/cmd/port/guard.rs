use crate::cmd::{Flow, Io};
use crate::port;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;

/// The push row `port-claims` (decision 402): every JavaScript or shell tooling file the commit range deletes needs a claim on origin
/// (`port claim`). Not measured (exit 6) when origin cannot be read; a deleted file with no claim exits 5.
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
    Flow::Report(port::guard_command(&range, root))
}
