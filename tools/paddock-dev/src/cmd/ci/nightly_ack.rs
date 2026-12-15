use crate::ci_runs;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 530;


/// Records the fix branch of a red job of the newest scheduled nightly on main (or `--run`), in the repository's state folder: a red
/// nightly holds trains' landings until each red job has one or a later nightly is green (user decision 359). The branch must be
/// pushed. Exit 0 recorded, 5 refused (not a red job), 6 the nightly could not be read.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_runs::NightlyAckArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_runs::nightly_ack(&a))
}
