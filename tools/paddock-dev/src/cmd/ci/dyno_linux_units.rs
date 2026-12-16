use crate::ci_dyno_linux_units;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 90;


/// Dyno's release step 2c in CI (ported from the shell script of chore/dyno-linux-units-on-ci, which never landed): the benchmark-unit tests (`cargo test -p
/// dyno-agent --test bench_units -- --ignored`) in a systemd user manager. No manager (every CI container; decision 293: the workflow's `--probe` skips the job) is not measured, exit 6, never a pass; failing tests are a warning and exit 0 (report-only), cargo that cannot run is exit 7.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_dyno_linux_units::DynoLinuxUnitsArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_dyno_linux_units::command(&a))
}
