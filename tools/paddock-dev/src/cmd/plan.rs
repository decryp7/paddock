use crate::cmd::{Flow, Io};
use crate::plan_cmd;
use paddock_cli::CliError;
use paddock_cli::{Format, finish};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 230;


/// The CI planner: which projects a change reaches and the CI matrix (the port of the retired scripts/affected.mjs; the
/// arguments are its: <base> [<head>], --files a,b, --all, --ci [--app x], --explain, and --since-run <run>).
/// It prints no JSON object: `--json` is refused.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// The planner's own arguments, as the retired scripts/affected.mjs took them.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let a = args;
    if io.json {
        let e = CliError::usage("`dev plan` has no --json mode.")
            .with_hint("Its output is the planner's own: JSON for a plan, true or false, a range.");
        return Flow::Exit(finish(Format::Json, Err(e), io.out, io.err).code());
    }
    Flow::Report(plan_cmd::command(&a.args, a.root))
}
