use crate::cmd::{Flow, Io};
use crate::scaffold;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;

/// A conformance check: reserves its id on origin (`check new-id --reserve`), writes `c<n>.rs` and `tests/it/check_c<n>.rs` stubs and the
/// report-only gates.toml entry, then regenerates the lists with `check lists`.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// What the check holds, one line (its title).
    title: String,
    /// The ER-21 class or reason, for the gates entry's `owner`.
    #[arg(long)]
    owner: String,
    /// The branch that adds the check (default: the current branch).
    #[arg(long)]
    branch: Option<String>,
    /// The repository root (default: the folder containing .git).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let Args {
        title,
        owner,
        branch,
        root,
    } = args;
    Flow::Report(scaffold::new_check(root, &title, &owner, branch))
}
