use crate::cmd::{Flow, Io};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;

/// Fetches what `bundle make` needs on this system from our package store, each file known by its hash
/// (`crates/paddock-bundle/packing-tools.toml`), with the read token in PADDOCK_DEV_TOKEN. In a CI job the later steps find the tools.
/// Exit 6: the store doesn't have a file yet, and its line says who puts it there.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// A new folder, where the tools go.
    folder: PathBuf,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    Flow::Exit(crate::bundle::tools(&args.folder, io.out))
}
