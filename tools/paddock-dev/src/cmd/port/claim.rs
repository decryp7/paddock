use crate::cmd::{Flow, Io};
use crate::port;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;

/// Claim a check id (C06) or an old file for one builder: pushes refs/paddock/ports/<key>, which a second builder cannot create.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// A check id (`C06`) or the repository-relative path of the old file.
    what: String,
    /// Who holds the claim (default: the branch of the checkout; main holds none).
    #[arg(long)]
    owner: Option<String>,
    /// The repository root (default: the folder containing .git).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let Args { what, owner, root } = args;
    Flow::Report(port::claim_command(&what, owner, root))
}
