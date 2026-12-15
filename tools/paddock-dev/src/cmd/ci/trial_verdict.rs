use crate::ci_runs;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 390;


/// What the member's own trial run says (the run `./dev merge sync-member` dispatched with `ci dispatch --trial`): `green` (exit 0),
/// `red` (5), `running`, `no-run` or `not-measured` (6, never a pass). Read by `merge check`.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_runs::TrialVerdictArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_runs::trial_verdict(&a))
}
