use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 25;
/// Porting a JavaScript check or script to Rust (user decisions 399 and 402): `claim` takes it on origin so one builder ports it.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: Sub,
}

// `Sub` (one variant per module of this folder) and `Sub::run` are written by build.rs from the file names: a new command is a new file.
// generated-mods:begin (`./dev check lists` writes these lines from the file names; never edited by hand, ER-40)
mod claim;
mod guard;
mod retire;
// generated-mods:end
include!(concat!(env!("OUT_DIR"), "/cmd_port.rs"));

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    args.command.run(io)
}
