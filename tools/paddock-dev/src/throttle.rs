//! How a step goes through `throttle`, as pure data and text (ER-22): the command that goes before it (`throttle run pre-push --`, or the
//! one `PADDOCK_THROTTLE` names), the limits and the name it is given. No process is started and no file read here: the push gate
//! (`pre_push`), `./dev gen check` and `./dev ci run` share these. The part that builds the `throttle` binary when none is on PATH is
//! [`crate::heavy_tool`].

use paddock_ci_config::settings::{PADDOCK_HEAVY, PADDOCK_QUEUE_STALL, PADDOCK_TEST_THROTTLE_OFF, PADDOCK_THROTTLE};
use std::collections::HashMap;
use std::time::Duration;

/// The whole capture's bound of the stack samples the push gate writes before it ends a hung step (`pre_push::stacks`): the kill is
/// never held longer than this by the looks. It is here because [`CAP_GRACE`] is counted from it.
pub const STACK_CAPTURE_LIMIT: Duration = Duration::from_secs(60);

/// What one row may run on its own, counted from the moment its command starts (no total is shared by the rows of a push): the backstop, GitLab's default job timeout. Measured cause
/// (docs/research/2026-11-19-gate-hang-detection.md section 0, heavy's activity log 2026-11-14 to 19): the slowest healthy row known is
/// a cold app doctest build, 1122 s (docs/benchmarks.md, "Doctest row of the push gate"); 60 min is over three times it; no healthy
/// row ran longer. Before the stall judgement (WP-2) it is the only thing that ends a hung row. Queue time is not in it (a test reads
/// this constant: with no cap, the over-cap test is red).
pub const ROW_CAP: Duration = Duration::from_secs(60 * 60);

/// How long after [`ROW_CAP`] the outer limits of a step (heavy's `--run-max`, the process timeout) still wait: the cap is enforced by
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

/// The variable that, with `PADDOCK_THROTTLE=off`, lets a test run a heavy gate without the slot.
pub const TEST_THROTTLE_OFF: &str = PADDOCK_TEST_THROTTLE_OFF.name;

/// The value of `PADDOCK_THROTTLE`, else of the old name `PADDOCK_HEAVY` (accepted until the settings that set it are changed).
pub fn throttle_override(env: &HashMap<String, String>) -> Option<&String> {
    env.get(PADDOCK_THROTTLE.name).or_else(|| env.get(PADDOCK_HEAVY.name))
}

/// The command that puts a heavy step through the machine-wide slot (ER-24): `PADDOCK_THROTTLE` as given, else `throttle` on PATH (the
/// shell `heavy.sh` is retired: engineering-playbook's script is a thin wrapper of `throttle`). Empty when there is none (the caller says so).
pub fn throttle_prefix(env: &HashMap<String, String>, has: &dyn Fn(&str) -> bool) -> Vec<String> {
    if let Some(h) = throttle_override(env).filter(|h| !h.trim().is_empty()) {
        if h.trim() == "off" {
            return Vec::new();
        }
        return h.split_whitespace().map(str::to_string).collect();
    }
    if has("throttle") {
        return ["throttle", "run", "pre-push", "--"].map(String::from).to_vec();
    }
    Vec::new()
}

/// Whether `prefix` is our own `throttle run <agent> --` (and not someone else's wrapper, which takes none of our flags).
pub fn is_ours(prefix: &[String]) -> bool {
    prefix.len() >= 3 && prefix[1] == "run" && prefix.last().is_some_and(|l| l == "--")
}

/// `prefix` (our `throttle run <agent> --`) with the most a step may run and, for a long one, `hang` (`--stall`). Another program's prefix is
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
/// bounds a `throttle` command by its own timeout without this or [`with_limits`].
pub fn bounded(prefix: &[String], run: Duration) -> (Vec<String>, Duration) {
    if !is_ours(prefix) {
        return (prefix.to_vec(), run);
    }
    (with_limits(prefix, run, None), run + Duration::from_secs(60))
}

/// A limit as `throttle` takes it: whole seconds, at least 1.
fn flag_secs(d: Duration) -> String {
    format!("{}", d.as_secs().max(1))
}

/// `prefix` (our `throttle run <agent> --`) with `name` as the agent: a step's own name, so its lines in a log are told from any other
/// step's (`<name> holds the lock (pid`). Anything else (not our `throttle`) is returned unchanged.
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
        let (ours, secs) = (words("throttle run a --"), Duration::from_secs);
        assert_eq!(with_limits(&ours, secs(900), None), words("throttle run --run-max 900 a --"));
        assert_eq!(
            with_limits(&ours, Duration::from_millis(100), Some(secs(60))),
            words("throttle run --run-max 1 --stall 60 a --")
        );
        assert_eq!(bounded(&ours, secs(600)), (words("throttle run --run-max 600 a --"), secs(660)));
        for other in [Vec::new(), words("my-throttle --x")] {
            assert_eq!(with_limits(&other, secs(9), Some(secs(9))), other);
            assert_eq!(bounded(&other, secs(9)), (other.clone(), secs(9)));
        }
    }

    #[test]
    fn heavy_is_found_when_the_variable_is_not_set() {
        let env = HashMap::new();
        assert!(throttle_prefix(&env, &|_| false).is_empty());
        assert!(
            throttle_prefix(&env, &|p| p == "heavy.sh").is_empty(),
            "the shell heavy.sh is retired: it is no slot tool of ours"
        );
        assert_eq!(throttle_prefix(&env, &|p| p == "throttle"), ["throttle", "run", "pre-push", "--"]);
        let set = HashMap::from([("PADDOCK_THROTTLE".to_string(), "my-heavy --x".to_string())]);
        assert_eq!(throttle_prefix(&set, &|_| true), ["my-heavy", "--x"]);
    }

    #[test]
    fn heavy_off_runs_without_the_slot_and_is_the_only_way_to() {
        let off = HashMap::from([("PADDOCK_THROTTLE".to_string(), "off".to_string())]);
        assert!(throttle_prefix(&off, &|_| true).is_empty());
    }

    #[test]
    fn a_step_gets_its_own_agent_name_in_our_heavy_only() {
        let ours: Vec<String> = ["throttle", "run", "--run-max", "1", "pre-push", "--"].map(String::from).to_vec();
        assert_eq!(
            with_agent_name(&ours, "pre-push-7-1").join(" "),
            "throttle run --run-max 1 pre-push-7-1 --"
        );
        let other = vec!["heavy.sh".to_string()];
        assert_eq!(with_agent_name(&other, "x"), other);
    }
}
