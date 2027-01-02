use crate::ci_runs::first_red::{Teller, trial_touched};
use crate::ci_runs::{last_line, root_here, token};
use crate::cmd::{Flow, Io};
use crate::wait;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 30;

/// Wait, with a limit, for a command of `./dev run`, a process, a line in a file or a CI run. Use it instead of `pgrep -f` loops.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: wait::WaitArgs,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    // conformance: dropped-error — a folder that can't be read holds no commit, and then the reach of a flaky test is "not known"
    let root = std::env::current_dir().unwrap_or_default();
    let report = wait::command(&a, &mut Teller::new(&|client, run| trial_touched(&root, client, run)));
    // conformance: dropped-error — without the token the wait itself has just ended with this error
    if let (Some(run), Ok(token)) = (a.ci_run, token()) {
        let root = root_here();
        let git = root.as_deref().map(crate::git::Git::new);
        let line = last_line::of_run(&mut wait::CurlHttp, (&a.server, &a.repo, &token), git.as_ref(), run);
        paddock_cli::note(io.err, &format!("wait: {line}"));
    }
    Flow::Report(report)
}
