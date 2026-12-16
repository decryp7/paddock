use crate::ci_nextest_exit;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 110;


/// What a report-only `cargo nextest run` step ended with, as an exit code (rule 113, user decision 288): the step
/// runs nextest, keeps its exit code and hands it here; a failed test is a warning and exit 0, no test run is exit 6, and any other code (the
/// build or the set-up broke) is exit 7, so the step needs no `continue-on-error`.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_nextest_exit::NextestExitArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_nextest_exit::command(&a))
}
