use crate::cmd::{Flow, Io};
use crate::scaffold;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 30;

/// A `PADDOCK_*` setting: its row and its constant in the sorted declaration table (C175).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// `PADDOCK_...`
    name: String,
    /// Text, Path, PathList, Number, Switch, Endpoint or Secret (as `Kind` spells it; `Sec` for a secret).
    #[arg(long, default_value = "Text")]
    kind: String,
    /// Machine, Handoff, Repository, TestOnly (`Sc` for a repository secret).
    #[arg(long, default_value = "Machine")]
    scope: String,
    /// The value when it is unset.
    #[arg(long)]
    default: Option<String>,
    /// One sentence: what it controls.
    #[arg(long)]
    what: String,
    /// The repository root (default: the folder containing .git).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let Args {
        name,
        kind,
        scope,
        default,
        what,
        root,
    } = args;
    Flow::Report(scaffold::new_setting(
        root,
        &scaffold::Setting {
            name: &name,
            kind: &kind,
            scope: &scope,
            default: default.as_deref(),
            what: &what,
        },
    ))
}
