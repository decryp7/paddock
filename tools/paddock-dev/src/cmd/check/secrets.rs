use crate::cmd::{Flow, Io};
use paddock_cli::Exit;
use std::io::Write as _;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 36;

/// Searches the tree and commits for secrets with the gitleaks version of CI's job: the search of a push and of that job. Exit 5:
/// something was found; 6: not measured (not that version here, which is never downloaded, or gitleaks did not read everything).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The commits, as `<base>..<tip>`.
    #[arg(long)]
    range: Option<String>,
    /// Every file in the folder, too, ignored build output included: for a clean checkout, as CI's job has one.
    #[arg(long)]
    tree: bool,
    /// First show, on a planted value, that the search can find one.
    #[arg(long)]
    control: bool,
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let done = crate::secrets::command(args.root, args.tree, args.range.as_deref(), args.control);
    // CI shows a line as an annotation only when `::error::` begins it.
    if let Err(e) = &done
        && e.exit == Exit::NotMeasured
    {
        let _ = writeln!(io.err, "::error::{}", e.message);
    }
    Flow::Report(done)
}
