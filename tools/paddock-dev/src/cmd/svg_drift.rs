use crate::cmd::{Flow, Io};
use crate::svg_drift;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 74;

/// The SVG drift check (ER-40): re-exports every tracked `.drawio` with the pinned draw.io and fails when a committed SVG differs by more than the host's fonts.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: svg_drift::SvgDriftArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(svg_drift::command(&a))
}
