use crate::cmd::{Flow, Io};
use crate::wait;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 30;

/// Wait, with a limit, for a command of `./dev run`, a process, a line in a file or a CI run. Use it instead of `pgrep -f` loops.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: wait::WaitArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(wait::command(&a))
}
