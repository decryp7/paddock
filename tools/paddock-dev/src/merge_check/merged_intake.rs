//! `./dev merge intake-reverts`: a merge that brings in the revert of work its own branch had merged (report-only, ER-41).
//!
//! The failure (train au, 2026-12-02): a branch merged `fix/pitcrew-pipe-acl` and `fix/pitcrew-client-sqos`, then merged origin/main.
//! Main held reverts of those two members (each with git's `This reverts commit <sha>` line), and git takes the newer side's revert,
//! so the branch silently lost the changes it had merged itself. Nothing in the pushed range said so.
//!
//! The push gate runs this over the pushed range (`pre_push` row `merged-revert-intake`). For each merge `C` in the range with first
//! parent `P` and another parent `T` it asks the reader the train merge check already uses ([`super::reverted_base`]: the
//! `This reverts commit` lines read by line, a hand-made `Revert "<subject>"` by subject, a revert of a revert as a re-land, the
//! trailers of a train merge through `trailers::merge_member`) what `P..T` reverted of a merge that `P` holds. A finding is one
//! `::warning::` line per lost merge: the merge `C`, the revert and the commit it undid. It stays quiet when
//!
//! - the reverted commit is none the branch holds (the reader's own test: the branch has the merge or a commit it brought in),
//! - the work came back: a commit after `T` in the range reverts the revert (`git revert <revert>`), or a later merge in the range
//!   brings in the same branch again (the re-merge).
//!
//! Report-only until its first green run on the real tree is recorded here, by run id, in the same change that makes the row block
//! ([`REVIEW_BY`]: flip the row to blocking or delete it). A thing it could not read (a shallow clone, a revert whose target this clone
//! lacks, a git failure) is a `::warning::` that says NOT MEASURED, never a pass (ER-33). The exit is 0 either way.

use super::reverted_base::{look, reapplied};
use crate::git::{Git, short};
use crate::trailers::{TRAILERS_FORMAT, merge_member};
use paddock_cli::{CliError, Report};
use serde_json::json;
use std::path::Path;

/// The review date of the report-only phase (ER-41): by then the row blocks, or it is deleted.
pub const REVIEW_BY: &str = "2026-12-16";

/// One lost merge.
#[derive(Debug, PartialEq, Eq)]
pub struct Lost {
    /// The merge in the range that takes the revert in.
    pub intake: String,
    /// The revert commit.
    pub revert: String,
    /// The merge it undid, which the branch held.
    pub undone: String,
    /// The undone merge's subject.
    pub subject: String,
    /// The branch the undone merge brought in.
    pub branch: String,
}

/// What the look found over the ranges: the lost merges and what could not be read.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Intake {
    /// The merges whose work a revert of the new side took out.
    pub lost: Vec<Lost>,
    /// One line per thing that could not be read.
    pub unread: Vec<String>,
}

/// The merges of each `<base>..<tip>` range: a merge `C` with parents `P T...`, as `(C, P, T..., tip)`.
fn merges(git: &Git, range: &str) -> Result<Vec<(Vec<String>, String)>, String> {
    let (_, tip) = range
        .split_once("..")
        .ok_or_else(|| format!("the range {range} is not <base>..<tip>"))?;
    let log = git.text(&["rev-list", "--merges", "--parents", "--reverse", range])?;
    Ok(log
        .lines()
        .map(|l| l.split_whitespace().map(str::to_string).collect::<Vec<_>>())
        .filter(|ids| ids.len() > 2)
        .map(|ids| (ids, tip.to_string()))
        .collect())
}

/// Whether a merge after `intake` in `intake..tip` brings in `branch` again (the re-merge), by the one reader of a merge's member.
fn remerged(git: &Git, intake: &str, tip: &str, branch: &str) -> Result<bool, String> {
    let log = git.text(&[
        "log",
        "--merges",
        &format!("--format=%s%x00{TRAILERS_FORMAT}%x01"),
        &format!("{intake}..{tip}"),
    ])?;
    Ok(log.split('\u{1}').filter(|r| !r.trim().is_empty()).any(|rec| {
        let (subject, block) = rec.trim_start().split_once('\0').unwrap_or((rec, ""));
        merge_member(subject.trim(), block).branch == branch
    }))
}

/// The lost merges of the merges in `ranges` (each `<base>..<tip>`).
pub fn intake(git: &Git, ranges: &[String]) -> Result<Intake, String> {
    if git.is_shallow()? {
        return Err("this clone is shallow, so the history that shows a revert may be missing (run `git fetch --unshallow`)".into());
    }
    let mut out = Intake::default();
    for range in ranges {
        for (ids, tip) in merges(git, range)? {
            let (merge, first) = (&ids[0], &ids[1]);
            for target in &ids[2..] {
                // per-item: the reader judges one (member, target) pair, the sides of one merge; a range holds few merges
                let (live, unresolved) = look(git, target, first)?;
                out.unread
                    .extend(unresolved.into_iter().map(|u| format!("merge {}: {u}", short(merge))));
                for (undone, revert, subject, branch) in live {
                    if reapplied(git, &revert, target, &tip)? || remerged(git, merge, &tip, &branch)? {
                        continue;
                    }
                    out.lost.push(Lost {
                        intake: merge.clone(),
                        revert,
                        undone,
                        subject,
                        branch,
                    });
                }
            }
        }
    }
    Ok(out)
}

/// The `::warning::` lines for what the look found.
pub fn lines(found: &Intake) -> Vec<String> {
    let mut text: Vec<String> = found
        .lost
        .iter()
        .map(|l| {
            format!(
                "::warning::merged-revert-intake: merge {} brings in {}, which reverts {} (\"{}\", {}), a merge this branch held, so the merge takes that work out. Next step: re-merge {} or reland it (`git revert {}` after the merge); this check is report-only.",
                short(&l.intake),
                short(&l.revert),
                short(&l.undone),
                l.subject,
                l.branch,
                l.branch,
                short(&l.revert),
            )
        })
        .collect();
    if !found.unread.is_empty() {
        text.push(format!(
            "::warning::merged-revert-intake NOT MEASURED for: {}. Next step: name the reverted commit in the revert message (`git revert` does), or run it again; this check is report-only.",
            found.unread.join("; ")
        ));
    }
    text
}

/// `merge intake-reverts --range <base>..<tip>...`: report-only, exit 0.
pub fn command(root: Option<&Path>, ranges: &[String]) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(root)?;
    let git = Git::new(&root);
    let found = intake(&git, ranges).unwrap_or_else(|why| Intake {
        lost: Vec::new(),
        unread: vec![why],
    });
    let mut text = lines(&found);
    if text.is_empty() {
        text.push(format!(
            "merged-revert-intake: no merge in {} brings in a revert of work its branch merged.",
            ranges.join(", ")
        ));
    }
    let item = |l: &Lost| json!({"intake": l.intake, "revert": l.revert, "undone": l.undone, "subject": l.subject, "branch": l.branch});
    Ok(Report::new(
        json!({"lost": found.lost.iter().map(item).collect::<Vec<_>>(), "unread": found.unread, "review_by": REVIEW_BY}),
        text.join("\n"),
    ))
}
