use crate::ci_setup_windows_tests;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 100;


/// The machine side of paddock-setup's Windows tests (user decisions 301 and 308): `prepare` checks that this is an elevated Windows job of Gitea Actions
/// (otherwise not measured, exit 6), sweeps what an earlier run left, builds and signs the inputs and writes the variables to `$GITHUB_ENV`;
/// `clean` removes everything the tests make (the `PaddockSetupTest-*` folders under Program Files, the Run values and the Uninstall key of those names).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_setup_windows_tests::SetupWindowsTestsArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(ci_setup_windows_tests::command(&a))
}
