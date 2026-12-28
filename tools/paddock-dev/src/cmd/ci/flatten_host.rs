use crate::ci_host;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 190;

/// The host steps, flattened into `./dev ci`.
pub(crate) use ci_host::HostStep as Steps;

pub(crate) fn run(a: Steps, io: &mut Io<'_>) -> Flow {
    Flow::Exit(ci_host::run(&a, &crate::ci_runs::step::asking, io.out, io.err))
}
