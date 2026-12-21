use crate::cmd::{Flow, Io};
use crate::test_cache;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 420;

/// The test-result cache (ADR 0116): `run` the nextest of a Cargo workspace with each unchanged package's pass reused, `lookup` what
/// would be reused, or `audit` the local store. Shadow mode (report-only) until docs/test-cache.toml records two green counting landing runs (`ci test-cache shadow-run`).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: test_cache::cmd::TestCacheArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(test_cache::cmd::command(&a))
}
