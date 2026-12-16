use crate::cmd::{Flow, Io};
use crate::rules_number;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;


/// Number the `NEW-<slug>` rules of docs/rules.md, rewrite every `rule NEW-<slug>` citation and each check's rule field, run
/// rustfmt on the Rust files it changed, then `check lists` and `gen check` (see `rules_number`).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The repository root (default: the current repository).
    #[arg(long)]
    root: Option<std::path::PathBuf>,
    /// Print the plan; write nothing.
    #[arg(long)]
    dry_run: bool,
    /// Skip `check lists` and `gen check` after the rewrite (the rewrite and rustfmt still run).
    #[arg(long)]
    no_follow_up: bool,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let Args {
        root,
        dry_run,
        no_follow_up,
    } = args;
    Flow::Report(rules_number::command(root, dry_run, !no_follow_up))
}
