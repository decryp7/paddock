// Extracted from mod.rs (user decision 417): one file per concern, so a change edits one place.
use super::{
    AssertUnwindSafe, AtomicUsize, Cx, Git, IDENT, Item, Lane, Ordering, Path, Reach, Starts, Step, Verdict, catch_unwind, member_rule54,
    short, static_rows, sync_member, verdict_of,
};

/// One branch, contained: a panic in it is that branch's `not measured`, not the command's, and the lane (reset before its next
/// branch) is still ours.
pub(super) fn branch(
    cx: &Cx,
    lane: &Lane,
    _n: usize,
    name: &str,
    resolved: &Result<super::super::member_commit::Resolved, super::super::member_commit::Unresolved>,
) -> (Item, usize) {
    let item = |verdict: Verdict| Item {
        branch: name.to_string(),
        sha: resolved.as_ref().ok().map(|r| r.sha.clone()),
        stale_local: resolved.as_ref().ok().and_then(|r| r.stale_local.clone()),
        verdict,
        start_trial: None,
    };
    let sha = match resolved {
        Ok(r) => &r.sha,
        Err(why) => return (item(Verdict::NotMeasured { why: why.0.clone() }), 0),
    };
    if cx.stop.load(Ordering::SeqCst) {
        return (
            item(Verdict::NotMeasured {
                why: "stopped before it was reached".into(),
            }),
            0,
        );
    }
    let starts = AtomicUsize::new(0);
    let ran = catch_unwind(AssertUnwindSafe(|| rule54_of(cx, name, sha, check_branch(cx, lane, sha, &starts))));
    let starts = starts.load(Ordering::SeqCst);
    match ran {
        Ok((verdict, start_trial)) => (
            Item {
                start_trial,
                ..item(verdict)
            },
            starts,
        ),
        Err(panic) => {
            let what = panic
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "no message".into());
            (
                item(Verdict::NotMeasured {
                    why: format!("the check of this branch stopped on a bug of the tool: {what}"),
                }),
                starts,
            )
        }
    }
}

/// The reset, the merge, the rows, in the lane this thread holds.
pub(super) fn check_branch(cx: &Cx, lane: &Lane, sha: &str, starts: &AtomicUsize) -> Verdict {
    let git = Git::new(lane.path());
    let verdict = match lane.reset(&git, cx.base_sha) {
        Ok(()) => merged_and_checked(cx, lane.path(), &git, sha),
        Err(why) => not_measured(why),
    };
    starts.fetch_add(git.starts(), Ordering::SeqCst);
    verdict
}

/// A branch that passed its rows, then rule 54 (user decision 340, 2026-12-09; ER-21, third instance: members reached the train with no
/// apps-on trial): when it reaches a release app through a shared crate or an inactive app and holds no green apps-on trial of its head
/// (`trial/<branch>`, read through the one trial reader), it is `not measured: rule54: needed (<apps>)` with the command that makes the trial,
/// never `ok`. A branch that conflicts or is red keeps that verdict.
///
/// With a starter (decision 387) a branch that has no trial of its head at all is handed back with the apps to start it for, and a
/// trial that is running is `waiting: trial <id>`; neither is `ok`. An app whose whole CI is its own workflow (Debrief) is its own part,
/// whose trial is that workflow's run on the branch (decision 405): started, waited for and read the same way.
pub(super) fn rule54_of(cx: &Cx, name: &str, sha: &str, verdict: Verdict) -> (Verdict, Option<Starts>) {
    if !matches!(verdict, Verdict::Ok { already_in_base: false }) {
        return (verdict, None);
    }
    let parts = match cx.look.reach(cx.root, name, sha, &[cx.base_sha.to_string()]) {
        Ok(p) => p,
        Err(why) => {
            return (
                not_measured(format!("rule54: the apps the branch reaches could not be read: {why}")),
                None,
            );
        }
    };
    // One part per workflow whose trial covers some of the apps (decision 405): a red or unreadable one wins, then the ones to start,
    // then the running ones; only every part held or not applicable leaves the verdict as it was.
    let mut needed = None;
    let mut starts = Vec::new();
    let mut running = Vec::new();
    for member_rule54::Part { workflow, reach } in parts {
        match reach {
            Reach::Unstarted { apps, .. } if cx.extras.starter.is_some() => starts.push((workflow, apps)),
            Reach::Unstarted { apps, why, next } | Reach::Needed { apps, why, next } => {
                needed.get_or_insert_with(|| format!("{}. Next: {next}", Reach::needed_line(&apps, &why)));
            }
            Reach::Running { run, apps } => running.push(format!(
                "trial {} ({} switched on)",
                run.map_or("(its run is not named yet)".to_string(), |r| r.to_string()),
                apps.join(", ")
            )),
            Reach::NotApplicable | Reach::Held(_) => {}
        }
    }
    if let Some(why) = needed {
        return (not_measured(why), None);
    }
    if !starts.is_empty() {
        return (not_measured("waiting: its apps-on trial is about to be dispatched"), Some(starts));
    }
    if !running.is_empty() {
        return (
            not_measured(format!(
                "waiting: {} is still running; run this again once it ends",
                running.join(", ")
            )),
            None,
        );
    }
    (verdict, None)
}

/// The merge and the rows, in the lane at `root` that `git` reads.
pub(super) fn merged_and_checked(cx: &Cx, root: &Path, git: &Git, sha: &str) -> Verdict {
    let args: Vec<&str> = IDENT.iter().copied().chain(["merge", "--no-commit", "--no-ff", sha]).collect();
    let merged = match git.output(&args) {
        Ok(m) => m,
        Err(e) => return not_measured(format!("git merge did not run: {e}")),
    };
    if !merged.ok {
        // A conflict leaves unmerged paths; a refusal with none (unrelated histories, a bad object) is not a conflict.
        return match git.paths(&["diff", "--name-only", "--diff-filter=U", "-z"]) {
            Ok(paths) if !paths.is_empty() => Verdict::Conflict { paths },
            Ok(_) => not_measured(format!(
                "git merge failed without a conflict: {}",
                merged
                    .stderr
                    .lines()
                    .chain(merged.stdout.lines())
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("no message")
                    .trim()
            )),
            Err(e) => not_measured(format!("the conflicted paths could not be read: {e}")),
        };
    }
    match git.succeeds(&["rev-parse", "--quiet", "--verify", "MERGE_HEAD"]) {
        Ok(true) => {}
        Ok(false) => return Verdict::Ok { already_in_base: true },
        Err(e) => return not_measured(format!("the merge state could not be read: {e}")),
    }
    let subject = format!("ready-check: {} onto {}", short(sha), short(cx.base_sha));
    let commit: Vec<&str> = IDENT.iter().copied().chain(["commit", "-q", "-m", &subject]).collect();
    if let Err(e) = git.text(&commit) {
        return not_measured(format!("the test merge could not be committed: {e}"));
    }
    let fork = git
        .text(&["merge-base", cx.base_sha, sha])
        .map(|t| t.trim().to_string())
        .map_err(|e| e.to_string())
        .and_then(|t| {
            if t.is_empty() {
                Err("git printed no merge base".to_string())
            } else {
                Ok(t)
            }
        });
    // The merged tree is made ready before its rows read it, as `merge sync-member` does (ADR NEW-worktree-ready, WP-2; ER-45: a row
    // never prepares anything): the eager prerequisites and what the generators the branch's change makes due `need`. A tree that is not
    // ready is not measured, with the cause, and its rows are not run.
    let (lines, _, blocked) = sync_member::prepare(root, git, cx.base_sha, cx.ready);
    if let Some(blocked) = blocked {
        return not_measured(not_ready_why(&lines, &blocked));
    }
    let step = static_rows::interpret(cx.rows.run(root, cx.base_sha, &fork), short(cx.base_sha));
    verdict_of(&step)
}

/// Why a tree could not be made ready: the `::error::` lines the readiness step printed, else what it said of the rows.
pub(super) fn not_ready_why(lines: &[String], blocked: &Step) -> String {
    let errors: Vec<&str> = lines.iter().filter_map(|l| l.strip_prefix("::error::")).collect();
    if errors.is_empty() {
        let why = blocked.data["why"].as_str().unwrap_or("the prerequisites are not ready");
        format!("the merged tree is not ready: {why}")
    } else {
        format!("the merged tree is not ready: {}", errors.join(" "))
    }
}

pub(super) fn not_measured(why: impl std::fmt::Display) -> Verdict {
    Verdict::NotMeasured { why: why.to_string() }
}
