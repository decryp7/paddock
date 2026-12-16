use crate::ci_runs;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 470;


/// Rule 54 in one command (user decision 271): the apps the train reaches (the planner), a throwaway ref of the train tip with those
/// apps active, each `<app>-release.yml` dispatched on it one at a time (gates on, Pitcrew last), the run ids held, one rerun of an
/// infra fault, and one line per app: green, red, accepted (docs/ci-rule54.toml) or not measured. `--dry-run` prints the plan only.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_runs::rule54::Rule54Args,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_runs::rule54::command(&a))
}
