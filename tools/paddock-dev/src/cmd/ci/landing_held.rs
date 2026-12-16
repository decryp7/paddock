use crate::cmd::{Flow, Io};
use crate::pre_push;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 370;


/// May the commit land (ER-49)? Needs the complete green CI run AND the green local slow rows (`./dev check --pre-push --member-gate
/// --set slow`) on the same commit. Exit 0 landable, 5 refused, 6 not held (an unfinished or missing half is never a pass).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: pre_push::landing_held::LandingHeldArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(pre_push::landing_held::landing_held(&a))
}
