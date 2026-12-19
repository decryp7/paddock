use crate::ci_runs::run_test::browser;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 476;

/// The job's half of `ci run-test --app`: one browser test of an app N times, with the app's own end-to-end commands from its
/// `paddock.ci.json`, no retry and one worker. `run-test.yml` runs it. Every input is checked again and reaches the commands only as a
/// variable. Exit 0 only when every asked repeat ran and passed.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: browser::BrowserRepeatArgs,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    Flow::Exit(browser::run(&args.inner, io.out))
}
