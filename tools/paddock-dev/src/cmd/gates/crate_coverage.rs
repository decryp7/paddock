use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 50;


/// The workspace members no gated clippy or nextest command with `--all-features` covers (ADR 0123 section 6; C37's member-tested half; use --json).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: super::RootArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(crate::packages::coverage_command(a.root.as_deref()))
}
