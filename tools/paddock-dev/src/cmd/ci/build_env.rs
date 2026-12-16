use crate::ci_build_env;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 160;


/// PADDOCK_BUILD_COMMIT and PADDOCK_BUILD_DATE for the About page (the port of conformance/ci/build-env.mjs): appended to
/// $GITHUB_ENV and printed. Never fails.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_build_env::BuildEnvArgs,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Exit(ci_build_env::run(&a, io.out, io.err))
}
