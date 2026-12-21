use crate::ci_runs::stress_load::{self, MAX_COPIES, Plan};
use crate::cmd::{Flow, Io};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 262;

/// The test step of `run-test.yml`: the stress selection run beside the rest of the workspace's suite (decisions 848 and 851), so a test
/// that fails only under a busy runner fails here too. Builds once, starts `--load` copies of the rest of the suite (every test but the
/// selection, pass after pass), runs `cargo nextest run --stress-count N -E <filter>` with nextest's own output on this output, then
/// ends the load and says what it was (the host's CPU busy share, the passes, any test that failed in the load). Exit: the stress run's
/// own; 6 when the load was asked and was not running (never a green stress without it, ER-33); the build's when it failed.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The Cargo workspace folder, relative to the repository root (crates, tools/paddock-dev, apps/<app>).
    #[arg(long)]
    workspace: String,
    /// The nextest filterset of the stress selection.
    #[arg(long)]
    filter: String,
    /// How many times the selection runs (nextest's `--stress-count`), 1 to 1000.
    #[arg(long)]
    stress: u32,
    /// How many copies of the rest of the suite run beside it, 0 to 2 (0: the selection alone, as before decision 851).
    #[arg(long, default_value_t = crate::ci_runs::run_test::DEFAULT_LOAD)]
    load: u8,
    /// A folder for the load's logs (they are uploaded with the run's results).
    #[arg(long)]
    output: PathBuf,
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    if args.load > MAX_COPIES || args.stress == 0 || args.stress > crate::ci_runs::run_test::MAX_STRESS {
        let _ = writeln!(
            io.err,
            "::error::ci stress-load: --load is 0 to {MAX_COPIES} and --stress is 1 to {}. Next: pass values in range",
            crate::ci_runs::run_test::MAX_STRESS
        );
        return Flow::Exit(1);
    }
    let root = match crate::repo_root::repo_root(args.root.as_deref()) {
        Ok(r) => r,
        Err(e) => return Flow::Report(Err(e)),
    };
    let flags = match stress_load::flags(&root, &args.workspace) {
        Ok(f) => f,
        Err(why) => {
            let _ = writeln!(io.err, "::error::ci stress-load: {why}. Next: fix the workspace's paddock.ci.json");
            return Flow::Exit(1);
        }
    };
    let plan = Plan {
        program: PathBuf::from("cargo"),
        dir: root.join(&args.workspace),
        flags,
        filter: args.filter,
        stress: args.stress,
        copies: args.load,
        out: stress_load::out_dir(&args.output),
    };
    let outcome = stress_load::run(&plan, &mut *io.out);
    Flow::Exit(outcome.code)
}
