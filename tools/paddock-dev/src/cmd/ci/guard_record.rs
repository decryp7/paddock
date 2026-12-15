use crate::ci_runs;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 520;


/// Records a dispatch guard's first green use (failed-first, green-main) in docs/ci-dispatch-guards.toml, which switches it from
/// report-only to blocking (ER-41). Refuses a run that is not a green train run dispatched through `ci dispatch`.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_runs::GuardRecordArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_runs::guard_record(&a))
}
