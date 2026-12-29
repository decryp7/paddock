//! Work that a merge loses without a word, because one of its sides had undone it: git takes the newer undo, and nothing in the merge
//! says so. `./dev merge check` asks it of every merge, whether it is given one merge, several or a range, through [`of_merge`]; it
//! blocks (decision 932 of 2026-12-23), and `./dev land` and the push row `merge-check` run that command.
//!
//! The failures: train au (2 December 2026) merged two branches, took main in, and main held reverts of both; a train whose member was
//! pulled and merged again brought nothing back (decision 407). For a merge with the parents `P` and `T` both sides are asked, by the one
//! reader [`super::reverted_base::look`]: which merge did this side undo whose work the other side holds? The work is lost, unless
//!
//! - whoever made the merge kept it: in every file that the undo changed, the result is another one than git's own ([`kept_by_hand`]);
//! - it came back: a later commit undoes the undo (`git revert <undo>`), or the branch was made anew and merged again. Merging the old
//!   commits again brings nothing back, because for git they are merged already;
//! - the undo is meant. History says so in one case for sure: the undone merge is on main, and the side that undid it isn't. Where neither
//!   side is on main, the undo is taken as meant when the undone merge stands on the first-parent line of the side that comes in: that
//!   side made the merge, and the branch undoes it. See [`meant`];
//! - somebody said so in the merge's own message, as `Hunks-dropped:` accepts a dropped hunk: `Revert-accepted: <the undo's sha, 7 digits
//!   or more>: <why>` ([`ACCEPT_TRAILER`]). It holds for the branch's later merges too.
//!
//! What it can't tell: a branch that had the undone merge only from main is refused like the branch whose work it is. And a plain commit
//! that main took back is not seen at all, because every branch holds that commit.
//!
//! What can't be read (a shallow clone, an undo whose commit this clone lacks, main when the answer hangs on it) is an `::error::` that
//! says NOT MEASURED and exit 6, never a pass (ER-33).

use super::many::main_commit;
use super::reverted_base::{LiveRevert, came_back, look};
use crate::git::{Git, short};
use crate::git_ask::Ancestry;
use paddock_cli::{CliError, Report};
use serde_json::json;
use std::path::Path;

/// One merge that loses work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lost {
    /// The merge that takes the undo in: its commit, or what it is called before it exists.
    pub intake: String,
    /// The commit that comes in: its second parent.
    pub incoming: String,
    /// The undo.
    pub revert: String,
    /// The merge it undid.
    pub undone: String,
    /// The undone merge's subject.
    pub subject: String,
    /// The branch the undone merge brought in.
    pub branch: String,
}

/// What the look found: the lost merges and what could not be read.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Intake {
    /// The merges that lose work.
    pub lost: Vec<Lost>,
    /// One line per thing that could not be read.
    pub unread: Vec<String>,
}

impl Intake {
    fn not_read(why: String) -> Intake {
        Intake {
            lost: Vec::new(),
            unread: vec![why],
        }
    }

    /// Adds what `more` found and this one doesn't hold yet.
    pub fn add(&mut self, more: Intake) {
        for l in more.lost {
            if !self.lost.contains(&l) {
                self.lost.push(l);
            }
        }
        for u in more.unread {
            if !self.unread.contains(&u) {
                self.unread.push(u);
            }
        }
    }
}

/// The merge that is asked about.
pub struct Asked<'a> {
    /// What to call it: its commit, or a text for a merge that isn't made yet.
    pub label: &'a str,
    /// Its parents, the first one first.
    pub parents: &'a [String],
    /// The merge commit, when it exists.
    pub commit: Option<&'a str>,
    /// The heads of the branches it is on: work may come back in a later commit. A head that doesn't hold the merge is left out.
    pub heads: &'a [String],
}

/// The trailer a merge message carries to accept a wanted revert: `Revert-accepted: <revert sha, 7 or more digits>: <why>`, as
/// `Hunks-dropped: <path>: <why>` accepts a dropped hunk (decision 932 of 2026-12-23). The reason may not be empty.
pub const ACCEPT_TRAILER: &str = "Revert-accepted:";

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

/// Whether the undo by `undoing` is accepted with a reason: in the message of the merge itself, or, for an undo that the branch holds
/// already, in one of the branch's own earlier merges (so that a reason is given once, and not again whenever main moves on).
fn accepted(git: &Git, asked: &Asked, undone: &LiveRevert, own: Option<(&str, &str)>) -> Result<bool, String> {
    let said = |args: &[&str]| -> Result<bool, String> {
        let text = git.text(&[&["log", "--format=%B%x01"], args].concat())?;
        Ok(text.split('\u{1}').any(|message| accepts(message, &undone.revert)))
    };
    if let Some(commit) = asked.commit
        && said(&["-1", commit])?
    {
        return Ok(true);
    }
    match own {
        Some((from, to)) => said(&[
            "--first-parent",
            "--fixed-strings",
            "--grep",
            ACCEPT_TRAILER,
            to,
            &format!("^{from}"),
        ]),
        None => Ok(false),
    }
}

/// Whether the undo is meant: the side `undoing` undid what the side `holding` holds, and not only failed to hear of it. History knows it
/// when `holding` holds the undone merge itself, not only the commits that it brought:
///
/// - `holding` is on main: main has that merge, and a branch that undoes it wants main without it;
/// - only `undoing` is on main: main took the work back, and the branch that holds it still doesn't know. Not meant;
/// - neither is: meant when `holding` comes in (`incoming`) and the undone merge stands on its first-parent line, so that it made the merge.
fn meant(git: &Git, undone: &LiveRevert, undoing: &str, holding: &str, incoming: bool) -> Result<bool, String> {
    let holds = |commit: &str, tip: &str| git.is_ancestor(commit, tip).and_then(Ancestry::known);
    if !holds(&undone.merge, holding)? {
        return Ok(false);
    }
    let main = main_commit(git)?;
    if holds(holding, &main)? {
        return Ok(true);
    }
    if !incoming || holds(undoing, &main)? {
        return Ok(false);
    }
    // The line down to the merge, the merge included: what its parents hold is left out.
    let line = git.text(&["rev-list", "--first-parent", holding, "--not", &format!("{}^@", undone.merge)])?;
    Ok(line.lines().any(|c| c.trim() == undone.merge))
}

/// Whether whoever made the merge put the undone work back in it: every file that the undo changed is in the result neither as the side
/// `undoing` has it nor as git's own merge leaves it. One file that is as git made it is enough for "no".
fn kept_by_hand(git: &Git, asked: &Asked, undone: &LiveRevert, undoing: &str) -> Result<bool, String> {
    let (Some(commit), [first, second]) = (asked.commit, asked.parents) else {
        return Ok(false);
    };
    let (auto, result, theirs) = (git.auto_merge(first, second)?, git.blob_ids(commit)?, git.blob_ids(undoing)?);
    let changed = git.changed_paths(&format!("{}^1", undone.revert), &undone.revert)?;
    Ok(!changed.is_empty()
        && changed.iter().all(|f| {
            let is = result.get(f);
            is != theirs.get(f) && (auto.conflicted.contains(f) || is != auto.blobs.get(f))
        }))
}

/// The work that one merge loses: the one judgement of every form of `merge check`.
pub fn of_merge(git: &Git, asked: &Asked) -> Intake {
    let mut out = Intake::default();
    let Some((first, incoming)) = asked.parents.split_first() else {
        return Intake::not_read(format!("{} has no parents", asked.label));
    };
    for second in incoming {
        for (undoing, holding, holder_comes_in) in [(second, first, false), (first, second, true)] {
            if let Err(why) = one_side(git, asked, (undoing, holding, holder_comes_in), second, &mut out) {
                out.unread.push(format!("{}: {why}", asked.label));
            }
        }
    }
    out
}

/// What the side `undoing` undid of the work that the side `holding` holds.
fn one_side(
    git: &Git,
    asked: &Asked,
    (undoing, holding, holder_comes_in): (&str, &str, bool),
    incoming: &str,
    out: &mut Intake,
) -> Result<(), String> {
    let (live, unread) = look(git, undoing, holding)?;
    out.unread.extend(unread.into_iter().map(|u| format!("{}: {u}", asked.label)));
    if live.is_empty() {
        return Ok(());
    }
    let mut heads: Vec<&str> = Vec::new();
    if let Some(commit) = asked.commit {
        for head in asked.heads {
            // per-item: one question for each range or checkout that was named, and only when an undo was found
            if git.is_ancestor(commit, head).and_then(Ancestry::known)? {
                heads.push(head);
            }
        }
        if heads.is_empty() {
            heads.push(commit);
        }
    } else {
        heads.extend(asked.parents.iter().map(String::as_str));
    }
    let own = holder_comes_in.then_some((holding, undoing));
    for undone in live {
        // per-item: a merge meets few live undos, most of them none
        if came_back(git, &undone, undoing, asked.commit, &heads)?
            || accepted(git, asked, &undone, own)?
            || meant(git, &undone, undoing, holding, holder_comes_in)?
            || kept_by_hand(git, asked, &undone, undoing)?
        {
            continue;
        }
        out.lost.push(Lost {
            intake: asked.commit.unwrap_or(asked.label).to_string(),
            incoming: incoming.to_string(),
            revert: undone.revert,
            undone: undone.merge,
            subject: undone.subject,
            branch: undone.branch,
        });
    }
    Ok(())
}

/// The tips of the ranges `<base>..<tip>`.
pub fn tips(git: &Git, ranges: &[String]) -> Result<Vec<String>, String> {
    ranges
        .iter()
        .map(|range| {
            let (_, tip) = range
                .split_once("..")
                .ok_or_else(|| format!("the range {range} is not <base>..<tip>"))?;
            git.known_commit(tip)
        })
        .collect()
}

/// The commands of the next step, in order, with their placeholders: the refusal is built from them, and a test runs what it prints.
const KEEP: &str = "git revert --no-edit <undo>";
const BEFORE: &str = "git switch -c <new-name> <merge>^1";
const AGAIN: &str = "git merge --no-ff -m \"Merge <incoming>\" -m \"Revert-accepted: <undo>: <why>\" <incoming>";

/// The `::error::` lines for what the look found.
pub fn lines(found: &Intake) -> Vec<String> {
    let mut text: Vec<String> = found
        .lost
        .iter()
        .map(|l| {
            let fill = |command: &str| {
                command
                    .replace("<undo>", short(&l.revert))
                    .replace("<merge>", short(&l.intake))
                    .replace("<incoming>", short(&l.incoming))
            };
            format!(
                "::error::merged-revert-intake: merge {} loses work: one side holds {} (\"{}\"), and the other side undid it in {}, so git leaves it out without a word. Next step, one of two. The work should stay: `{}` on the branch after the merge (a later commit counts here). Or it should go: say so in the merge itself. Go to the commit before it, `{}` (if `./dev land` or a trial made the merge, your branch is there already), and merge again with the reason, `{}`.",
                if l.intake.contains(' ') { l.intake.as_str() } else { short(&l.intake) },
                short(&l.undone),
                l.subject,
                short(&l.revert),
                fill(KEEP),
                fill(BEFORE),
                fill(AGAIN),
            )
        })
        .collect();
    if !found.unread.is_empty() {
        text.push(format!(
            "::error::merged-revert-intake NOT MEASURED for: {}. Next step: run `git fetch origin` and ask again; if an undo names a commit that nobody has, merge without that undo or ask its author.",
            found.unread.join("; ")
        ));
    }
    text
}

/// What the merges of the ranges lose that main lacks; a range that cannot be read is `unread`, never clean.
fn read(root: &Path, ranges: &[String]) -> Intake {
    let git = Git::new(root);
    let asked = || -> Result<Intake, String> {
        let heads = tips(&git, ranges)?;
        let mut args = vec!["rev-list", "--merges", "--parents", "--reverse"];
        args.extend(ranges.iter().map(String::as_str));
        let mut out = Intake::default();
        for line in git.text(&args)?.lines() {
            let ids: Vec<String> = line.split_whitespace().map(str::to_string).collect();
            let Some((commit, parents)) = ids.split_first() else { continue };
            // per-item: each merge has its own two sides to ask about
            out.add(of_merge(
                &git,
                &Asked {
                    label: &format!("merge {}", short(commit)),
                    parents,
                    commit: Some(commit),
                    heads: &heads,
                },
            ));
        }
        Ok(out)
    };
    asked().unwrap_or_else(Intake::not_read)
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

/// The step of the single-merge form and of a branch that is asked before it is merged.
pub(super) fn step(git: &Git, merge: &super::Merge) -> Option<super::generator_step::Step> {
    let found = match git.commit_id("HEAD") {
        Ok(head) => of_merge(git, &merge.asked(head.as_slice())),
        Err(why) => Intake::not_read(format!("{}: {why}", merge.label)),
    };
    let exit = exit_of(&found)?;
    Some(super::generator_step::Step {
        text: lines(&found),
        data: data(&found),
        exit,
    })
}

fn data(found: &Intake) -> serde_json::Value {
    let item = |l: &Lost| json!({"intake": l.intake, "revert": l.revert, "undone": l.undone, "subject": l.subject, "branch": l.branch});
    json!({"lost": found.lost.iter().map(item).collect::<Vec<_>>(), "unread": found.unread})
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
    let report = Report::new(data(&found), text.join("\n"));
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
