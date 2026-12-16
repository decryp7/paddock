use crate::cmd::{Flow, Io};
use crate::merge_check;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 40;


/// Merge a member into the train in this worktree (run it in the train's worktree): `git merge --no-ff` with the fixed subject
/// `Merge <member> into <train>` and the trailers every reader reads first (`Paddock-Member`, `Paddock-Sync-Ref`, `Paddock-Sync-Sha`,
/// the `Reverted:` lines `merge check --write-reverted` would write, and `Paddock-Reland` for each `--reland`). A conflict stops it with
/// the merge in progress and the message prepared; it resolves nothing. After the merge it runs `merge check` on the new commit, then the join rows (conformance, decision 333) on it; a finding stops with the merge in place.
/// Take a train merge by this command, never by hand (user decision 100, 2026-11-27).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The member's branch, or its sync ref (`sync/<member>/<sha>`); the remote's `origin/` copy is used when there is no local one.
    member: String,
    /// The train's worktree (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// A revert on the train of the member's own earlier merge that the member re-applies (repeatable): named in a `Paddock-Reland`
    /// trailer, and its files get `Reverted:` lines so the merge check accepts the re-add.
    #[arg(long, value_name = "REVERT")]
    reland: Vec<String>,
    /// Emergency override of the old-base block, handed to the merge check (see `merge check --old-base-anyway`).
    #[arg(long, value_name = "REASON")]
    old_base_anyway: Option<String>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    Flow::Report(merge_check::member::command(
        a.root.as_deref(),
        &a.member,
        &merge_check::member::Options {
            relands: &a.reland,
            old_base_anyway: a.old_base_anyway.as_deref(),
        },
    ))
}
