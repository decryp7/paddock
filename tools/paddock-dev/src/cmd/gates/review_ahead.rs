use crate::cmd::{Flow, Io};
use crate::gates;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 75;

/// The register entries whose review_by is within a week (user decisions 298 and 406); `--file` adds those not filed yet to
/// docs/lessons.md, once per entry and date: a land-train step after the landing. Without `--file` it writes nothing.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The repository root (default: the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// File the entries not filed yet in docs/lessons.md.
    #[arg(long)]
    file: bool,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    Flow::Report(
        crate::repo_root::repo_root(a.root.as_deref())
            .and_then(|root| gates::review_ahead::command(&root, a.file, gates::register::Date::today())),
    )
}
