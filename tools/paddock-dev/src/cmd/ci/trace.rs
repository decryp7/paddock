use crate::ci_runs;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 335;

/// Fetches the Playwright trace and error context of a test's failed tries from a run's results artifacts (`<app>-<leg>-results-<n>`, the
/// ui job's `e2e-webkit-results`) into `--out`, with the `npx playwright show-trace` line for each (user decision 389). Read-only; the token is
/// never printed. Exit 0 files written, 6 not measured (no trace artifact, none holds the test, the server unreadable).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_runs::TraceArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_runs::trace_cmd(&a))
}
