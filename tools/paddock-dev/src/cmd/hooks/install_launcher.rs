use crate::cmd::{Flow, Io};
use crate::hook;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;

/// Copy scripts/run-latest.sh to <PADDOCK_DEV_HOME or ~/.paddock-dev>/bin/run-latest.sh, stamped with its source.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: hook::launcher::LauncherArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(hook::launcher::command(&args.inner))
}
