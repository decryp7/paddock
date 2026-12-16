use crate::cmd::{Flow, Io};
use crate::heavy_install;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 50;


/// Install the `throttle` binary of a release into `<dev-targets>/throttle/bin`: downloads the asset for this OS, checks its SHA256SUMS entry, renames it into place, records the version.
#[derive(clap::Args)]
#[command(alias = "heavy-install")]
pub(crate) struct Args {
    #[command(flatten)]
    inner: heavy_install::InstallArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(heavy_install::command(&a))
}
