//! `dev ci build-jobs`: the first step of every Rust job. It sets **no** job, thread or worker number (user decisions 605 to 607, 612,
//! 613, 652): `CARGO_BUILD_JOBS`, `NEXTEST_TEST_THREADS`, `RUST_TEST_THREADS` and the Vitest and Playwright worker variables are left
//! to each tool's own default, the operating system shares the machine, and the runner's own capacity is the only number of jobs.
//! A variable the caller (the runner's `runner.envs`, the workflow) set itself reaches every step as it is.
//!
//! What the step does is say what it saw, so the log shows what happened (ER-27): the 1- and 5-minute load at the start of the job. The
//! end of the job logs the same load and the job's memory (`ci sccache-stats`). The name stays because workflows that other branches
//! own call the action; its shell twin is deleted (670); `tests/it/build_jobs.rs` holds the rule.
//!
//! ```text
//! dev ci build-jobs [<split>]
//! ```
//!
//! `<split>` is accepted and ignored (the action's input; `cargo mutants --jobs N` takes its own number from the workflow).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use clap::Args;
use paddock_cli::note;
use paddock_env::{There, there};
use std::io::Write;

/// `dev ci build-jobs`.
#[derive(Args, Debug)]
pub struct BuildJobsArgs {
    /// Accepted for the action's input; no share is computed from it.
    #[arg(default_value = "1", allow_hyphen_values = true)]
    pub split: String,
}

/// What the host looks like right now, for the log at the start and the end of a job (ER-27, ER-33): the 1- and 5-minute load and the
/// memory available, through `run`'s one reader ([`paddock_run::machine::SysLoad`]), the same on every OS. A figure the OS does not
/// give (the load on Windows) says `not measured`. On Linux the memory is what the OS reports, which inside a container is the outer
/// machine's (a container sees its host's `/proc/meminfo`); the job's own peak is logged apart by `ci sccache-stats`.
pub fn host_reading() -> String {
    use paddock_run::machine::{LoadSource, SysLoad};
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

/// The job's start marker: `<runner temp>/.job-start`, the one path `ci test-results write --since-job-start` reads (a report not newer than
/// it belongs to an earlier job on a kept build folder). The runner's own temp folder exists on every OS and every job, unlike the job
/// temp folder that only `job-tmpdir` makes (run 10753: no marker in the Linux jobs and the Mac's, so every report was thrown away).
pub fn job_start_marker(runner_temp: &std::path::Path) -> std::path::PathBuf {
    runner_temp.join(".job-start")
}

/// The folder the job's Playwright reporter writes its `playwright-<pid>.json` into and `ci test-results write --runner-reports` reads:
/// `<runner temp>/test-results`. The runner's own temp folder exists in every job on every OS (the job temp folder only where `job-tmpdir`
/// made one, and on a Mac it is removed before the record is written). The reporter (`ui/projects/paddock-e2e/src/env.ts`) names it the
/// same way; a test ties the two.
pub fn test_results_folder(runner_temp: &std::path::Path) -> std::path::PathBuf {
    runner_temp.join("test-results")
}

/// Makes the job's start marker now, replacing an older one (a host's runner temp folder can outlive the job that made it). `None`: no runner
/// temp folder, nothing to mark.
pub fn mark_job_start(runner_temp: Option<&str>) -> std::io::Result<()> {
    let Some(temp) = runner_temp.filter(|t| !t.is_empty()) else {
        return Ok(());
    };
    let marker = job_start_marker(std::path::Path::new(temp));
    std::fs::create_dir_all(temp)?;
    // Removed first, so the file is new and gets the file system's own time, the clock every later report is stamped with: truncating an
    // old empty marker keeps its time on NTFS (run 10765, Windows), and setting the time from the program's clock puts the marker after a
    // report written a moment later on a coarse-clock file system (run 10775, Linux).
    if let There::NotKnown(e) = there(std::fs::remove_file(&marker)) {
        return Err(std::io::Error::new(e.kind(), format!("the marker of an earlier job stays: {e}")));
    }
    std::fs::File::create(marker).map(drop)
}

/// The command: one line on standard error, nothing written to `$GITHUB_ENV` or standard output.
pub fn run(_args: &BuildJobsArgs, _out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    // The first step every job passes, on every OS: it also makes the job's start marker.
    if let Err(e) = mark_job_start(crate::process_env::var("RUNNER_TEMP").as_deref()) {
        note(
            err,
            &format!(
                "::warning::build-jobs: the job start marker could not be made ({e}); the job's test results cannot be read from its reports"
            ),
        );
    }
    note(
        err,
        &format!(
            "build-jobs: host at the start of the job: {}. No job, thread or worker number is set: every tool uses its own default and the runner's capacity is the only limit.",
            host_reading()
        ),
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

    /// An old marker that stays has the time of an earlier job, so each report of that job would count for this one.
    #[test]
    fn a_marker_of_an_earlier_job_that_cannot_be_removed_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(job_start_marker(d.path())).unwrap();
        let why = mark_job_start(Some(d.path().to_str().unwrap())).unwrap_err().to_string();
        assert!(why.contains("the marker of an earlier job stays"), "{why}");
    }

    #[test]
    fn the_start_marker_is_made_fresh_at_the_one_path_and_an_older_one_is_replaced() {
        let d = tempfile::tempdir().unwrap();
        let marker = job_start_marker(d.path());
        assert_eq!(marker, d.path().join(".job-start"));
        std::fs::write(&marker, "").unwrap();
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
        std::fs::File::options()
            .write(true)
            .open(&marker)
            .unwrap()
            .set_modified(long_ago)
            .unwrap();
        mark_job_start(Some(d.path().to_str().unwrap())).unwrap();
        let made = std::fs::metadata(&marker).unwrap().modified().unwrap();
        assert!(
            made > long_ago + std::time::Duration::from_secs(3600),
            "a kept runner folder's old marker is replaced, not kept"
        );
        // No runner temp folder: nothing to mark, and that is not an error.
        assert!(mark_job_start(None).is_ok());
        let (mut out, mut err) = (Vec::new(), Vec::new());
        assert_eq!(run(&BuildJobsArgs { split: "1".into() }, &mut out, &mut err), 0);
    }
}
