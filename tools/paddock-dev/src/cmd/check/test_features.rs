use crate::cmd::{Flow, Io};
use crate::test_features;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 60;

/// C170 (rule 99): no released binary (each app's Tauri package and every `bundle.externalBin`, paddock-setup and `./dev`) is built
/// with a test feature (`testing`, `test-support`, ...): `cargo tree -e normal` per binary. Report-only until its first green
/// run (ER-41); a probe that cannot see is "check broken" (exit 7).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// Only this app's binaries (default: every app, paddock-setup and `./dev`).
    #[arg(long)]
    app: Option<String>,
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let Args { app, root } = args;
    Flow::Report(test_features::command(root, app))
}
