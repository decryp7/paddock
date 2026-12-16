use crate::cmd::{Flow, Io};
use crate::deny_policy;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 150;


/// The extra `cargo deny check` options of this run's kind (user decision 227, 2026-12-03): `--warn yanked` on a branch, trial, train or push
/// to main, nothing on the nightly, a tag or a release run (deny.toml keeps `yanked = "deny"`). Prints one line; exit 0.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: deny_policy::DenyFlagsArgs,
}

pub(crate) fn run(_args: Args, io: &mut Io<'_>) -> Flow {
    Flow::Exit(deny_policy::run(io.out, io.err))
}
