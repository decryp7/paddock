use crate::ci_fleet;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 140;


/// The runner class's declared layout from docs/ci-fleet.toml (user decision 175): `key=value` lines (jobs_per_host, reserved_cores,
/// reserved_ram_mb, rustc_mb, cores, test_threads; `-` where the class sets none). What conformance/ci/build-jobs.sh reads; one
/// `::error::` line and exit 1 when the file cannot be read.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_fleet::FleetArgs,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Exit(ci_fleet::run(&a, io.out))
}
