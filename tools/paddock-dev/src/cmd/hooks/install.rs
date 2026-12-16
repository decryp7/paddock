use crate::cmd::{Flow, Io};
use crate::hook;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;


/// Copy this binary to <git-common-dir>/paddock/hooks/ and write the shim tools/githooks/claude-pre-tool-use.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: hook::install::InstallArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(hook::install::command(&a))
}
