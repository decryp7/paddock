// Extracted from mod.rs (user decision 417): one file per concern, so a change edits one place.
use super::{AtomicBool, AtomicUsize, Cx, Duration, Instant, Item, Ordering, Reach, member_rule54, not_measured};

/// Decision 387: each branch that reaches a release app and has no trial of its head at all gets its apps-on trial dispatched, through
/// the starter (the function `merge sync-member` dispatches through), one after another; the verdict is then `waiting: trial <id>`. A
/// dispatch that failed is `not measured` with its cause and the command. Never `ok`: the trial is not green yet.
pub(super) fn start_trials(cx: &Cx, items: &mut [Item]) {
    let Some(starter) = cx.extras.starter else { return };
    // per-item: one dispatch per branch and workflow with no trial of its head (the runner takes one run at a time, so they cannot batch)
    for item in items.iter_mut() {
        let Some(starts) = item.start_trial.take() else { continue };
        if cx.stop.load(Ordering::SeqCst) {
            break;
        }
        let mut started = Vec::new();
        let mut failed = None;
        for (workflow, apps) in &starts {
            match starter.start(cx.root, &item.branch, workflow, apps) {
                Ok(id) => started.push(format!("trial {id} ({} switched on)", apps.join(", "))),
                Err(why) => {
                    failed = Some(format!(
                        "{}: the trial was NOT dispatched: {}. Next: {}",
                        Reach::needed_line(apps, "no trial of this head ran with them switched on"),
                        why.trim(),
                        member_rule54::trial_command_in(workflow, &item.branch, apps)
                    ));
                    break;
                }
            }
        }
        item.verdict = match failed {
            Some(why) => not_measured(why),
            None => not_measured(format!(
                "waiting: {}; read it with `./dev ci trial-verdict --branch {} --member-sha <head>` or run this again once it ends",
                started.join(", "),
                item.branch
            )),
        };
        (cx.extras.say)(&format!("merge ready-check: {}  {}", item.branch, item.verdict.line(cx.base)));
    }
}

/// Says, every `heartbeat`, which branches are in their rows and for how long (queued for a slot counts: the row's own queue is inside).
pub(super) fn heartbeat(cx: &Cx, finished: &AtomicBool, total: usize, next: &AtomicUsize) {
    let mut since = Instant::now();
    while !finished.load(Ordering::SeqCst) {
        std::thread::sleep(cx.extras.poll.min(cx.extras.heartbeat).max(Duration::from_millis(1)));
        // clock: matter — how often a person is told; it ends nothing
        if since.elapsed() < cx.extras.heartbeat {
            continue;
        }
        since = Instant::now();
        let busy: Vec<String> = cx
            .in_rows
            .lock()
            .map(|v| v.iter().map(|(n, t)| format!("{n} ({}s)", t.elapsed().as_secs())).collect())
            .unwrap_or_default();
        if !busy.is_empty() {
            (cx.extras.say)(&format!(
                "merge ready-check: still checking {} ({} of {total} started; rows may be queued for a slot)",
                busy.join(", "),
                next.load(Ordering::SeqCst).min(total)
            ));
        }
    }
}

/// The line said before a run starts when `GITEA_TOKEN` is not set (train bk: three branches read "not measured (run null)" because the
/// trial reader answers `not-measured` without it): every branch that reaches a release app is then not measured, and a trial cannot be
/// dispatched either.
pub fn token_warning(token: Option<&str>) -> Option<String> {
    if token.is_some_and(|t| !t.is_empty()) {
        return None;
    }
    Some("::warning::merge ready-check: GITEA_TOKEN is not set, so no trial can be read or dispatched: every branch that reaches a release app will be not measured. Next step: source the token (the shell profile that sets it) and run this again.".to_string())
}
