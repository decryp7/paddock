use crate::ci_runs;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 450;


/// Records the first green run of a scope producer in docs/ci-scope-first-runs.toml, which switches `ci verdict` from the producer's
/// old line to its declared scope (ER-41, ADR 0113). Refuses a run that is not green, complete and run.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_runs::ScopeRecordArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_runs::scope_record(&a))
}
