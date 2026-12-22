use crate::cmd::roadmap::Here;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 90;

/// Close an entry with what proves it. `land` does it by itself for work whose branches are all on main; a decision is judged by a person.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The entry.
    id: u32,
    /// The commit, run or file that proves it.
    #[arg(long)]
    evidence: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(Here::open().and_then(|here| {
        here.change(&format!("done {}", args.id), |map, _, now| {
            Ok(vec![map.done(args.id, &args.evidence, now)?])
        })
    }))
}
