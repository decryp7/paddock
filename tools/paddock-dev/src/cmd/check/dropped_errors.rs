use crate::check::c202::types;
use crate::ci_runs::role;
use crate::cmd::{Flow, Io};
use crate::run_step::after_room;
use paddock_cli::Exit;
use std::path::PathBuf;
use std::process::Command;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 65;

/// C202 for the forms that need the types: Clippy finds `unwrap_or`, `unwrap_or_default`, `is_ok_and` and `map_or` on a `Result` in the shared
/// crates, with `--kit` in the kit or with `--tool` in this tool, and C202 judges each place. It reads what this system builds. Exit 5 with a finding; exit 6, "not measured", when
/// Clippy could not look.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// Read the developer tool (`tools/paddock-dev`) instead of the shared crates.
    #[arg(long)]
    tool: bool,
    /// Read the GPUI kit (`kit`) instead of the shared crates.
    #[arg(long, conflicts_with = "tool")]
    kit: bool,
    /// The build folder (default: `dropped-errors` in the folder that cargo has for that workspace, so that it can run beside another Clippy).
    /// After a Clippy it may be that one's folder: then the crates of others aren't built again.
    /// In a worktree: `"$(./dev worktree build-dir crates)/dropped-errors"`, with `--tool` `paddock-dev` for `crates`.
    #[arg(long)]
    target_dir: Option<PathBuf>,
    /// Read what Windows builds, from another system (needs `cargo xwin`).
    #[arg(long)]
    windows: bool,
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let Args {
        tool,
        kit,
        target_dir,
        windows,
        root,
    } = args;
    let area = match (tool, kit) {
        (true, _) => types::Area::Tool,
        (_, true) => types::Area::Kit,
        _ => types::Area::Crates,
    };
    // CI starts this look beside a whole Clippy (roadmap 1924), so what compiles waits for room first; not in a run that goes first.
    let first = role::of_env(&crate::process_env::var).goes_first();
    let start = |c: Command| types::start(if first { c } else { after_room(c) });
    let done = types::command(area, root, target_dir, windows, &start);
    // CI shows a line as an annotation only when `::error::` begins it.
    if let Err(e) = &done
        && e.exit == Exit::NotMeasured
    {
        paddock_cli::note(io.err, &format!("::error::{}", e.message));
    }
    Flow::Report(done)
}
