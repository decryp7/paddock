//! Lines the target deleted since the merge base that the merge result brings back (decision 408). A merge driver (`merge=lessons`
//! keeps both sides of a conflict, `docs/benchmarks.md`) can re-add a section the target had reverted: git calls the merge clean, so the
//! detectors that trust git's own merge (`whole_file`, `hunks`) see nothing wrong, and the train's tree has the section back (train bm,
//! `feat/tool-publish`). This detector reads only the lines, never git's merge: a file is flagged when the result adds back at least
//! two non-trivial lines (and at least half of what there was) that the first parent removed from the merge base and did not add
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
pub(super) fn counts<'a>(lines: impl Iterator<Item = &'a str>) -> HashMap<&'a str, usize> {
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

/// The files whose result adds back lines the first parent removed since `base`. `to_result` is the diff from the first parent to the
/// result.
pub fn check(cx: &Ctx, base: &str, to_result: &[FileDiff]) -> Result<Vec<Finding>, String> {
    let (git, first, message, generated) = (cx.git, cx.parents[0].as_str(), cx.message, cx.generated);
    let mut args = vec!["diff"];
    args.extend(DIFF_FLAGS);
    args.extend([base, first]);
    let by_target = parse(&git.text(&args)?)?;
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
            counts(file.hunks.iter().flat_map(|h| h.removed.iter().map(String::as_str))),
            &counts(file.hunks.iter().flat_map(|h| h.added.iter().map(String::as_str))),
        );
        let total: usize = gone.values().sum();
        if total < MIN_LINES {
            continue;
        }
        // What the result adds that the first parent lacks, less what it only moves inside the file.
        let added = net_removed(
            counts(change.hunks.iter().flat_map(|h| h.added.iter().map(String::as_str))),
            &counts(change.hunks.iter().flat_map(|h| h.removed.iter().map(String::as_str))),
        );
        let back: usize = gone.iter().map(|(l, n)| (*n).min(added.get(l).copied().unwrap_or(0))).sum();
        if back >= MIN_LINES && back * 2 >= total {
            out.push(Finding {
                commit: None,
                kind: Kind::Readded,
                subject: file.path.clone(),
                detail: format!(
                    "the result brings back {back} of the {total} lines the first parent removed since the merge base (a section it reverted, kept by a merge driver?), and the message has no `Reverted: {}: <reason>`",
                    file.path
                ),
                excerpts: Vec::new(),
            });
        }
    }
    Ok(out)
}
