use crate::check_ids;
use crate::cmd::{Flow, Io};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 30;


/// The next free conformance check id, read from the working tree, every local branch, every branch of origin as the
/// remote has it now (git ls-remote) and conformance/reserved/ (ER-21: two branches took the same id five times). `--reserve <branch>` takes the id on origin at once (a push of refs/paddock/check-ids/C<n>, which only one agent can create) and writes the reservation file.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// Reserve on origin (refs/paddock/check-ids/C<n>), then create conformance/reserved/C<n>-<branch-slug> (commit it: the record).
    #[arg(long)]
    reserve: Option<String>,
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let Args { reserve, root } = args;
    Flow::Report(check_ids::command(root, reserve))
}
