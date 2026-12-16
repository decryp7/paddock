use crate::cmd::{Flow, Io};
use crate::locks_guard;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;


/// The shared-crate dependency guard: the workspace hack, the resolved features of the watched crates (docs/shared-crate-features.toml)
/// and every Cargo.lock agree with the manifests. Report-only for now (warnings, exit 0). `--write` regenerates the pins file.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// Rewrite the pins file from what Cargo resolves now (keeps the watch list).
    #[arg(long)]
    write: bool,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    Flow::Report(locks_guard::command_guard(a.root, a.write))
}
