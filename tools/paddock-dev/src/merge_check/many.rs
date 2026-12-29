//! `./dev merge check <merge>... [--range <base>..<tip>]...`: the merge check of every merge a push or a landing adds, in one call.
//!
//! The failure it closes (ER-21, third instance on 2026-12-20: `docs/gates.toml`, the old base 84b443feb7, c2e97c99bd): a builder's
//! pre-push was green and the merge check was red only at the landing, because no row of the push check looked at the merges of the
//! branch. The selection is one function, [`merges_not_in`], used by the push row (`merge-check`) and by `./dev land` alike: the merges
//! of the given ranges that `origin/main` does not hold yet, so a branch that merged main never re-checks main's own old merges.
//!
//! No generator checks run here (they need the checkout to be one merge result, which a range has many of); the
//! single-merge form `./dev merge check <merge>` keeps them. Whether a merge loses work that one of its sides had undone
//! ([`super::merged_intake`]) is part of each merge's measurement, as it is in the single-merge form.
//!
//! Cost: each merge is its own measurement ([`analyze`]) and merges are independent, so up to [`LANES`] run at once, each with its
//! own `Git` (its answer caches are not shared between threads). The selection and the readability of `origin/main` are two git starts
//! for any number of merges (rule 85).

use super::{CliError, Exit, Finding, Git, Kind, Merge, Outcome, Report, Request, analyze, json, merged_intake, not_measured, resolve};
use std::collections::HashSet;
use std::path::Path;

/// How many merges are measured at once.
pub const LANES: usize = 4;

/// What `origin/main` is, as fetched: its commit. `Err` is the reason it cannot be read, never a guess (ER-33).
pub fn main_commit(git: &Git) -> Result<String, String> {
    git.known_commit("origin/main")
        .map_err(|why| format!("origin/main cannot be read, so there is no telling which merges are the branch's own: {why}"))
}

/// The merges the given `<base>..<tip>` ranges hold that `main` does not, oldest first, in ONE `git rev-list` (`--not main`). `main`
/// is a commit or a ref; `land` gives the commit it measured, a push gives [`main_commit`]'s.
pub fn merges_not_in(git: &Git, main: &str, ranges: &[String]) -> Result<Vec<String>, String> {
    if ranges.is_empty() {
        return Ok(Vec::new());
    }
    let mut args: Vec<&str> = vec!["rev-list", "--merges", "--reverse"];
    args.extend(ranges.iter().map(String::as_str));
    args.extend(["--not", main]);
    let out = git
        .text(&args)
        .map_err(|e| format!("the merges of {} could not be listed: {e}", ranges.join(", ")))?;
    Ok(out.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
}

/// One merge's verdict: its label, its findings, or why it could not be measured; and the work it loses to an undo.
type Verdict = (String, Result<Vec<Finding>, String>, merged_intake::Intake);

fn measure_one(root: &Path, commit: &str, heads: &[String]) -> Verdict {
    let git = Git::new(root);
    let request = Request::of_commit(root, commit);
    let merge: Merge = match resolve(&git, &request) {
        Ok(m) => m,
        Err(e) => {
            return (
                format!("merge {}", super::short(commit)),
                Err(e.message),
                merged_intake::Intake::default(),
            );
        }
    };
    let label = merge.label.clone();
    let analysis = analyze(&git, &merge);
    let verdict = match analysis.outcome {
        Outcome::Clean(_) | Outcome::Findings(_) => Ok(analysis.found),
        Outcome::NotMeasured(why) | Outcome::CheckBroken(why) => Err(why.as_str().to_string()),
        Outcome::KnownCommit(_) | Outcome::NotApplicable(_) => Err("the merge check returned a result it does not make".to_string()),
    };
    (label, verdict, merged_intake::of_merge(&git, &merge.asked(heads)))
}

/// The commands of the next step, in order, with their placeholders: the text of a red merge is built from these and the test that runs
/// them reads them back from that text, so the words and the commands cannot drift apart. `<merge>` is the red merge, `<the merged commit>`
/// its second parent, `<old tip>` the branch head that had it. `--no-merges` and `--not origin/main` keep the copy to the branch's own
/// commits (a range with a merge of main in it stops the cherry-pick at that merge and copies main's commits first).
pub const REMAKE: [&str; 5] = [
    "git switch -c <new-name> <merge>^1",
    "git merge --no-ff <the merged commit>",
    "git merge --no-ff origin/main",
    "git cherry-pick --no-merges <merge>..<old tip> --not origin/main",
    "git diff <old tip>",
];

/// The red text of one merge: the findings, then ONE `::error::` line that carries the whole next step (`Ran::why` shows only the lines
/// that start with `::error::`). A merge that is already pushed cannot be amended or force-pushed here, and neither a later reason line nor a
/// later restoring commit changes what the check reads (the merge commit's own message and tree), so the steps make the merge anew on a
/// new branch. A stale workspace-hack is its own step: no message excuses it.
fn red_text(label: &str, found: &[Finding]) -> String {
    let mut lines = vec![format!("merge check: {label}: {} finding(s)", found.len())];
    for f in found {
        lines.push(format!("  [{}] {}: {}", f.kind.name(), f.subject, f.detail));
        lines.extend(f.excerpts.iter().map(|e| format!("      {e}")));
    }
    let causes: Vec<String> = found
        .iter()
        .map(|f| format!("[{}] {}: {}", f.kind.name(), f.subject, f.detail))
        .collect();
    let hack = found.iter().any(|f| f.kind == Kind::WorkspaceHack);
    let measurement = found.iter().any(|f| f.kind == Kind::Measurement);
    let other = found.iter().any(|f| !matches!(f.kind, Kind::WorkspaceHack | Kind::Measurement));
    let [new_branch, merge_again, merge_main, own_commits, compare] = REMAKE;
    let mut steps = vec![
        "a later reason line or a later restoring commit does not count (the check reads the merge commit's own message and tree, and a pushed merge cannot be amended here)".to_string(),
        format!("so: (1) make a new branch from the commit before the merge: `{new_branch}`"),
        if measurement {
            "(2) leave the merge of the measurement branch out (no merge message excuses it); work of it that you want to keep goes on a branch of another name first".to_string()
        } else {
            format!("(2) merge again: `{merge_again}`")
        },
    ];
    if other {
        steps.push(
            "keep what the other side added in that merge, or, if dropping it was meant, put the reason in the merge message: `Hunks-dropped: <path>: <reason>` (`Reverted: <path>: <reason>` for a backwards or re-added file, `Tests-removed: <name>: <reason>` for a test)"
                .to_string(),
        );
    }
    if hack {
        steps.push(
            "for [workspace-hack] run `cargo hakari generate` in crates/ in that merge and refresh the lockfiles that list a changed crate (no merge message excuses it)"
                .to_string(),
        );
    }
    steps.push(format!("(3) merge main again: `{merge_main}`"));
    steps.push(format!("(4) bring over your own later commits: `{own_commits}`"));
    steps.push(format!(
        "(5) compare with `{compare}`: only what you meant to restore and what is new on main may differ (a conflict solved inside a later merge is not carried over)"
    ));
    steps.push("(6) push under a new name and land that name".to_string());
    lines.push(format!(
        "::error::{label}: {} finding(s): {}. Next step: {}.",
        found.len(),
        causes.join("; "),
        steps.join("; ")
    ));
    lines.join("\n")
}

/// The merge check of `commits` and of every merge in `ranges` that `origin/main` lacks. Findings are exit 5 with the text of each red
/// merge and its next step; a merge or the selection that could not be read is exit 6 (a skipped or unreadable merge never passes); a range
/// with no such merge says so and passes.
pub fn check_many(root: &Path, ranges: &[String], commits: &[String]) -> Result<Report, CliError> {
    let git = Git::new(root);
    let gap = |why: String| CliError::new(Exit::NotMeasured, not_measured(&why));
    let mut merges: Vec<String> = Vec::new();
    // Work that a merge lost may be back later: at the tips of the ranges, or in the checkout for a merge that is given by name only.
    let tips = merged_intake::tips(&git, ranges).map_err(gap)?;
    let checkout: Vec<String> = git.commit_id("HEAD").map_err(gap)?.into_iter().collect();
    if !ranges.is_empty() {
        let main = main_commit(&git).map_err(gap)?;
        merges.extend(merges_not_in(&git, &main, ranges).map_err(gap)?);
    }
    let of_a_range: HashSet<String> = merges.iter().cloned().collect();
    for c in commits {
        if !merges.contains(c) {
            merges.push(c.clone());
        }
    }
    let scope = if ranges.is_empty() { commits.join(", ") } else { ranges.join(", ") };
    if merges.is_empty() {
        let text = format!("merge check: no merge in {scope} that origin/main lacks: nothing to read; generators not run.");
        return Ok(Report::new(json!({"outcome": "clean", "merges": []}), text));
    }
    let verdicts: Vec<Verdict> = merges
        .chunks(LANES)
        // per-item: each merge is its own measurement with its own `Git`; LANES of them run at once
        .flat_map(|chunk| {
            let heads = |c: &String| if of_a_range.contains(c) { &tips[..] } else { &checkout[..] };
            std::thread::scope(|s| {
                let handles: Vec<_> = chunk
                    .iter()
                    .map(|c| {
                        let heads = heads(c);
                        s.spawn(move || measure_one(root, c, heads))
                    })
                    .collect();
                handles
                    .into_iter()
                    .zip(chunk)
                    .map(|(h, c)| {
                        h.join().unwrap_or_else(|_| {
                            let why = Err("the check panicked".to_string());
                            (format!("merge {}", super::short(c)), why, merged_intake::Intake::default())
                        })
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let (mut red, mut unread, mut clean) = (Vec::new(), Vec::new(), Vec::new());
    let mut intake = merged_intake::Intake::default();
    for (label, verdict, lost) in verdicts {
        intake.add(lost);
        match verdict {
            Ok(found) if found.is_empty() => clean.push(label),
            Ok(found) => red.push(red_text(&label, &found)),
            Err(why) => unread.push(not_measured(&format!("{label}: {why}"))),
        }
    }
    let intake_exit = merged_intake::exit_of(&intake);
    let data = json!({"merges": merges, "clean": clean, "red": red.len(), "not_measured": unread.len()});
    let mut text = Vec::new();
    text.extend(red.iter().cloned());
    text.extend(unread.iter().cloned());
    if red.is_empty() && unread.is_empty() && intake_exit.is_none() {
        text.push(format!(
            "merge check: {} merge(s) in {scope}, none on origin/main: nothing a parent added is missing from any result.",
            merges.len()
        ));
    }
    text.push(
        "generators not run (several merges or a range: the generator checks read one merge's checkout; `./dev merge check <merge>` runs them)"
            .to_string(),
    );
    text.extend(merged_intake::lines(&intake));
    let text = text.join("\n");
    if !red.is_empty() || intake_exit == Some(Exit::Findings) {
        Err(CliError::new(Exit::Findings, text))
    } else if !unread.is_empty() || intake_exit == Some(Exit::NotMeasured) {
        Err(CliError::new(Exit::NotMeasured, text))
    } else {
        Ok(Report::new(data, text))
    }
}
