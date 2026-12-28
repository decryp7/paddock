use crate::ci_run;
use crate::ci_runs::step;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 180;

/// The gate executor (ADR 0038 §1): the commands of one phase of a project's `paddock.ci.json`, one per line, a `cd` holds for the
/// lines after it, each logged with its duration and exit; the port of conformance/ci/run-commands.sh for every project (an app
/// under apps/, or crates, ui, conformance, tools, icons, eslint). `--list` prints the lines and runs nothing.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_run::RunArgs,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Exit(ci_run::run(&a, &step::records, &step::asking, io.out, io.err))
}
