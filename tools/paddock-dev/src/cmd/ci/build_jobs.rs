use crate::ci_build_jobs;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 130;


/// CARGO_BUILD_JOBS and NEXTEST_TEST_THREADS for the job: the runner's share of the host (the port of
/// conformance/ci/build-jobs.sh). Assignments to $GITHUB_ENV (or standard output without it), the reason on standard error.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_build_jobs::BuildJobsArgs,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Exit(ci_build_jobs::run(&a, io.out, io.err))
}
