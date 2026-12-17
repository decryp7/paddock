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

/// The first two numbers of `0.52 0.58 0.59 1/467 12345` (Linux) or `{ 22.26 24.70 23.47 }` (macOS): the 1- and 5-minute load.
fn parse_loadavg(text: &str) -> Option<(f64, f64)> {
    let mut numbers = text
        .split(|c: char| c.is_whitespace() || c == '{' || c == '}')
        .filter(|t| !t.is_empty());
    let one: f64 = numbers.next()?.parse().ok()?;
    let five: f64 = numbers.next()?.parse().ok()?;
    (one.is_finite() && five.is_finite()).then_some((one, five))
}

/// The load line both ends of a job log: `load <1 min> <5 min>`, or why it is not measured (ER-33). `/proc/loadavg`, else
/// `sysctl -n vm.loadavg` (a bounded run); a host with neither (native Windows) says so.
pub fn load_line() -> String {
    let text = std::fs::read_to_string("/proc/loadavg").ok().or_else(|| {
        let env: std::collections::HashMap<String, String> = crate::process_env::vars().collect();
        let ran = crate::ci_tool::ToolCall::new("sysctl")
            .args(["-n", "vm.loadavg"])
            .timeout(std::time::Duration::from_secs(10))
            .run(&env, &mut std::io::sink())
            .ok()?;
        ran.success.then_some(ran.stdout)
    });
    match text.as_deref().and_then(parse_loadavg) {
        Some((one, five)) => format!("load {one:.2} {five:.2} (1 and 5 minutes)"),
        None => "load not measured: neither /proc/loadavg nor vm.loadavg could be read".to_string(),
    }
}

/// The command: one line on standard error, nothing written to `$GITHUB_ENV` or standard output.
pub fn run(_args: &BuildJobsArgs, _out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let _ = writeln!(
        err,
        "build-jobs: host at the start of the job: {}. No job, thread or worker number is set: every tool uses its own default and the runner's capacity is the only limit.",
        load_line()
    );
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_load_is_read_from_both_spellings_and_garbage_is_not_a_load() {
        assert_eq!(parse_loadavg("0.52 0.58 0.59 1/467 12345"), Some((0.52, 0.58)));
        assert_eq!(parse_loadavg("{ 22.26 24.70 23.47 }\n"), Some((22.26, 24.70)));
        for bad in ["", "garbage", "{ NaN 1 2 }", "1"] {
            assert_eq!(parse_loadavg(bad), None, "{bad:?}");
        }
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
