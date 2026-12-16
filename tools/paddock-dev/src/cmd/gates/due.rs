use crate::cmd::{Flow, Io};
use crate::gates;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 70;


/// The register entries whose review_by is within --days of today or has passed (id, owner, review_by, days left, whether the next
/// move needs `approved: user`; use --json). Exit 0 when there are none, 5 when some are listed. The land-train skill runs it first.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The repository root.
    #[arg(long)]
    root: Option<PathBuf>,
    /// The window: entries due within this many days of today (or already past) are listed.
    #[arg(long, default_value_t = 7)]
    days: i64,
    /// The revision the register history is read against.
    #[arg(long, default_value = "origin/main")]
    base: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    Flow::Report(gates::command::due(
        a.root.as_deref(),
        &a.base,
        a.days,
        gates::register::Date::today(),
    ))
}
