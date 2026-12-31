use crate::cmd::{Flow, Io};
use crate::leg_first::FirstArgs;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 511;

/// Runs the tests of a CI leg that failed in the branch's last red run, before everything else of the leg. When one fails again it ends the job
/// (exit 5); else the leg goes on and runs everything, these tests included. A test that is gone is a warning.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: FirstArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    match crate::repo_root::repo_root(None) {
        Ok(root) => Flow::Exit(crate::leg_first::run(&args.inner, &root)),
        Err(e) => Flow::Report(Err(e)),
    }
}
