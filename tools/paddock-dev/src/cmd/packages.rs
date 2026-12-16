use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 90;


/// The Paddock packages (ADR 0123 section 6): `publish` is the dry run of the crates and npm packages a `v*` tag publishes, and the publish itself in CI.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: crate::packages::PackagesCommand,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let command = args.command;
    Flow::Report(crate::packages::command(command))
}
