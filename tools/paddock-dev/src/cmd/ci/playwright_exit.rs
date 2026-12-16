use crate::ci_playwright_exit;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 120;


/// What a report-only `playwright test` step ended with, as an exit code (rule 113, user decision 288): the step runs
/// Playwright with the json reporter and hands its exit code and report here; a failed test of the finding project is a warning and exit 0,
/// no test run is exit 6, and a broken harness (another project failed, a global error, no report) is exit 7.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_playwright_exit::PlaywrightExitArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_playwright_exit::command(&a))
}
