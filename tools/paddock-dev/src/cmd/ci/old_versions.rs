use crate::ci_old_versions;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 155;

/// After a `filter: blob:none` checkout: fetches the older file versions a job reads (the branch's commits on both sides, what the
/// base had where HEAD differs, every version of docs/gates.toml along the base) in one request, and fails with one `::error::` line
/// when one is still missing. The login is `GITEA_TOKEN`, read from the environment only.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_old_versions::OldVersionsArgs,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    Flow::Exit(ci_old_versions::run(
        &args.inner,
        &crate::check::undone::older_versions,
        io.out,
        io.err,
    ))
}
