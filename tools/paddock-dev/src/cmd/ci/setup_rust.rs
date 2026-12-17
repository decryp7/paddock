use crate::ci_setup_rust;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 30;

/// The compile cache (sccache: installed, configured, a fresh server) and the Tauri Linux libraries of a CI job: the port of
/// the setup-rust action's shell steps. The action keeps the host-load line and the toolchain install in YAML (./dev needs
/// rustc first). Messages and `::warning::` lines on standard output, one `::error::` line on failure.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_setup_rust::SetupRustArgs,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Exit(ci_setup_rust::run(&a, io.out, io.err))
}
