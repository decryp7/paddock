//! Lines a parent deleted since the merge base that the merge result brings back (decision 408). A merge driver that keeps both sides of
//! a conflict (git's union merge) can re-add a section the target had reverted, or the old text of a line the other side corrected: git calls the merge clean, so the
//! detectors that trust git's own merge (`whole_file`, `hunks`) see nothing wrong, and the train's tree has the section back (train bm,
//! `feat/tool-publish`). This detector reads only the lines, never git's merge: a file is flagged when the result adds back at least
//! two non-trivial lines (and at least half of what there was) that a parent removed from the merge base and did not add
//! elsewhere in the file, each line counted once, lines compared by their trimmed text. The answer is `Reverted: <path>: <reason>`
//! (or `Hunks-dropped:`) in the merge message, as for a file that goes backwards ([`super::backwards`]).
//!
//! A union append (both sides added lines, the target deleted none) and a clean merge have nothing the target removed, so they pass.
//! Generated files are skipped: they are regenerated, not merged.

use super::{Ctx, Finding, Kind};
use crate::git_diff::{DIFF_FLAGS, FileDiff, parse, trivial};
use crate::trailers;
use std::collections::HashMap;

const MIN_LINES: usize = 2;

/// Non-trivial lines by trimmed text, with how often each occurs.
fn counts<'a>(lines: impl Iterator<Item = &'a String>) -> HashMap<&'a str, usize> {
    let mut m = HashMap::new();
    for l in lines.filter(|l| !trivial(l)) {
        *m.entry(l.trim()).or_insert(0) += 1;
    }
    m
}

/// `removed` less what `added` puts back: the lines a diff takes out of its file for good.
fn net_removed<'a>(removed: HashMap<&'a str, usize>, added: &HashMap<&str, usize>) -> HashMap<&'a str, usize> {
    removed
        .into_iter()
        .map(|(l, n)| (l, n.saturating_sub(added.get(l).copied().unwrap_or(0))))
        .filter(|(_, n)| *n > 0)
        .collect()
}

/// The files whose result adds back lines parent `index` removed since `base`. `to_result` is the diff from that parent to the result.
/// Both parents are asked: the lines the second one removed come back just as well (merge cc0675f344).
pub fn check(cx: &Ctx, index: usize, base: &str, to_result: &[FileDiff]) -> Result<Vec<Finding>, String> {
    let (git, first, message, generated) = (cx.git, cx.parents[index].as_str(), cx.message, cx.generated);
    let mut args = vec!["diff"];
    args.extend(DIFF_FLAGS);
    args.extend([base, first]);
    let by_target = parse(&git.text(&args)?)?;
    // For the second parent: what the first one added since the base is no way back for a line the second removed (a block main
    // moved or added is its own, the branch deleted it elsewhere); only text neither parent put there counts.
    let other_added: HashMap<String, HashMap<String, usize>> = if index > 0 {
        let mut args = vec!["diff"];
        args.extend(DIFF_FLAGS);
        args.extend([base, cx.parents[0].as_str()]);
        parse(&git.text(&args)?)?
            .iter()
            .map(|f| {
                let net = net_removed(
                    counts(f.hunks.iter().flat_map(|h| h.added.iter())),
                    &counts(f.hunks.iter().flat_map(|h| h.removed.iter())),
                );
                (f.path.clone(), net.into_iter().map(|(l, n)| (l.to_string(), n)).collect())
            })
            .collect()
    } else {
        HashMap::new()
    };
    let result_of: HashMap<&str, &FileDiff> = to_result.iter().map(|f| (f.old(), f)).collect();
    let mut out = Vec::new();
    for file in &by_target {
        let Some(change) = result_of.get(file.path.as_str()) else {
            continue;
        };
        if generated.is(&file.path)
            || trailers::path_reason(message, "Reverted", &file.path).is_some()
            || trailers::path_reason(message, "Hunks-dropped", &file.path).is_some()
        {
            continue;
        }
        let gone = net_removed(
            counts(file.hunks.iter().flat_map(|h| h.removed.iter())),
            &counts(file.hunks.iter().flat_map(|h| h.added.iter())),
        );
        let total: usize = gone.values().sum();
        if total < MIN_LINES {
            continue;
        }
        // What the result adds that the first parent lacks, less what it only moves inside the file.
        let added = net_removed(
            counts(change.hunks.iter().flat_map(|h| h.added.iter())),
            &counts(change.hunks.iter().flat_map(|h| h.removed.iter())),
        );
        let theirs = other_added.get(&file.path);
        let back: usize = gone
            .iter()
            .map(|(l, n)| {
                let put = added.get(l).copied().unwrap_or(0);
                let by_other = theirs.and_then(|t| t.get(*l)).copied().unwrap_or(0);
                (*n).min(put.saturating_sub(by_other))
            })
            .sum();
        if back >= MIN_LINES && back * 2 >= total {
            out.push(Finding {
                commit: None,
                kind: Kind::Readded,
                subject: file.path.clone(),
                detail: format!(
                    "the result brings back {back} of the {total} lines parent {} removed since the merge base (a section it reverted, kept by a merge driver?), and the message has no `Reverted: {}: <reason>`",
                    index + 1,
                    file.path
                ),
                excerpts: Vec::new(),
            });
        }
    }
    Ok(out)
}
