use crate::cmd::{Flow, Io};
use crate::generators;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;


/// Run the checks of the generators a change touches (docs/generators.toml: the lockfiles, catalogues, notices, workspace
/// hack, baselines and bindings that are derived from other files). Each command and its duration is logged; a stale file
/// is exit 5 with its regenerate command; a check that could not run (tool missing, file not on this tree) is exit 6, never a pass.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// Run every generator, not only those the change touches.
    #[arg(long)]
    all: bool,
    /// Run only these generator ids (comma-separated), whatever the change is.
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,
    /// The changed paths (comma-separated), instead of asking git.
    #[arg(long, value_delimiter = ',')]
    files: Vec<String>,
    /// The revision the change is measured against (its merge base with HEAD, working tree included).
    #[arg(long, default_value = "origin/main")]
    base: String,
    /// `train` for an integrator's run: its heavy builds go before normal waiters in `throttle` (`throttle run --high`).
    #[arg(long, value_enum, default_value_t = crate::priority::Priority::Normal)]
    priority: crate::priority::Priority,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    Flow::Report(generators::command(&generators::CheckArgs {
        root: a.root,
        all: a.all,
        only: a.only,
        files: a.files,
        base: a.base,
        priority: a.priority,
    }))
}
