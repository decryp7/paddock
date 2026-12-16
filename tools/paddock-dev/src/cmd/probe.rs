use crate::cmd::{Flow, Io};
use crate::probe;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 71;

/// The diagnostics that read this machine for real (ER-14, rule 117): `list` them, `run` one by name, never in CI. A test never does this.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: probe::ProbeArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(probe::command(&a))
}
