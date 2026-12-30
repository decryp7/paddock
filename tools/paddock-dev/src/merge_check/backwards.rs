//! The port of `scripts/merge-regression-check.mjs` (ADR 0089 outcomes added): files where a merge's result goes backwards
//! against its first parent. A file is flagged when the result differs from the first parent and either
//!
//! (a) the branch did not touch it (its blob equals the merge base's), so the merge itself changed it, or
//! (b) the result removes lines (and does not re-add them elsewhere in the file) that make up at least half of what one earlier
//!     commit added to the file (at least two lines), AND the branch's or the result's blob of the file equals a blob the file
//!     had earlier in the first parent's history: a stale tree brought an old version back. A file the branch deleted, renamed
//!     or rewrote into something new is no revert, so rule (b) skips it.
//!
//! Why: on 2026-11-05 a branch commit built on a stale tree reverted a memory fix, a redaction and test fixes with no conflict
//! (b48df1818). A finding is answered with `Reverted: <path>: <reason>` (or `Hunks-dropped:`) in the merge message.

use super::{Ctx, Finding, Kind};
use crate::git::{Git, short};
use crate::git_diff::{DIFF_FLAGS, FileDiff, Hunk, parse, trivial};
use crate::trailers;
use std::collections::{HashMap, HashSet};

/// Commits touching a file that are searched for the commit being reverted.
const DEPTH: usize = 50;
const MIN_LINES: usize = 2;
const MIN_SHARE: f64 = 0.5;

fn counts<'a>(lines: impl Iterator<Item = &'a String>) -> HashMap<&'a str, usize> {
    let mut m = HashMap::new();
    for l in lines {
        *m.entry(l.as_str()).or_insert(0) += 1;
    }
    m
}

/// Every `(path, blob id)` the history of `first` gave `paths`: one `git log --raw` per hundred paths, not one per file.
fn history_blobs(git: &Git, first: &str, paths: &[&str]) -> Result<HashSet<(String, String)>, String> {
    let mut seen = HashSet::new();
    for chunk in paths.chunks(100) {
        let mut args = vec![
            "log",
            "--raw",
            "-z",
            "--no-abbrev",
            "--no-renames",
            "--no-merges",
            "--format=",
            first,
            "--",
        ];
        args.extend(chunk.iter().copied());
        let out = git.text(&args)?;
        // ":<mode> <mode> <old> <new> <status>" NUL path NUL
        let mut tokens = out.split('\0').map(str::trim).filter(|t| !t.is_empty());
        while let Some(meta) = tokens.next() {
            let Some(path) = tokens.next() else { break };
            let ids: Vec<&str> = meta.split(' ').collect();
            if ids.len() >= 5 {
                seen.insert((path.to_string(), ids[2].to_string()));
                seen.insert((path.to_string(), ids[3].to_string()));
            }
        }
    }
    Ok(seen)
}

/// Whether the change of `docs/ci-active-apps.toml` from `first` to `result` is exactly the activation a trial merge declares (user
/// decision 306): the message carries `Paddock-Trial-Activate`, the result's active set is the first parent's plus apps that trailer
/// names, and nothing else of the file's data changed (`decided`, `by`, `next`; `reason` only as `rule 54 throwaway: <old>`, which
/// [`crate::ci_runs::rule54::active_tree`] writes). Anything else, or a file that cannot be read, is not an activation.
fn activation_only(git: &Git, first: &str, result: &str, message: &str) -> bool {
    let named = trailers::trial_activated(message);
    if named.is_empty() {
        return false;
    }
    let read = |rev: &str| {
        let not_known = format!("whether the merge only switches apps on is not known, so it counts as no ({rev})");
        crate::log_text::or_warn(git.text_at(rev, crate::active_apps::FILE), &not_known)
            .flatten()
            .and_then(|t| crate::log_text::or_warn(crate::active_apps::ActiveApps::parse(&t), &not_known))
    };
    let (Some(old), Some(new)) = (read(first), read(result)) else {
        return false;
    };
    old.active.is_subset(&new.active)
        && new.active.difference(&old.active).all(|a| named.contains(a))
        && (&old.decided, &old.by, &old.next) == (&new.decided, &new.by, &new.next)
        && (new.reason == old.reason || new.reason == format!("rule 54 throwaway: {}", old.reason))
}

/// The blob ids of the first parent and of the base, by path.
type BlobSides = (HashMap<String, String>, HashMap<String, String>);

/// Whether the first parent changed `file` since `base`, from the two blob listings (read once, on first use).
fn touched_by_branch(sides: &mut Option<BlobSides>, git: &Git, first: &str, base: &str, file: &str) -> Result<bool, String> {
    let (first_ids, base_ids) = match sides {
        Some(s) => s,
        None => sides.insert((git.blob_ids(first)?, git.blob_ids(base)?)),
    };
    Ok(first_ids.get(file) != base_ids.get(file))
}

/// Whether the merged-in side is main: the second parent is already in `origin/main` and the first is not (a branch taking main in; a
/// landed member merge, whose first parent is main's own line, is judged as it always was). No `origin/main` in this clone: not main.
fn main_side(git: &Git, first: &str, second: &str) -> Result<bool, String> {
    if git.commit_id("origin/main")?.is_none() {
        return Ok(false);
    }
    Ok(git.is_ancestor(second, "origin/main")?.known()? && !git.is_ancestor(first, "origin/main")?.known()?)
}

/// Files where the result goes backwards against the first parent; `second` is the merged branch tip, `base` their merge base.
/// `to_result` is the diff from the first parent to the result.
pub fn check(cx: &Ctx, second: &str, base: &str, to_result: &[FileDiff]) -> Result<Vec<Finding>, String> {
    let (git, first, result, message, generated) = (cx.git, cx.parents[0].as_str(), cx.tree, cx.message, cx.generated);
    let touched: HashSet<String> = git.changed_paths(base, second)?.into_iter().collect();
    let diffs: HashMap<&str, &[Hunk]> = to_result.iter().map(|f| (f.old(), f.hunks.as_slice())).collect();
    let mut blobs: Option<(HashMap<String, String>, HashMap<String, String>)> = None;
    // The first parent's and the base's blobs, and whether the merged-in side is main: read only when a file looks like a revert.
    let mut sides: Option<BlobSides> = None;
    let mut is_main: Option<bool> = None;
    let mut flagged = Vec::new();
    // Files that look like reverts by their lines, with the blobs the stale-tree test needs: judged together afterwards.
    let mut pending: Vec<(String, HashMap<&str, usize>, Vec<String>)> = Vec::new();
    for file in git.changed_paths(first, result)? {
        if generated.is(&file)
            || trailers::path_reason(message, "Reverted", &file).is_some()
            || trailers::path_reason(message, "Hunks-dropped", &file).is_some()
        {
            continue;
        }
        if file == crate::active_apps::FILE && activation_only(git, first, result, message) {
            continue;
        }
        if !touched.contains(&file) {
            flagged.push(Finding {
                commit: None,
                kind: Kind::Backwards,
                subject: file,
                detail: "the branch never touched it, but the merge changed it against the first parent".into(),
                excerpts: Vec::new(),
            });
            continue;
        }
        let hunks = diffs.get(file.as_str()).copied().unwrap_or(&[]);
        let readded = counts(hunks.iter().flat_map(|h| h.added.iter()));
        let mut gone = counts(hunks.iter().flat_map(|h| h.removed.iter()).filter(|l| !trivial(l)));
        for (l, n) in &readded {
            if let Some(g) = gone.get_mut(l) {
                *g = g.saturating_sub(*n);
            }
        }
        // A revert needs at least MIN_LINES removed lines; most files stop here without another git call.
        if gone.values().sum::<usize>() < MIN_LINES {
            continue;
        }
        // Git's own answer: the merged-in side is main, the branch has not changed the file since the base, and the result is exactly
        // git's clean merge of the two. Then whatever the result drops is what main itself changed (a removal, or a block moved), and
        // nothing of the branch's is lost. A result that differs from git's merge (a bad resolution) is judged as before.
        if cx.merged_cleanly(&file) && !touched_by_branch(&mut sides, git, first, base, &file)? {
            let from_main = match is_main {
                Some(known) => known,
                None => *is_main.insert(main_side(git, first, second)?),
            };
            if from_main {
                continue;
            }
        }
        // The stale-tree test: the branch's or the result's version of the file is one the first parent's history had before.
        let (second_ids, result_ids) = match &blobs {
            Some(b) => b,
            None => blobs.insert((git.blob_ids(second)?, git.blob_ids(result)?)),
        };
        // A file the branch deleted has no branch blob; if the result lacks it too there is nothing to have come back.
        let mut oids: Vec<String> = second_ids.get(&file).cloned().into_iter().collect();
        oids.extend(result_ids.get(&file).cloned());
        if oids.is_empty() {
            continue;
        }
        pending.push((file, gone, oids));
    }
    let paths: Vec<&str> = pending.iter().map(|(f, _, _)| f.as_str()).collect();
    let seen = if paths.is_empty() {
        HashSet::new()
    } else {
        history_blobs(git, first, &paths)?
    };
    for (file, gone, oids) in pending {
        if !oids.iter().any(|o| seen.contains(&(file.clone(), o.clone()))) {
            continue;
        }
        let depth = DEPTH.to_string();
        let mut args = vec!["log", "--no-merges", "-n", depth.as_str(), "--format=%x01%H", "-p"];
        args.extend(DIFF_FLAGS);
        args.extend([first, "--", file.as_str()]);
        let log = git.text(&args)?;
        for chunk in log.split('\x01').filter(|c| !c.is_empty()) {
            let sha = chunk.lines().next().unwrap_or("").trim();
            let mine: Vec<String> = parse(chunk)?
                .iter()
                .flat_map(|f| f.hunks.iter())
                .flat_map(|h| h.added.iter())
                .filter(|l| !trivial(l))
                .cloned()
                .collect();
            let back = mine.iter().filter(|l| gone.get(l.as_str()).copied().unwrap_or(0) > 0).count();
            if back >= MIN_LINES && back as f64 >= MIN_SHARE * mine.len() as f64 {
                flagged.push(Finding {
                    commit: Some(sha.to_string()),
                    kind: Kind::Backwards,
                    subject: file.clone(),
                    detail: format!(
                        "removes {back} of the {} lines commit {} added, and its blob is one the file had before (a revert of it?)",
                        mine.len(),
                        short(sha)
                    ),
                    excerpts: Vec::new(),
                });
                break;
            }
        }
    }
    Ok(flagged)
}
