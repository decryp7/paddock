use crate::cmd::{Flow, Io};
use crate::{merge_check, pre_push};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;

/// Every pushed branch that is neither in the base nor in an open train: head, last commit date, owner (the worktree's lock note)
/// and whether the head has a green pre-push pass record (or, with `--trials`, a green trial). Reads the remote-tracking refs with one
/// `git for-each-ref` (plus one per open train); never fetches (run `git fetch origin` first). `merge ready-check` prints the
/// finished ones as candidates and the stale ones with a keep-or-drop line at the train's cut-off.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// What "in main" means.
    #[arg(long, default_value = "origin/main")]
    base: String,
    /// Also ask for a green trial of each branch without a pass record (one request per branch; needs the CI server).
    #[arg(long)]
    trials: bool,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    Flow::Report(merge_check::branches_open::command(
        a.root.as_deref(),
        &a.base,
        a.trials,
        pre_push::open_records::pass_record,
    ))
}
