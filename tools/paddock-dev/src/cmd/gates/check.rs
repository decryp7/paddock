use crate::cmd::{Flow, Io};
use crate::gates;
use paddock_cli::CliError;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;

/// C100: every check the repository defines is gated by a reachable CI line, or registered with a reason.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// A release tag about to be made (debrief-v1.3.0): refused while a ratchet's target release is not met.
    #[arg(long)]
    release_tag: Option<String>,
    /// Print every finding but exit 0 (the rollback of ADR 0060: the model counts a --warn line as report-only).
    #[arg(long)]
    warn: bool,
    /// The revision the register may only shrink against.
    #[arg(long, default_value = "origin/main")]
    base: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args;
    let stage = match crate::check::growth_approval::stage_from_env(&|k| std::env::var(k).ok()) {
        Ok(stage) => stage,
        Err(e) => return Flow::Report(Err(CliError::usage(e))),
    };
    Flow::Report(gates::command::check(
        &gates::command::CheckArgs {
            root: a.root,
            release_tag: a.release_tag,
            warn: a.warn,
            base: a.base,
            stage,
        },
        crate::cli::dev_command_paths(),
        crate::probe::coverage(),
    ))
}
