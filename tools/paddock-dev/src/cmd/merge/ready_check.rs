use crate::cmd::{Flow, Io};
use crate::merge_check;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 30;


/// Finds queued train branches that went stale against main, before a train tries to join them (user decision 259): for each
/// branch, in a scratch worktree of the base (`--base`, default origin/main; made and removed through the worktree tool), a test
/// merge (`git merge --no-commit`) and, when it is clean, the fast static rows `sync-member` runs on the merged tree (fmt,
/// conformance, gates-register, clippy, goldens, overlap-tests; in the normal lane of the queue). One line per branch: `ok`,
/// `conflict: <paths>`, `red: <row>: <first error>` or `not measured: <why>`; `--json` gives the same as one object. It pushes nothing and writes
/// no ref (run `git fetch origin` first). Exit 5 when a branch conflicts or is red, 6 when one could not be measured.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The queued branches (a local branch, else the remote's copy, as `merge member` finds it).
    branches: Vec<String>,
    /// A file with one branch per line (the first word of each; blank lines and `#` lines skipped): `members.txt` of an integration
    /// folder works as it is.
    #[arg(long, value_name = "FILE")]
    list: Option<PathBuf>,
    /// What the branches are merged into.
    #[arg(long, default_value = "origin/main")]
    base: String,
    /// Who the rows are for: `train` when an integrator runs it (the rows go before normal waiters in the queue; decision 386).
    #[arg(long, value_enum, default_value_t = crate::priority::Priority::Normal)]
    priority: crate::priority::Priority,
    /// The longest a lane is waited for when every one is held by another run (decision 386); the wait always ends.
    #[arg(long, default_value = "1h", value_name = "DURATION")]
    max: String,
    /// The longest the dispatch of a branch's apps-on trial waits for a busy runner (decision 387).
    #[arg(long, default_value = "30m", value_name = "DURATION")]
    trial_max: String,
    /// The repository (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    Flow::Report(merge_check::ready_check::command(
        a.root.as_deref(),
        &merge_check::ready_check::Options {
            branches: &a.branches,
            list: a.list.as_deref(),
            base: &a.base,
            priority: a.priority,
            max: &a.max,
            trial_max: &a.trial_max,
            records: crate::pre_push::open_records::pass_record,
        },
    ))
}
