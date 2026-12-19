use crate::ci_run;
use crate::cmd::{Flow, Io};
use std::io::Write;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 180;

/// The gate executor (ADR 0038 §1): the commands of one phase of a project's `paddock.ci.json`, one per line, a `cd` holds for the
/// lines after it, each logged with its duration and exit; the port of conformance/ci/run-commands.sh for every project (an app
/// under apps/, or crates, ui, conformance, tools, icons, eslint). `--list` prints the lines and runs nothing.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_run::RunArgs,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let mut a = args.inner;
    // The nightly tier (user decision 797): a landing's conformance run leaves out the scanning checks no changed file can trigger.
    if a.project == "conformance" && !a.list {
        let root = a
            .root
            .clone()
            .or_else(|| std::env::current_dir().ok().and_then(|d| ci_run::find_root(&d)));
        if let Some(root) = root {
            let env: std::collections::HashMap<String, String> = crate::process_env::vars().collect();
            let out = &mut *io.out;
            a.skip_checks = crate::nightly_tier::conformance_skip_ids(&root, &|k: &str| env.get(k).cloned(), &mut |l: &str| {
                let _ = writeln!(out, "{l}");
            });
        }
    }
    Flow::Exit(ci_run::run(&a, io.out, io.err))
}
