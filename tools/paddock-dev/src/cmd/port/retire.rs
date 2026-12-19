use crate::cmd::{Flow, Io};
use crate::port_retire;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 30;

/// Everything a port leaves behind, in one pass through each register's own reader (decisions 379, 399): drops the entries of
/// the retired files from tooling-files.json, the conformance/c*-allow.json lists and checkout-profiles `mention` lines, lists
/// every other register, contract, golden and doc that names them, and adds the golden `mention`; `--drop-claim` also drops the claim.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// Old files or check ids (`C06`: its module and test).
    #[arg(required = true)]
    what: Vec<String>,
    /// A golden the port wrote (repository-relative); adds the checkout-profiles `mention` it needs.
    #[arg(long = "golden")]
    golden: Vec<String>,
    /// Only list what would change.
    #[arg(long)]
    list: bool,
    /// Drop the claim on origin (the integrator, once the port landed); until then the push row `port guard` needs it.
    #[arg(long)]
    drop_claim: bool,
    /// The repository root (default: the folder containing .git).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let Args {
        what,
        golden,
        list,
        drop_claim,
        root,
    } = args;
    Flow::Report(port_retire::command(&what, &golden, list, drop_claim, root))
}
