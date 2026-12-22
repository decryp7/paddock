use crate::cmd::roadmap::Here;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 70;

/// Take an entry back from review or landing into building: never refused, also when building is full.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The entry.
    id: u32,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(Here::open().and_then(|here| here.change(&format!("back {}", args.id), |map, _, now| Ok(vec![map.back(args.id, now)?]))))
}
