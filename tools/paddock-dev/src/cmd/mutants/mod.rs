use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 110;


/// Mutation-testing of the diff (cargo-mutants `--in-diff`), mutants.yml (after a landing): a function whose every mutation passes
/// the tests is a finding. Report-only for now (warnings, exit 0).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: Sub,
}

// `Sub` (one variant per module of this folder) and `Sub::run` are written by build.rs from the file names: a new command is a new file.
include!(concat!(env!("OUT_DIR"), "/cmd_mutants.rs"));

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    args.command.run(io)
}
