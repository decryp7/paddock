use crate::ci_isolation;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;


/// The CI kit's job isolation on a host runner: slots, kept folders, ports, process patterns, temp folders (the port of
/// `conformance/ci/job-isolation.sh`). Values go to standard output, messages to standard error.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_isolation::IsolationArgs,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Exit(ci_isolation::run(&a, io.out, io.err))
}
