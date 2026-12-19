use crate::check;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 130;

/// The conformance checks on the Rust host, with the command line, output and exit codes of `paddock-conformance`
/// (`--app`, `--root`, `--only`, `--strict`, `--json`, `--out`, `--summary`, `list`, `commands`). It runs the checks ported so far;
/// `node conformance/bin/paddock-conformance.mjs` keeps the rest.
#[derive(clap::Args)]
#[command(disable_help_flag = true)]
pub(crate) struct Args {
    /// The arguments of `paddock-conformance`.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let Args { args } = args;
    Flow::Exit(check::conformance::run(
        &args,
        io.out,
        io.err,
        &|k| std::env::var(k).ok(),
        crate::ci_runs::role::on_main_env(),
    ))
}
