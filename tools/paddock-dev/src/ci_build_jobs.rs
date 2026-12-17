//! `dev ci build-jobs`: the first step of every Rust job. It sets **no** job, thread or worker number (user decisions 605 to 607, 612,
//! 613, 652): `CARGO_BUILD_JOBS`, `NEXTEST_TEST_THREADS`, `RUST_TEST_THREADS` and the Vitest and Playwright worker variables are left
//! to each tool's own default, the operating system shares the machine, and the runner's own capacity is the only number of jobs.
//! A variable the caller (the runner's `runner.envs`, the workflow) set itself reaches every step as it is.
//!
//! What the step does is say what it saw, so the log shows what happened (ER-27): the 1- and 5-minute load at the start of the job. The
//! end of the job logs the same load and the job's memory (`ci sccache-stats`). The name stays because workflows that other branches
//! own call the action; the shell twin is `conformance/ci/build-jobs.sh`, held equal by `tests/it/build_jobs.rs`.
//!
//! ```text
//! dev ci build-jobs [<split>]
//! ```
//!
//! `<split>` is accepted and ignored (the action's input; `cargo mutants --jobs N` takes its own number from the workflow).

use clap::Args;
use std::io::Write;

/// `dev ci build-jobs`.
#[derive(Args, Debug)]
pub struct BuildJobsArgs {
    /// Accepted for the action's input; no share is computed from it.
    #[arg(default_value = "1", allow_hyphen_values = true)]
    pub split: String,
}

/// What the host looks like right now, for the log at the start and the end of a job (ER-27, ER-33): the 1- and 5-minute load and the
/// memory available, through throttle's one reader ([`paddock_throttle::gate::SysLoad`]), the same on every OS. A figure the OS does not
/// give (the load on Windows) says `not measured`. On Linux the memory is what the OS reports, which inside a container is the outer
/// machine's (a container sees its host's `/proc/meminfo`); the job's own peak is logged apart by `ci sccache-stats`.
pub fn host_reading() -> String {
    use paddock_throttle::gate::{LoadSource, SysLoad};
    let src = SysLoad::default();
    let load = src.load().map_or_else(
        || "load not measured: this host did not give a load average".to_string(),
        |l| format!("load {:.2} {:.2} (1 and 5 minutes)", l[0], l[1]),
    );
    let memory = src.available_memory_mb().map_or_else(
        || "memory available not measured: this host did not say".to_string(),
        |mb| {
            format!(
                "memory available {mb} MB{}",
                if cfg!(target_os = "linux") {
                    " (as the OS reports it: in a container, the outer machine's)"
                } else {
                    ""
                }
            )
        },
    );
    format!("{load}, {memory}")
}

/// The command: one line on standard error, nothing written to `$GITHUB_ENV` or standard output.
pub fn run(_args: &BuildJobsArgs, _out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let _ = writeln!(
        err,
        "build-jobs: host at the start of the job: {}. No job, thread or worker number is set: every tool uses its own default and the runner's capacity is the only limit.",
        host_reading()
    );
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_reading_names_load_and_memory_and_says_when_one_is_not_measured() {
        let r = host_reading();
        assert!(r.contains("load ") && r.contains("memory available "), "{r}");
    }

    #[test]
    fn it_writes_nothing_to_standard_output_and_one_line_to_standard_error() {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(&BuildJobsArgs { split: "7".into() }, &mut out, &mut err);
        assert_eq!(code, 0);
        assert!(out.is_empty());
        let text = String::from_utf8(err).unwrap();
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.contains("No job, thread or worker number is set"), "{text}");
    }
}
