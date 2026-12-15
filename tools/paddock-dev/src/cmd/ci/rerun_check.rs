use crate::ci_runs;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 510;


/// In a failed-only round's test step: every failed test the rerun filter names must select a test at this commit (a renamed or
/// removed one fails with an `::error::` naming it, never a warning; ER-10, ER-33). Exit 5 with the names.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_runs::RerunCheckArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_runs::rerun_check(&a))
}
