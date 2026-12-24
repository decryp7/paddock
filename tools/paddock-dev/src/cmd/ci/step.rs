use crate::ci_runs::step;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 185;

/// Runs one command of a CI step (`ci step --name "..." --kind compile -- cargo build`) with its own exit code and output. With
/// DEVKIT_RECORD=1 the launcher also writes down what the step and the programs below it used (docs/runs.toml); without it this
/// only starts the command.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: step::StepArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Exit(step::run(&args.inner))
}
