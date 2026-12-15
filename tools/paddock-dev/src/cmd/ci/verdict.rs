use crate::ci_runs;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 380;


/// Is there a full green run of a workflow on a commit? The one reader of the runs for that verdict (the tag workflow asks
/// it). A run counts if it is a push to main or its plan job logged `plan mode: full=true`; the newest full run decides.
/// Exit 0 full green (with `--landing` also green with fix items: FLAKY tests in untouched code), 5 red, only partial runs, or
/// fix items without `--landing` (a tag needs a run without them), 6 not measured (never a pass).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_runs::VerdictArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_runs::verdict(&a))
}
