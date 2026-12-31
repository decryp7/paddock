use crate::cmd::{Flow, Io};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;

/// Builds an app, makes its packages for this system and compares each with `bundle.toml`. Nothing is installed or signed with the key for updates.
/// Exit 0: every package is there and right. 1: one is not. 6: a package was not made because its tool is missing (`bundle tools`).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// For everybody, not to try: with the public key for updates (PADDOCK_UPDATE_PUBKEY), and on a Mac sealed with our identity
    /// (`tools/mac-ci-signing.sh unlock`). Without it the packages say `.dev` in their names and can't update themselves.
    #[arg(long)]
    release: bool,
    /// The folder of the app's `bundle.toml`, for example kit/sample.
    app: PathBuf,
    /// A new folder, where the packages go.
    out: PathBuf,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    Flow::Exit(crate::bundle::make(&args.app, &args.out, args.release, io.err))
}
