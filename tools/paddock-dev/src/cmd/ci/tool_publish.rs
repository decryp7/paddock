use crate::ci_tool_publish;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 175;

/// Publishes a tool of `tools/` (`paddock-dev`, `throttle`, `devkit`) to the generic package store by its input hash, binary first and
/// checksum last (the port of conformance/ci/dev-tool-publish.sh, user decision 379). `--mode main` builds and writes the main store
/// (exit 1 on a refusal); `--mode ci-tier --file <tool>` writes the CI tier of a train and never fails.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_tool_publish::PublishArgs,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Exit(ci_tool_publish::run(
        &a,
        &ci_tool_publish::Curl,
        &|k| std::env::var(k).ok(),
        io.out,
        io.err,
    ))
}
