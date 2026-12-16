// Extracted from mod.rs (user decision 417): one file per concern, so a change edits one place.
use super::{Exit, Item, Report, Spawns, Step, Verdict, json, not_measured, short};

/// What the rows said, as the branch's verdict: a failed or broken row is red, the first one named; anything else that is not a pass
/// is not measured.
pub(super) fn verdict_of(step: &Step) -> Verdict {
    let first = step.data["problems"].as_array().and_then(|p| p.first());
    let text = |v: Option<&serde_json::Value>, k: &str| v.and_then(|p| p.get(k)).and_then(|x| x.as_str()).map(str::to_string);
    match step.exit {
        Exit::Ok => Verdict::Ok { already_in_base: false },
        Exit::Findings | Exit::CheckBroken => Verdict::Red {
            row: text(first, "row").unwrap_or_else(|| "static rows".into()),
            cause: text(first, "cause").unwrap_or_else(|| "a static row failed without a cause in its answer".into()),
            log: text(first, "log"),
        },
        _ => not_measured(match (text(first, "row"), text(first, "cause")) {
            (Some(row), Some(cause)) => format!("{row}: {cause}"),
            _ => text(Some(&step.data), "why").unwrap_or_else(|| "the static rows did not run to an answer".into()),
        }),
    }
}

/// The lines, the JSON and the exit code.
pub(super) fn report(items: &[Item], base: &str, base_sha: &str, stopped: bool, spawns: &Spawns) -> Report {
    let width = items.iter().map(|i| i.branch.chars().count()).max().unwrap_or(0);
    let mut text = vec![format!(
        "merge ready-check: {} branch(es) against {base} ({})",
        items.len(),
        short(base_sha)
    )];
    for i in items {
        // The branch's one line also names a differing local copy (decision 364): both commits and the fix.
        let stale = i.stale_local.as_ref().map_or(String::new(), |s| format!("; {s}"));
        text.push(format!("{:<width$}  {}{stale}", i.branch, i.verdict.line(base)));
    }
    let count = |f: &dyn Fn(&Verdict) -> bool| items.iter().filter(|i| f(&i.verdict)).count();
    let (conflicts, red, unmeasured) = (
        count(&|v| matches!(v, Verdict::Conflict { .. })),
        count(&|v| matches!(v, Verdict::Red { .. })),
        count(&|v| matches!(v, Verdict::NotMeasured { .. })),
    );
    let broke = items.len() - count(&Verdict::is_ok);
    let exit = if stopped {
        Exit::Interrupted
    } else if conflicts + red > 0 {
        Exit::Findings
    } else if unmeasured > 0 {
        Exit::NotMeasured
    } else {
        Exit::Ok
    };
    text.push(format!(
        "merge ready-check: {} ok, {conflicts} conflict, {red} red, {unmeasured} not measured",
        items.len() - broke
    ));
    if broke > 0 || stopped {
        text.push(format!(
            "::error::merge ready-check: {} of {} branch(es) are not ready{}. Next step: send each back to its author to merge {base} and re-run its member gate; a branch that is not measured is not a pass (run `git fetch origin`, then this again).",
            broke,
            items.len(),
            if stopped { " (stopped by a signal)" } else { "" }
        ));
    }
    let branches: Vec<_> = items
        .iter()
        .map(|i| {
            let mut o = json!({"branch": i.branch, "sha": i.sha, "verdict": i.verdict.name()});
            if let Some(stale) = &i.stale_local {
                o["stale_local"] = json!(stale);
            }
            match &i.verdict {
                Verdict::Ok { already_in_base } => o["already_in_base"] = json!(already_in_base),
                Verdict::Conflict { paths } => o["paths"] = json!(paths),
                Verdict::Red { row, cause, log } => {
                    o["row"] = json!(row);
                    o["cause"] = json!(cause);
                    o["log"] = json!(log);
                }
                Verdict::NotMeasured { why } => o["why"] = json!(why),
            }
            o
        })
        .collect();
    Report::new(
        json!({"base": base, "base_sha": base_sha, "all_ok": broke == 0 && !stopped, "stopped": stopped, "branches": branches,
               "git_starts": {"shared": spawns.shared, "per_branch": spawns.per_branch}}),
        text.join("\n"),
    )
    .with_exit(exit)
}
