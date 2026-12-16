use crate::ci_s3_guard;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 40;


/// The localhost proxy in front of CI's S3 compile cache that cuts a request the store does not answer (user decision
/// 2026-11-20): `ci setup-rust` starts it, `ci sccache-stats` stops it.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: ci_s3_guard::GuardCommand,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let command = args.command;
    Flow::Exit(ci_s3_guard::run(&command, io.out, io.err))
}
