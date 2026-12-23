//! How this tool starts a long step: through its own `run` ([`paddock_run::program`]), which writes the run log, watches for a hang and ends
//! with the command's exit code. Here stand what `run` cannot know (this repository's folders, [`around`]), the command that goes before a
//! step ([`prefix`]), its limits and its name.

use paddock_ci_config::settings::{PADDOCK_QUEUE_STALL, PADDOCK_STAND_IN_RUN};
use paddock_run::program::Around;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The whole capture's bound of the stack samples the push gate writes before it ends a hung step (`pre_push::stacks`): the kill is
/// never held longer than this by the looks. It is here because [`CAP_GRACE`] is counted from it.
pub const STACK_CAPTURE_LIMIT: Duration = Duration::from_secs(60);

/// What one row may run on its own, counted from the moment its command starts (no total is shared by the rows of a push): the backstop, GitLab's default job timeout. Measured cause
/// (docs/research/2026-11-19-gate-hang-detection.md section 0, the activity log 2026-11-14 to 19): the slowest healthy row known is
/// a cold app doctest build, 1122 s (docs/benchmarks.md, "Doctest row of the push gate"); 60 min is over three times it; no healthy
/// row ran longer. Before the stall judgement (WP-2) it is the only thing that ends a hung row. Queue time is not in it (a test reads
/// this constant: with no cap, the over-cap test is red).
pub const ROW_CAP: Duration = Duration::from_secs(60 * 60);

/// How long after [`ROW_CAP`] the outer limits of a step (`run`'s `--run-max`, the process timeout) still wait: the cap is enforced by
/// the executor's monitor, which logs the stacks before it ends the tree, so these are only the backstop if the monitor is gone.
///
/// At least the stack capture's own bound plus 15 s ([`STACK_CAPTURE_LIMIT`]): the monitor ends the tree after the capture, and these
/// outer limits must not end it first, mid-capture (review d).
pub const CAP_GRACE: Duration = Duration::from_secs(STACK_CAPTURE_LIMIT.as_secs() + 15);

/// How long a step waits for the build folder of another run of this checkout once that run is past its own row cap (`PADDOCK_QUEUE_STALL`
/// seconds overrides). While the holder is inside its cap the wait goes on; it is never run time (ADR 0102).
pub const QUEUE_STALL: Duration = Duration::from_secs(30 * 60);

/// `PADDOCK_QUEUE_STALL` (seconds, at least 1) or [`QUEUE_STALL`].
pub fn queue_stall(env: &HashMap<String, String>) -> Duration {
    env.get(PADDOCK_QUEUE_STALL.name)
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|s| *s >= 1)
        .map_or(QUEUE_STALL, Duration::from_secs)
}

/// The worktree `cwd` stands in; `None` outside a repository.
pub fn top(cwd: &Path) -> Option<PathBuf> {
    let top = crate::worktree::git::git_at(cwd).text(&["rev-parse", "--show-toplevel"]).ok()?;
    Some(PathBuf::from(top.trim()))
}

/// What `run` is told by this tool: its folders under the dev-targets folder, the state of the versions before it, and the variables a step
/// gets: `TMPDIR` (the worktree's folder on the dev volume) and the dev-targets folder itself, unless the caller set it. `cwd`: the folder the
/// step runs in.
pub fn around(cwd: &Path, env: &HashMap<String, String>) -> Around {
    let get = |k: &str| env.get(k).cloned();
    let dev_targets = crate::places::dev_targets(cwd, &get).ok();
    let mut set = Vec::new();
    if let Some(top) = top(cwd) {
        match crate::kept_folders::test_tmp(&top, &get) {
            Ok(tmp) => set.extend(tmp.map(|t| ("TMPDIR".to_string(), t.into_os_string()))),
            Err(why) => eprintln!(
                "::warning::run: {why}. Next: the step keeps this shell's TMPDIR; set {} or `git config paddock.worktreeRoot`.",
                crate::places::DEV_TARGETS_ENV
            ),
        }
    }
    if let Some(d) = dev_targets.as_ref().filter(|_| !env.contains_key(crate::places::DEV_TARGETS_ENV)) {
        set.push((crate::places::DEV_TARGETS_ENV.to_string(), d.clone().into_os_string()));
    }
    let below = |name: &str| dev_targets.as_ref().map(|d| d.join(name));
    Around {
        called: "./dev run".into(),
        state: below("run"),
        runs: below("runs"),
        earlier: below("throttle").into_iter().collect(),
        set,
    }
}

/// The command that goes before a long step: this program's own `run <name> --`. A test names a stand-in in `PADDOCK_STAND_IN_RUN`, or `off` for
/// none. The first call of a process also starts the disk clean and the look at the machine that are due (neither is waited for, neither
/// fails the step; both are skipped in CI and under tests).
///
/// # Errors
///
/// When this program's own path is unknown, or it is a test program.
pub fn prefix(root: &Path, env: &HashMap<String, String>) -> Result<Vec<String>, String> {
    let _ = crate::disk::self_clean::on_heavy_step(root, env);
    let _ = crate::env_health::on_heavy_step(root, env);
    match env.get(PADDOCK_STAND_IN_RUN.name).map(|v| v.trim()).filter(|v| !v.is_empty()) {
        Some("off") => return Ok(Vec::new()),
        Some(stand_in) => return Ok(stand_in.split_whitespace().map(str::to_string).collect()),
        None => {}
    }
    let me = crate::tool_cache::self_exe().map_err(|e| format!("this program cannot start itself: {e}"))?;
    Ok(vec![me.display().to_string(), "run".into(), "pre-push".into(), "--".into()])
}

/// Whether `prefix` is our own `run <name> --` (and not a stand-in, which takes none of our flags).
pub fn is_ours(prefix: &[String]) -> bool {
    prefix.len() >= 3 && prefix[1] == "run" && prefix.last().is_some_and(|l| l == "--")
}

/// `prefix` (our `run <name> --`) with the most a step may run and, for a long one, `hang` (`--stall`). A stand-in's is
/// returned unchanged: it has no such options.
pub fn with_limits(prefix: &[String], run_max: Duration, hang: Option<Duration>) -> Vec<String> {
    if !is_ours(prefix) {
        return prefix.to_vec();
    }
    let mut out = prefix[..2].to_vec();
    out.extend(["--run-max".into(), flag_secs(run_max)]);
    if let Some(h) = hang {
        out.extend(["--stall".into(), flag_secs(h)]);
    }
    out.extend_from_slice(&prefix[2..]);
    out
}

/// THE builder of a bounded command (ER-12): `prefix` with `run` as its limit, and the timeout to give the whole call, which is only the
/// backstop of that limit. Another prefix, or none, is bounded by `run` itself. The member audit `queued_wait_lint` fails a function that
/// bounds a `run` command by its own timeout without this or [`with_limits`].
pub fn bounded(prefix: &[String], run: Duration) -> (Vec<String>, Duration) {
    if !is_ours(prefix) {
        return (prefix.to_vec(), run);
    }
    (with_limits(prefix, run, None), run + Duration::from_secs(60))
}

/// A limit as `run` takes it: whole seconds, at least 1.
fn flag_secs(d: Duration) -> String {
    format!("{}", d.as_secs().max(1))
}

/// `prefix` (our `run <name> --`) with `name` as the agent: a step's own name, so its lines in a log are told from any other
/// step's . Anything else (a stand-in) is returned unchanged.
pub fn with_agent_name(prefix: &[String], name: &str) -> Vec<String> {
    let ours = is_ours(prefix);
    let mut out = prefix.to_vec();
    if ours {
        let at = out.len() - 2;
        out[at] = name.to_string();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn the_limits_go_into_our_own_prefix_only() {
        let (ours, secs) = (words("dev run a --"), Duration::from_secs);
        assert_eq!(with_limits(&ours, secs(900), None), words("dev run --run-max 900 a --"));
        assert_eq!(
            with_limits(&ours, Duration::from_millis(100), Some(secs(60))),
            words("dev run --run-max 1 --stall 60 a --")
        );
        assert_eq!(bounded(&ours, secs(600)), (words("dev run --run-max 600 a --"), secs(660)));
        for other in [Vec::new(), words("my-run --x")] {
            assert_eq!(with_limits(&other, secs(9), Some(secs(9))), other);
            assert_eq!(bounded(&other, secs(9)), (other.clone(), secs(9)));
        }
    }

    /// Under a test there is no program to start, and it says so instead of starting the tests again.
    #[test]
    fn a_test_names_its_stand_in_or_none_and_the_test_program_itself_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let with = |v: &str| {
            prefix(
                root.path(),
                &HashMap::from([(PADDOCK_STAND_IN_RUN.name.to_string(), v.to_string())]),
            )
        };
        assert_eq!(with("off"), Ok(Vec::new()));
        assert_eq!(with("my-run --x"), Ok(words("my-run --x")));
        assert!(with("").unwrap_err().contains("is a test program"));
    }

    /// Everything `run` keeps stands in the dev-targets folder, and a step is told of it; the caller's own value is not set again.
    #[test]
    fn run_is_told_the_folders_of_this_repository() {
        let dt = tempfile::tempdir().unwrap();
        let named = HashMap::from([(crate::places::DEV_TARGETS_ENV.to_string(), dt.path().display().to_string())]);
        let a = around(dt.path(), &named);
        assert_eq!((a.state, a.runs), (Some(dt.path().join("run")), Some(dt.path().join("runs"))));
        assert_eq!(a.earlier, [dt.path().join("throttle")]);
        assert!(a.set.iter().all(|(k, _)| k != crate::places::DEV_TARGETS_ENV), "{:?}", a.set);
        // Outside a repository, with nothing set: `run` uses the machine's own folders.
        let none = around(dt.path(), &HashMap::new());
        assert_eq!((none.state, none.earlier.len(), none.set.len()), (None, 0, 0));
    }

    #[test]
    fn a_step_gets_its_own_name_in_our_own_prefix_only() {
        let ours: Vec<String> = ["dev", "run", "--run-max", "1", "pre-push", "--"].map(String::from).to_vec();
        assert_eq!(
            with_agent_name(&ours, "pre-push-7-1").join(" "),
            "dev run --run-max 1 pre-push-7-1 --"
        );
        let other = vec!["my-run".to_string()];
        assert_eq!(with_agent_name(&other, "x"), other);
    }
}
