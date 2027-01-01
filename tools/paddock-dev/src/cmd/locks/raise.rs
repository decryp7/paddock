use crate::cmd::{Flow, Io};
use crate::locks::{self, raise};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 15;

/// Give one package a newer version in every Cargo.lock that has it, and change nothing else. `cargo update -p` also lets other packages go back
/// to older versions of what they use, and doesn't say so; here such a file stays as it was, and the command names the change.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The package, such as `ring`; `zbus@5.19.2` where a file has two versions of it.
    #[arg(value_parser = raise::Wanted::read)]
    package: raise::Wanted,
    /// The new version, such as 5.19.3.
    #[arg(long, value_parser = raise::version_of)]
    to: String,
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(raise::command(&locks::Real, args.root, &args.package, &args.to))
}
