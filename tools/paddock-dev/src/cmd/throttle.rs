use crate::cmd::{Flow, Io};
use crate::heavy_cmd;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 40;


/// Run a command through the machine-wide throttle slot (ER-24), found the way `check --pre-push` finds it; git hooks use it.
/// `./dev heavy` is the old name: it still works and prints a one-line deprecation.
#[derive(clap::Args)]
#[command(alias = "heavy")]
pub(crate) struct Args {
    #[command(flatten)]
    inner: heavy_cmd::ThrottleArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(heavy_cmd::command(&a))
}
