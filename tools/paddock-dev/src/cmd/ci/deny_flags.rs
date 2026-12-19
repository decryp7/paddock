use crate::cmd::{Flow, Io};
use crate::deny_policy;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 150;

/// The extra `cargo deny check` options of this run's kind (user decisions 227 and 569): `--hide-inclusion-graph` always (a log of 35,000
/// lines slowed the server's last log upload), and every advisory lint as a warning on a branch, trial, train, push to main or the nightly
/// leg, no warning on a tag or a release run (deny.toml keeps `yanked = "deny"`). Prints one line; exit 0.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: deny_policy::DenyFlagsArgs,
}

pub(crate) fn run(_args: Args, io: &mut Io<'_>) -> Flow {
    Flow::Exit(deny_policy::run(io.out, io.err))
}
