use crate::cmd::{Flow, Io};
use crate::gates;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 60;


/// Refuse a release tag while the lint-adoption ratchets of its app are not empty (nothing else of C100 can refuse it).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The repository root.
    #[arg(long)]
    root: Option<PathBuf>,
    /// The release tag about to be made, `<app>-v<major>.<minor>.<patch>[-pre]`.
    #[arg(long)]
    release_tag: String,
    /// The revision the register may only shrink against.
    #[arg(long, default_value = "origin/main")]
    base: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    Flow::Report(gates::command::ratchet(a.root.as_deref(), &a.base, &a.release_tag))
}
