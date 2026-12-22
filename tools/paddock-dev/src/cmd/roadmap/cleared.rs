use crate::cmd::roadmap::{Here, existing};
use crate::cmd::{Flow, Io};
use devkit_roadmap::Clearance;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 80;

/// Record the one commit a review cleared: the entry goes from review to landing, and `./dev land <branch>` takes the commit from it.
/// It holds while the branch is at that commit or at a pure merge of main into it.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The entry.
    id: u32,
    /// The commit the review read.
    #[arg(long, value_name = "SHA")]
    head: String,
    /// The review, a file.
    #[arg(long, value_name = "FILE")]
    review: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(Here::open().and_then(|here| {
        let what = Clearance {
            head: args.head.to_ascii_lowercase(),
            review: existing(&here.store, &args.review)?,
        };
        here.change(&format!("cleared {}", args.id), |map, _, now| {
            Ok(vec![map.cleared(args.id, what, now)?])
        })
    }))
}
