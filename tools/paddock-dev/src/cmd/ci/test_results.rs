use crate::ci_runs;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 80;

/// The test results of the job that is ending (user decision 398): `write` turns the native reports of nextest, Playwright and vitest into the one versioned JSON Lines file `results.jsonl` the readers read; the `job-record` action runs it and uploads the file. `keep` keeps a nextest run's report before the next run of the profile writes over it.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_runs::results_adapt::TestResultsArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(match a.command {
        ci_runs::results_adapt::TestResultsCommand::Write(w) => ci_runs::results_adapt::write(&w),
        ci_runs::results_adapt::TestResultsCommand::Keep(k) => ci_runs::results_adapt::keep(&k),
        ci_runs::results_adapt::TestResultsCommand::Collect(c) => ci_runs::results_adapt::collect(&c),
    })
}
