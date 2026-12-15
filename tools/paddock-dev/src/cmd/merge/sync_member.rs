use crate::cmd::{Flow, Io};
use crate::merge_check;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;


/// Before merging the train into a member branch: list the commands that re-apply the member's own work the train reverted
/// (`git revert <sha>`, git's "revert a faulty merge"; run them after `git merge <train>`), and warn about reverts of other
/// branches' merges the member holds. Run it before the merge of the train: it changes nothing. Run it again after the merge and it
/// also runs the fast static rows on the sync tip (`check --pre-push --priority train --only <the sync rows of gate_rows.rs>
/// --base <train>`, in the train lane of the queue); a failing row is exit 5 (6 not measured) with the rows and the next step, unless `--no-static` says why not. Once
/// they pass it dispatches the member's own CI trial: it pushes the sync tip as the new ref `sync/<member>/<short sha>` (integrator role only) and runs `ci dispatch ci.yml
/// --trial sync/<member>/<short sha> --onto <train>` (the affected jobs of the member on the train), printing the run id, unless `--no-trial` says why not.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The train to merge in (for example `origin/train/2026-11-17-14`).
    train: String,
    /// The member's worktree (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// The member's branch name (default: the branch HEAD is on).
    #[arg(long)]
    member: Option<String>,
    /// Do not run the static rows on the sync tip; the reason is printed (like `merge check --old-base-anyway`).
    #[arg(long, value_name = "REASON")]
    no_static: Option<String>,
    /// Do not dispatch the member's own CI trial (the affected jobs of the member on the train, `ci dispatch --trial`); the reason is
    /// printed. After the static rows pass the trial is dispatched from the sync tip, pushed as `sync/<member>/<short sha>` (integrator role only); `merge check --gates` reads it.
    #[arg(long, value_name = "REASON")]
    no_trial: Option<String>,
    /// Do not require the member's rule 54 trial (decision 306: a member whose plan reaches a release app through a shared crate or an
    /// inactive app's build inputs needs a green `ci.yml` trial made with those apps switched on, which `sync-member` dispatches); the reason is printed.
    #[arg(long, value_name = "REASON")]
    no_rule54: Option<String>,
    /// The longest the trial's dispatch waits for a busy runner (default 30m).
    #[arg(long, value_name = "DURATION", default_value = merge_check::trial_dispatch::DEFAULT_MAX)]
    trial_max: String,
    /// A revert on the train of the member's own earlier merge that the sync tip re-applies (repeatable); the ones in the member's
    /// history that `git revert <revert>` already re-applied are found without it. The trial's merge carries a `Reverted:` line for each
    /// file the revert took out, so the trial's merge check accepts the re-add.
    #[arg(long, value_name = "REVERT")]
    reland: Vec<String>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    Flow::Report(merge_check::sync_member::command(
        a.root.as_deref(),
        &a.train,
        a.member.as_deref(),
        &merge_check::sync_member::Options {
            no_static: a.no_static.as_deref(),
            no_trial: a.no_trial.as_deref(),
            no_rule54: a.no_rule54.as_deref(),
            trial_max: &a.trial_max,
            relands: &a.reland,
        },
    ))
}
