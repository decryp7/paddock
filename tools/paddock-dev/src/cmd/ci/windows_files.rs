use crate::ci_windows_files;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 175;

/// Microsoft's SDK and C library for the checks of our Windows code on CI's Linux machine (roadmap 2062). Gives each folder a link to the
/// files, which all jobs of the machine share, and fetches them when no job did it before. The later steps of the job get the versions.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_windows_files::FilesArgs,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    Flow::Exit(ci_windows_files::run(&args.inner, io.err))
}
