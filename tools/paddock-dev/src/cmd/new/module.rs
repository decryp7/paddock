use crate::cmd::{Flow, Io};
use crate::scaffold;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;

/// A paddock-dev module: its source file, `pub mod` in lib.rs, its layer entry (C178) and its test module with the path rule of C171.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The module name (lower case, `_`).
    name: String,
    /// The layer of tools/paddock-dev/layers.toml it belongs to.
    #[arg(long, default_value = "repo")]
    layer: String,
    /// The repository root (default: the folder containing .git).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let Args { name, layer, root } = args;
    Flow::Report(scaffold::new_module(root, &name, &layer))
}
