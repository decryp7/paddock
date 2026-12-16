use crate::cmd::{Flow, Io};
use crate::lessons_driver;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 70;


/// Git's merge driver of docs/lessons.md (`merge=lessons`, set by `./dev hooks install`): `./dev merge lessons-driver %O %A %B`.
/// Git's union merge of two appended sections, then the blank line it drops before a `## ` heading put back. The result is
/// written to the second file (ours).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The merge base (%O).
    base: PathBuf,
    /// Our version (%A); receives the result.
    ours: PathBuf,
    /// Their version (%B).
    theirs: PathBuf,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let Args { base, ours, theirs } = args;
    Flow::Report(lessons_driver::command(&base, &ours, &theirs))
}
