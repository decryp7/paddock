use crate::ci_runs;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 475;

/// One test run N times on one OS's CI runner (user decision 753): dispatches `run-test.yml` on a pushed branch (never main or a
/// train) through the runner-busy guard of `ci dispatch`, prints `run <id>`, waits once within --max and reports each test's passes and
/// failures, each failure's first error, the job's log and the results artifact. Exit 0 green, 5 red, 6 not measured.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_runs::run_test::RunTestArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(ci_runs::run_test::command(&args.inner))
}
