use crate::check;
use crate::cmd::{Flow, Io};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;

/// The repository checks ported to Rust so far (C39, C53; RT-5): findings, expiring waivers from paddock.waivers.toml, a run
/// record per check (`not measured` is told from `clean`). The report JSON has the shape of paddock-conformance's, plus `runs`.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// Only these check ids, comma separated (for example C39,C53).
    #[arg(long, value_delimiter = ',')]
    only: Option<Vec<String>>,
    /// Only these repository-relative files, comma separated (the scope of a push gate).
    #[arg(long, value_delimiter = ',')]
    files: Option<Vec<String>>,
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// The app name in the report.
    #[arg(long, default_value = "paddock")]
    app: String,
    /// Also write the report JSON to this file.
    #[arg(long)]
    out: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let Args {
        only,
        files,
        root,
        app,
        out,
    } = args;
    Flow::Report(check::command(check::Args {
        only,
        files,
        root,
        app,
        out,
        main_run: crate::ci_runs::role::on_main_env(),
    }))
}
