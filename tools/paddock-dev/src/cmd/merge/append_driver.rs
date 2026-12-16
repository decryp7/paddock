use crate::append_driver;
use crate::cmd::{Flow, Io};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 80;


/// Git's strict merge driver of CHANGELOG.md (`merge=append`, set by `./dev hooks install`): `./dev merge append-driver %O %A %B %P`.
/// Keeps ours then theirs where both sides only added lines at one place; every other overlap stays a conflict. The result is
/// written to the second file (ours); exit 1 when a conflict is left. A path with no rule in `append_driver::RULES` is refused.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The merge base (%O).
    base: PathBuf,
    /// Our version (%A); receives the result.
    ours: PathBuf,
    /// Their version (%B).
    theirs: PathBuf,
    /// The repository path of the file (%P).
    path: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let Args { base, ours, theirs, path } = args;
    Flow::Report(append_driver::command(&base, &ours, &theirs, &path))
}
