use crate::cmd::{Flow, Io};
use crate::secrets::Files;
use paddock_cli::Exit;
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
    /// Every file of the range's last commit too; without a range, of the commit that is checked out. What is not committed is not searched.
    #[arg(long, conflicts_with = "changed_files")]
    tree: bool,
    /// The files that the range changed, each whole, as its last commit holds them: two commits can each add one half of a secret.
    #[arg(long, requires = "range")]
    changed_files: bool,
    /// First show, on a planted value, that the search can find one.
    #[arg(long)]
    control: bool,
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let files = match (args.tree, args.changed_files) {
        (true, _) => Files::All,
        (false, true) => Files::Changed,
        (false, false) => Files::No,
    };
    let done = crate::secrets::command(args.root, files, args.range.as_deref(), args.control);
    // CI shows a line as an annotation only when `::error::` begins it.
    if let Err(e) = &done
        && e.exit == Exit::NotMeasured
    {
        paddock_cli::note(io.err, &format!("::error::{}", e.message));
    }
    Flow::Report(done)
}
