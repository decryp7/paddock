use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 270;


/// Make a new or moved development PC ready by configuration alone (ER-62): the site settings from Gitea's repository variables, the
/// S3 keys, the worktree root, the git hooks, then a checklist of the S3 probe, the disk, the load. `--check` only verifies.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: crate::setup::SetupArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(crate::setup::command(&a))
}
