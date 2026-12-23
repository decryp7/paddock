use crate::cmd::roadmap::Here;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 60;

/// Hand an entry back by hand (`worktree drop` of a pushed branch does it by itself): into review, or "ready" while review is taken.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The entry.
    id: u32,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(Here::open().and_then(|here| {
        here.change(&format!("hand back {}", args.id), |map, settings, now| {
            Ok(vec![map.hand_back(args.id, &settings.limits, now)?])
        })
    }))
}
