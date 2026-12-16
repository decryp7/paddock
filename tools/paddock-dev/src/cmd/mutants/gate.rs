use crate::cmd::{Flow, Io};
use crate::mutants_gate;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;


/// Run cargo-mutants over the Rust functions changed in `tools/paddock-dev` and `crates` since `--base`, after its positive control.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// The commit the change is measured from (the merge base).
    #[arg(long)]
    base: String,
    /// Test only this slice of the diff's mutants, `k/n` with k below n (cargo-mutants `--shard`): one leg of mutants.yml's matrix.
    #[arg(long)]
    shard: Option<String>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    Flow::Report(mutants_gate::command_gate(a.root, &a.base, a.shard.as_deref()))
}
