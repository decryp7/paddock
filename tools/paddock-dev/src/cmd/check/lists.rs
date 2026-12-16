use crate::check;
use crate::cmd::{Flow, Io};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 40;


/// The lists that name the Rust host's checks, written from the checks' own `impl Check` (user decision 2026-11-28, ER-40):
/// `conformance.rust` of conformance/paddock.ci.json and the table of Rust checks in conformance/README.md. `--check` changes
/// nothing and exits 1 with the difference when one is stale (`./dev gen check`, entry `rust-check-lists`).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// Only check; rewrite nothing (refused otherwise when CI=true).
    #[arg(long)]
    check: bool,
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let Args { check, root } = args;
    Flow::Report(check::lists::command(root, check))
}
