use crate::cmd::{Flow, Io};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 152;

/// The cargo build flags of every nextest run of a Cargo workspace's tests (its contract's `nextestArgs`, for example `--all-features`
/// in `crates`), on one line for a workflow to splice: CI's test legs and `run-test.yml` take them from here, so a test builds one way
/// everywhere (ER-62, ER-22; `ci_run::contract::nextest_args`). An empty line when no contract names the workspace. Exit 1 with an
/// `::error::` when the contract cannot be read or holds a value that is not one flag word.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The Cargo workspace folder, relative to the repository root (crates, tools/paddock-dev, apps/<app>).
    #[arg(long)]
    workspace: String,
    /// Also print the contract's `nextestConfig` as `--config-file <path>`, relative to the workspace folder (for a caller the plan
    /// does not give it to: `run-test.yml`).
    #[arg(long)]
    with_config: bool,
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let root = match crate::repo_root::repo_root(args.root.as_deref()) {
        Ok(r) => r,
        Err(e) => return Flow::Report(Err(e)),
    };
    match crate::ci_run::contract::nextest_args(&root, &args.workspace, args.with_config) {
        Ok(flags) => {
            let _ = writeln!(io.out, "{}", flags.join(" "));
            let _ = writeln!(
                io.err,
                "nextest-args: {}: {}",
                args.workspace,
                if flags.is_empty() {
                    "no build flags".to_string()
                } else {
                    flags.join(" ")
                }
            );
            Flow::Exit(0)
        }
        Err(why) => {
            let _ = writeln!(
                io.err,
                "::error::ci nextest-args: {why}. Next step: fix the workspace's paddock.ci.json (`nextestArgs`, `nextestConfig`) or the --workspace value."
            );
            Flow::Exit(1)
        }
    }
}
