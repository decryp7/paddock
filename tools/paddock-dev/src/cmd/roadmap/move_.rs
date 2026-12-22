use crate::cmd::roadmap::Here;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 40;

/// Change the order of work: the order of the open entries in the file. `move 912 --before 907`.
#[derive(clap::Args)]
#[command(group = clap::ArgGroup::new("place").required(true))]
pub(crate) struct Args {
    /// The entry.
    id: u32,
    /// The entry it goes in front of.
    #[arg(long, value_name = "NUMBER", group = "place")]
    before: Option<u32>,
    /// The entry it goes behind.
    #[arg(long, value_name = "NUMBER", group = "place")]
    after: Option<u32>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(Here::open().and_then(|here| {
        // clap lets exactly one of the two through.
        let (after, other) = (args.after.is_some(), args.after.or(args.before).unwrap_or(args.id));
        here.change(&format!("move {}", args.id), |map, _, _| {
            Ok(vec![map.reorder(args.id, after, other)?])
        })
    }))
}
