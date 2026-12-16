use crate::cmd::{Flow, Io};
use crate::gates;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;


/// Print the CI model: every command CI can run, with its folder, levels and status (for debugging C100).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: super::RootArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(gates::command::model(a.root.as_deref()))
}
