//! `./dev merge intake-reverts`: a merge that brings in the revert of work its own branch had merged (blocks: decision 932 of 2026-12-23; measured over the 300 newest commits of main: 1 real loss, 0 false ones).
//!
//! The failure (train au, 2026-12-02): a branch merged `fix/pitcrew-pipe-acl` and `fix/pitcrew-client-sqos`, then merged origin/main.
//! Main held reverts of those two members (each with git's `This reverts commit <sha>` line), and git takes the newer side's revert,
//! so the branch silently lost the changes it had merged itself. Nothing in the pushed range said so.
//!
//! The push gate runs this over the pushed range (`merge check --range`, the `pre_push` row `merge-check`). For each merge `C` in the range with first
//! parent `P` and another parent `T` it asks the reader the train merge check already uses ([`super::reverted_base`]: the
//! `This reverts commit` lines read by line, a hand-made `Revert "<subject>"` by subject, a revert of a revert as a re-land, the
//! trailers of a train merge through `trailers::merge_member`) what `P..T` reverted of a merge that `P` holds. A finding is one
//! `::error::` line per lost merge: the merge `C`, the revert and the commit it undid. It stays quiet when
//!
//! - the reverted commit is none the branch holds (the reader's own test: the branch has the merge or a commit it brought in),
//! - the work came back: a commit after `T` in the range reverts the revert (`git revert <revert>`), or a later merge in the range
//!   brings in the same branch again (the re-merge).
//!
//! It blocks (decision 932 of 2026-12-23): a lost merge is an `::error::` line and exit 5; a thing it could not read (a shallow clone, a
//! revert whose target this clone lacks, a git failure) is an `::error::` that says NOT MEASURED and exit 6, never a pass (ER-33). A
//! revert that is wanted is accepted in the merge's own message, as `Hunks-dropped:` accepts a dropped hunk: a line
//! `Revert-accepted: <the revert's sha, 7 digits or more>: <why>` ([`ACCEPT_TRAILER`]).

use super::reverted_base::{look, reapplied};
use crate::git::{Git, short};
use crate::trailers::{TRAILERS_FORMAT, merge_member};
use paddock_cli::{CliError, Report};
use serde_json::json;
use std::path::Path;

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

/// The trailer a merge message carries to accept a wanted revert: `Revert-accepted: <revert sha, 7 or more digits>: <why>`, as
/// `Hunks-dropped: <path>: <why>` accepts a dropped hunk (decision 932 of 2026-12-23). The reason may not be empty.
pub const ACCEPT_TRAILER: &str = "Revert-accepted:";

/// Whether the message of `merge` accepts the revert `revert` with a reason.
fn accepted(git: &Git, merge: &str, revert: &str) -> Result<bool, String> {
    let body = git.text(&["log", "-1", "--format=%B", merge])?;
    Ok(accepts(&body, revert))
}

/// Whether `message` has a [`ACCEPT_TRAILER`] line naming `revert` (a prefix of its id, 7 digits or more) with a reason.
pub fn accepts(message: &str, revert: &str) -> bool {
    message.lines().any(|l| {
        let Some(rest) = l.trim().strip_prefix(ACCEPT_TRAILER) else {
            return false;
        };
        let Some((sha, reason)) = rest.trim().split_once(':') else {
            return false;
        };
        let sha = sha.trim();
        sha.len() >= 7 && revert.starts_with(sha) && !reason.trim().is_empty()
    })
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
                    if reapplied(git, &revert, target, &tip)? || remerged(git, merge, &tip, &branch)? || accepted(git, merge, &revert)? {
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
                "::error::merged-revert-intake: merge {} brings in {}, which reverts {} (\"{}\", {}), a merge this branch held, so the merge takes that work out. Next step: re-merge {} or reland it (`git revert {}` after the merge); if the revert is wanted, put `Revert-accepted: {}: <why>` in the merge's message.",
                short(&l.intake),
                short(&l.revert),
                short(&l.undone),
                l.subject,
                l.branch,
                l.branch,
                short(&l.revert),
                short(&l.revert),
            )
        })
        .collect();
    if !found.unread.is_empty() {
        text.push(format!(
            "::error::merged-revert-intake NOT MEASURED for: {}. Next step: name the reverted commit in the revert message (`git revert` does), or run it again.",
            found.unread.join("; ")
        ));
    }
    text
}

/// What the ranges' merges bring in: a range that cannot be read is `unread`, never clean.
pub fn read(root: &Path, ranges: &[String]) -> Intake {
    intake(&Git::new(root), ranges).unwrap_or_else(|why| Intake {
        lost: Vec::new(),
        unread: vec![why],
    })
}

/// The exit a look ends with: a lost merge is a finding, an unread one is not measured (ER-33), else `None`.
pub fn exit_of(found: &Intake) -> Option<super::Exit> {
    if !found.lost.is_empty() {
        Some(super::Exit::Findings)
    } else if !found.unread.is_empty() {
        Some(super::Exit::NotMeasured)
    } else {
        None
    }
}

/// `merge intake-reverts --range <base>..<tip>...`: exit 5 for a lost merge, 6 for a range it could not read.
pub fn command(root: Option<&Path>, ranges: &[String]) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(root)?;
    let found = read(&root, ranges);
    let mut text = lines(&found);
    if text.is_empty() {
        text.push(format!(
            "merged-revert-intake: no merge in {} brings in a revert of work its branch merged.",
            ranges.join(", ")
        ));
    }
    let item = |l: &Lost| json!({"intake": l.intake, "revert": l.revert, "undone": l.undone, "subject": l.subject, "branch": l.branch});
    let report = Report::new(
        json!({"lost": found.lost.iter().map(item).collect::<Vec<_>>(), "unread": found.unread}),
        text.join("\n"),
    );
    Ok(match exit_of(&found) {
        Some(e) => report.with_exit(e),
        None => report,
    })
}

#[cfg(test)]
mod tests {
    use super::accepts;

    /// A wanted revert is accepted by a reason line in the merge's message, as `Hunks-dropped:` is; a bare line, a short sha, another
    /// sha and an empty reason are not.
    #[test]
    fn a_reason_line_in_the_merge_message_accepts_a_wanted_revert() {
        let revert = "c24f559ac8aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        assert!(accepts("Merge x\n\nRevert-accepted: c24f559ac8: the work moved to fix/y", revert));
        assert!(accepts("Merge x\n\nRevert-accepted: c24f559: ok", revert));
        for bad in [
            "Revert-accepted: c24f559ac8",
            "Revert-accepted: c24f55: short\n",
            "Revert-accepted: deadbeef0: another commit",
            "Revert-accepted: c24f559ac8:   ",
            "no trailer",
        ] {
            assert!(!accepts(bad, revert), "{bad}");
        }
    }
}
