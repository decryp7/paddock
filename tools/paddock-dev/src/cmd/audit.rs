use crate::audit;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 100;


/// Advisory audits (cargo deny, npm audit): `nightly` on main, `compare` judges only what a change adds.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: audit::AuditCommand,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let command = args.command;
    Flow::Report(audit::command(command))
}
