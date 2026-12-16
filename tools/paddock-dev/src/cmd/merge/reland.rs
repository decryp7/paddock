use crate::cmd::{Flow, Io};
use crate::merge_check;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 50;


/// Bring back a branch the train pulled (user decision 407): finds the live revert of the train's merge of `<branch>` on `--base` (the
/// reader `merge sync-member` uses), reverts it onto the base and merges the branch's old tip, so the branch holds the base, its work and
/// its old tip and a plain push is a fast-forward. Run it in the branch's worktree with the branch checked out. A conflict is undone and
/// named; nothing is pushed. "Nothing to re-land" when the base holds no live revert of the branch.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The branch the train pulled; it must be checked out in the worktree.
    branch: String,
    /// The target that holds the revert (default: origin/main).
    #[arg(long, default_value = "origin/main")]
    base: String,
    /// The branch's worktree (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    Flow::Report(merge_check::reland_branch::command(a.root.as_deref(), &a.branch, &a.base))
}
