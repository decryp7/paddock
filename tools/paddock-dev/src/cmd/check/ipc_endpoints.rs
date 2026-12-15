use crate::cmd::{Flow, Io};
use crate::ipc_endpoints;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 50;


/// C102 (ADR 0072): every listen site is in docs/ipc-endpoints.toml with an ending test or a reason, and the ratchet of
/// connection endings is well formed. With `--tag`, also refuses a release tag that a ratchet entry blocks.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// A release tag to check against the ratchet's `blocks_tag` patterns (for example `dyno-v1.2.0`).
    #[arg(long)]
    tag: Option<String>,
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let Args { tag, root } = args;
    Flow::Report(ipc_endpoints::command(root, tag))
}
