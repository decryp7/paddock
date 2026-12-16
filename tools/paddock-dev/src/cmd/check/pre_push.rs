use crate::cmd::{Flow, Io};
use crate::pre_push;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;


/// ER-9's fast gates for what this push changes (fmt, host and Windows Clippy, conformance,
/// commit-lint, lockfiles `--locked`), the commands CI runs, in parallel and bounded by load. A gate that could not run
/// is "not measured" (exit 6), never a pass; a failure is one line with its next step (exit 5). The pre-push hook runs it.
#[derive(clap::Args)]
#[command(long_flag = "pre-push")]
pub(crate) struct Args {
    #[command(flatten)]
    inner: pre_push::PrePushArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(pre_push::command(&a))
}
