use crate::cmd::{Flow, Io};
use crate::gates;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 30;

/// Every check with its gating (use --json).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The repository root.
    #[arg(long)]
    root: Option<PathBuf>,
    /// The revision the register is compared with.
    #[arg(long, default_value = "origin/main")]
    base: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    Flow::Report(gates::command::list(
        a.root.as_deref(),
        &a.base,
        crate::cli::dev_command_paths(),
        crate::probe::coverage(),
    ))
}
