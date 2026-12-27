use crate::cmd::{Flow, Io};
use crate::coverage_profiles;
/// Where the command stands in `--help`, ascending: before `coverage-gate`, as it runs before it.
#[allow(dead_code)]
pub const ORDER: u32 = 71;

/// Names the damaged and empty coverage profiles of a folder and counts them: over 10, or when that can't be found out, the coverage is not measured.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: coverage_profiles::CoverageProfilesArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(coverage_profiles::command(&args.inner))
}
