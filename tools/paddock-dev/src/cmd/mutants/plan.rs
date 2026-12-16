use crate::cmd::{Flow, Io};
use crate::mutants_gate;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;


/// Count the mutants of the diff since `--base` and plan the shards for them (`run`, `count`, `shards` to GITHUB_OUTPUT): mutants.yml's plan job.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// The commit the diff is measured from (the previous main tip).
    #[arg(long)]
    base: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    Flow::Report(mutants_gate::command_plan(a.root, &a.base))
}
