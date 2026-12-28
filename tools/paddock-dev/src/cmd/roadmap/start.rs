use crate::cmd::roadmap::Here;
use crate::cmd::{Flow, Io};
use devkit_roadmap::StartAs;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 50;

/// Start an entry by hand (`worktree add` does it by itself). With a branch it takes the place in building, and is refused while another
/// one has it.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The entry.
    id: u32,
    /// The branch of the work; without one the entry takes no place.
    #[arg(long)]
    branch: Option<String>,
    /// Who does it.
    #[arg(long)]
    owner: Option<String>,
    /// Pass the limit, with the reason. One entry in building may be urgent.
    #[arg(long, value_name = "REASON")]
    urgent: Option<String>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(Here::open().and_then(|here| {
        let how = StartAs {
            branch: args.branch,
            owner: args.owner,
            urgent: args.urgent,
        };
        here.change(&format!("start {}", args.id), |map, settings, now| {
            let mut said = vec![map.start(args.id, how, &settings.limits, now)?];
            said.extend(crate::roadmap::records_of(map, settings, &here.sight, args.id));
            Ok(said)
        })
    }))
}
