// Extracted from mod.rs (user decision 417): one file per concern, so a change edits one place.
use super::{Cx, Duration, Instant, Lane, MAX_LANES, Ordering, scratch};

/// The first lane no other run holds, if any (`Ok(None)`: every one is held); an error says why a lane could not be taken at all.
pub(super) fn claim_any(cx: &Cx) -> Result<Option<Lane>, String> {
    // per-item: one lock attempt per lane index (at most MAX_LANES), each a file open and a try-lock, not a process
    for k in 0..MAX_LANES {
        if let Some(lane) = Lane::claim(cx.repo, cx.worktrees, k, cx.base_sha, &cx.note)? {
            return Ok(Some(lane));
        }
    }
    Ok(None)
}

/// A lane, waiting for one at most `lane_wait` when every one is held by another run (decision 386: a second ready-check queues instead
/// of returning `not measured` at once). While it waits it says, once per heartbeat, whose lanes it is behind.
pub(super) fn claim_wait(cx: &Cx) -> Result<Lane, String> {
    let began = Instant::now();
    loop {
        if let Some(lane) = claim_any(cx)? {
            return Ok(lane);
        }
        let waited = began.elapsed();
        if waited >= cx.extras.lane_wait || cx.stop.load(Ordering::SeqCst) {
            return Err(format!(
                "every one of the {MAX_LANES} lanes is held by another `merge ready-check` run (waited {}s of --max {}s); run it again when that one has ended, or with a longer --max{}",
                waited.as_secs(),
                cx.extras.lane_wait.as_secs(),
                holders(cx).map_or(String::new(), |h| format!(" (held by {h})"))
            ));
        }
        let say_now = cx.last_said.lock().map(|mut t| {
            // clock: matter — how often a person is told; it ends nothing
            let due = t.elapsed() >= cx.extras.heartbeat || waited < cx.extras.poll;
            if due {
                *t = Instant::now();
            }
            due
        });
        if say_now.unwrap_or(false) {
            (cx.extras.say)(&format!(
                "merge ready-check: waiting for a free lane ({}s of --max {}s): all {MAX_LANES} are held by {}",
                waited.as_secs(),
                cx.extras.lane_wait.as_secs(),
                holders(cx).unwrap_or_else(|| "another run (it wrote no note)".into())
            ));
        }
        std::thread::sleep(
            cx.extras
                .poll
                .min(cx.extras.lane_wait.saturating_sub(waited))
                .max(Duration::from_millis(1)),
        );
    }
}

/// The holders of the lanes, each named once (`ready-check pid <pid> (branches: ...)`), as they wrote it.
pub(super) fn holders(cx: &Cx) -> Option<String> {
    let mut names: Vec<String> = (0..MAX_LANES).filter_map(|k| scratch::holder(cx.repo, k)).collect();
    names.dedup();
    if names.is_empty() { None } else { Some(names.join("; ")) }
}
