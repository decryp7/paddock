use crate::ci_dev_tool_store;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 170;


/// The runner-local store of `./dev`'s own binary on a Linux runner (user decision 109): `publish` keeps the verified tool by its
/// hash in a folder of the `/sccache` volume (the plan job's step; atomic, locked, size-limited, evicted). Never fails the job.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_dev_tool_store::StoreArgs,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Exit(ci_dev_tool_store::run(&a, &|k| std::env::var(k).ok(), io.out, io.err))
}
