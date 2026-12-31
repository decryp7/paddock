use crate::cmd::{Flow, Io};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 30;

/// Looks at the signed packages of a release before it is published: each one is there, whole and signed with the key in PADDOCK_UPDATE_PUBKEY
/// under its own name and version, and nothing else lies beside them. Then it writes the text of the release's page (`notes.md`, the
/// version's part of the changelog and how the app is opened the first time) and `latest.json`, which every installed copy reads. It publishes nothing.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The version, for example 1.2.0.
    #[arg(long)]
    version: String,
    /// The app's CHANGELOG.md.
    #[arg(long)]
    changelog: PathBuf,
    /// The folder with the packages of every system and their signatures.
    #[arg(long)]
    packages: PathBuf,
    /// Where the packages will lie, https and without a stroke at its end.
    #[arg(long)]
    address: String,
    /// The folder of the app's `bundle.toml`, for example kit/sample.
    app: PathBuf,
    /// A new folder, where the two texts go.
    out: PathBuf,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let what = crate::bundle::Finished {
        app: &args.app,
        version: &args.version,
        changelog: &args.changelog,
        packages: &args.packages,
        address: &args.address,
    };
    Flow::Exit(crate::bundle::finish(&what, &args.out, io.err))
}
