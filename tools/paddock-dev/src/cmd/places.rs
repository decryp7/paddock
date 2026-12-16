use crate::cmd::{Flow, Io};
use crate::places;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 70;


/// The machine's dev folders, derived from `git config paddock.worktreeRoot` (docs/dev-setup.md): dev-targets, dev-disk,
/// vm-data, lock-root and main-checkout; `--get <name>` prints one, `--pinned` ignores every environment variable.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: places::PlacesArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(places::command(&a))
}
