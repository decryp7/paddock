use crate::cmd::{Flow, Io};
use crate::pre_push;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 370;

/// May the commit land (ER-49)? Needs the complete green CI run on that exact commit, and rule 54 when it is due (user decision 550:
/// nothing of this machine counts). Exit 0 landable, 5 refused, 6 not held (an unfinished, missing or unreadable run is never a pass).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: pre_push::landing_held::LandingHeldArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(pre_push::landing_held::landing_held(&a))
}
