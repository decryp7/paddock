use crate::cmd::{Flow, Io};
use crate::merge_check;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 60;

/// Report-only (ER-41): warn when a merge in a pushed range brings in the revert of a merge its own branch held (a branch merged
/// two fixes, then merged main, which had reverted them: the merge took the work out). One `::warning::` per lost merge, exit 0;
/// `merge check --range` (the `merge-check` row of `check --pre-push`) runs it over the pushed ranges too.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// A range `<base>..<tip>` whose merges are read (repeatable).
    #[arg(long, required = true, value_name = "BASE..TIP")]
    range: Vec<String>,
    /// The worktree (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    Flow::Report(merge_check::merged_intake::command(a.root.as_deref(), &a.range))
}
