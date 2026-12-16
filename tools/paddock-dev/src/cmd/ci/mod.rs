use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;


/// CI helpers.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: Sub,
}

// `Sub` (one variant per module of this folder) and `Sub::run` are written by build.rs from the file names: a new command is a new file.
include!(concat!(env!("OUT_DIR"), "/cmd_ci.rs"));

impl Args {
    /// Whether this command runs without the start check of the worktree root (`root_access`, user decision 421): only
    /// `ci runner-health`, the program that reports a lost disk, so it runs regardless.
    pub(crate) fn skips_the_root_check(&self) -> bool {
        matches!(self.command, Sub::RunnerHealthCmd(_))
    }
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    args.command.run(io)
}
