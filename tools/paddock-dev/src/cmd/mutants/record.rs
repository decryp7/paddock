use crate::cmd::{Flow, Io};
use crate::mutants_gate;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 40;


/// The record job of mutants.yml: per planned shard, whether it measured all of its slice, part or nothing (read from each shard job's
/// result line through the Actions API; token PLAN_TOKEN or GITEA_TOKEN). Exit 0 whatever it finds (report-only).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The run whose shard jobs are read (default: GITHUB_RUN_ID).
    #[arg(long)]
    run: Option<u64>,
    /// The base of the run's diff.
    #[arg(long)]
    base: String,
    /// The run's head commit.
    #[arg(long)]
    head: String,
    /// The plan's mutant count.
    #[arg(long)]
    count: usize,
    /// The mutants the plan chose (at most `mutants_gate::MAX_PER_LANDING`).
    #[arg(long)]
    selected: usize,
    /// The plan's slice count (`n` of every `k/n`).
    #[arg(long)]
    slices: usize,
    /// The plan's shards, its JSON list of `k/n` (the matrix of mutants.yml).
    #[arg(long)]
    shards: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    Flow::Report(mutants_gate::record::command_record(
        a.run, &a.base, &a.head, a.count, a.selected, a.slices, &a.shards,
    ))
}
