use crate::cmd::{Flow, Io};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 70;

/// Asks this machine whether a job may start: each need the job declares (`--needs`, ids of docs/prerequisites.toml with `scope = "start"`)
/// is looked at once; one line per need and, on a failure, one `::error::infra: start check failed` line with the cause and the next step.
/// Exit 0 when every need is ok, 1 when one failed, 6 when one could not be measured (never a pass). The same command in CI and locally.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The needs to check, comma-separated or repeated.
    #[arg(long, value_delimiter = ',', required = true)]
    needs: Vec<String>,
    /// The checkout whose register is read (default: the top of the git checkout of the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let root = match crate::repo_root::repo_root(args.root.as_deref()) {
        Ok(r) => r,
        Err(e) => {
            let _ = writeln!(io.err, "::error::start-check: {}", e.message);
            return Flow::Exit(1);
        }
    };
    // The findings go to the job record's folder, which the `job-record` action writes its record into (job_record::RECORD_FOLDER).
    let findings = std::env::var_os("RUNNER_TEMP").map(|t| {
        PathBuf::from(t)
            .join(crate::ci_runs::job_record::RECORD_FOLDER)
            .join(crate::start_check::FINDINGS_FILE)
    });
    let code = crate::start_check::command(
        &root,
        &args.needs,
        &crate::start_check::world::Real::from_process(),
        io.json,
        findings.as_deref(),
        io.out,
        io.err,
    );
    Flow::Exit(code)
}
