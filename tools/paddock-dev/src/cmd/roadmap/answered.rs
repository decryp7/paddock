use crate::cmd::roadmap::Here;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 140;

/// Close a question with the decision that answers it.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The question.
    id: u32,
    /// The entry of the decision.
    #[arg(long, value_name = "DECISION")]
    by: u32,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(Here::open().and_then(|here| {
        here.change(&format!("answered {}", args.id), |map, _, now| {
            Ok(vec![map.answered(args.id, args.by, now)?])
        })
    }))
}
