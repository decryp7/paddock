use crate::cmd::{Flow, Io};
use crate::disk;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 200;

/// Disk watch and clean-up: free-space check, usage report, scan, owner records, clean.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    command: disk::DiskCommand,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let command = args.command;
    match command {
        // CI annotations (`::warning::`, `::error::`) on standard error and the exit code: like `ci isolation`, no report.
        disk::DiskCommand::Check(a) => Flow::Exit(disk::check::run(&a, &|k| std::env::var(k).ok(), io.out, io.err)),
        other => {
            let reader = !io.json && std::io::IsTerminal::is_terminal(&std::io::stdout());
            Flow::Report(disk::command(other, reader))
        }
    }
}
