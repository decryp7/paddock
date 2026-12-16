use crate::ci_job_model;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 60;


/// ci.yml's job model (ADR 0123 §7): `check` builds it and fails on a job that breaks the conventions or a `render` that is not injective
/// over the legs the planner emits. Report-only (warnings, exit 0) until its first green run is recorded; the plan job and the member gate run it.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_job_model::JobModelArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_job_model::command(&a))
}
