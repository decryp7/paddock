use crate::ci_runs;
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 70;

/// The job's own result record (user decision 172, 2026-11-29): `write` puts the record of the job that is ending in a file and names its artifact,
/// which the `job-record` action uploads as the last step of every graded job; the verdict, landing and trial readers read it back when the
/// server marks a job failed but its log is missing or shows every step passed.
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: ci_runs::job_record::JobRecordArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let a = args.inner;
    Flow::Report(match a.command {
        ci_runs::job_record::JobRecordCommand::Write(w) => ci_runs::job_record::write(&w),
        ci_runs::job_record::JobRecordCommand::Steps(s) => Ok(ci_runs::job_record::steps(&s)),
    })
}
