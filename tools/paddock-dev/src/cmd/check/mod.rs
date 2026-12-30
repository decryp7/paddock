use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 140;

/// Repository checks of the family.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: Sub,
}

// `Sub` (one variant per module of this folder) and `Sub::run` are written by build.rs from the file names: a new command is a new file.
// generated-mods:begin (`./dev check lists` writes these lines from the file names; never edited by hand, ER-40)
mod dropped_errors;
mod ipc_endpoints;
mod lists;
mod main_reads;
mod new_id;
mod pre_push;
mod registrations;
mod run;
mod secrets;
mod test_features;
mod unresolved;
// generated-mods:end
include!(concat!(env!("OUT_DIR"), "/cmd_check.rs"));

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    args.command.run(io)
}
