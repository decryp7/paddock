use crate::cmd::{Flow, Io};
use crate::lists_driver;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 90;

/// Git's merge driver of the generated check lists (`merge=lists`, set by `./dev hooks install`): `./dev merge lists-driver %O %A %B %P`.
/// Merges `conformance/tooling-files.json` and `paddock.ci.json` by value, takes ours for a conflict hunk inside a generated text list
/// (`index.mjs`, the README's check tables) and leaves any other hunk a conflict; the result goes to the second file (ours), exit 1
/// when a conflict is left. A path with no rule in `lists_driver::RULES` is refused. `./dev check lists` writes what ours left stale.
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

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let Args { base, ours, theirs, path } = args;
    Flow::Report(lists_driver::command(&base, &ours, &theirs, &path).map(|mut report| {
        // `git merge-tree` prints the tree's name on the output that it hands to the driver: what the driver says goes beside it.
        let said = std::mem::take(&mut report.text);
        if !said.is_empty() {
            paddock_cli::note(io.err, &said);
        }
        report
    }))
}
