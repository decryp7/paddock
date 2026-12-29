//! The one reader of "this side undid a merge whose work the other side holds": the undos in `member..target` that take out a merge.
//! [`super::merged_intake`] asks it for both sides of a merge and judges what it finds.
//!
//! - `This reverts commit <sha>` (the line `git revert` writes, also for `git revert -m` of a merge; a full or abbreviated sha);
//! - a revert without that line, `Revert "<subject>"` (a hand-made pull-out): the commit whose subject is exactly `<subject>`
//!   (the newest one before it) is the undone one; if none can be found it is said as not read, never silence (ER-33).
//!
//! An undo that is itself undone (however deep) is not live, and neither is one after which the work came in anew ([`brings_anew`]).
//! A live undo counts when the member holds a commit of the undone work. An undone commit that is not a merge says nothing: every
//! branch holds such a commit, so history can't tell whether its loss is meant.

use crate::git::{Git, short};
use crate::trailers::{self, TRAILERS_FORMAT, merge_member};
use std::collections::{HashMap, HashSet};

/// The commit names a message reverts, from git's own line `This reverts commit <hex>` (7 to 64 hex digits, as written).
pub(crate) fn trailer_targets(message: &str) -> Vec<String> {
    const KEY: &str = "This reverts commit ";
    message
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix(KEY))
        .map(|rest| rest.chars().take_while(char::is_ascii_hexdigit).collect::<String>())
        .filter(|h| (7..=64).contains(&h.len()))
        .collect()
}

/// The subject a hand-made pull-out names: `Revert "<s>"` on the first line, for a message that has no trailer.
fn subject_target(message: &str) -> Option<String> {
    if !trailer_targets(message).is_empty() {
        return None;
    }
    let first = message.lines().next()?.trim();
    let s = first.strip_prefix("Revert \"")?.strip_suffix('"')?;
    (!s.is_empty()).then(|| s.to_string())
}

/// The branch a hand-made pull-out names in its subject, `revert: pull <branch> from <train>` (what an integrator writes when a train
/// takes a member out again, user decision 407): the first line only, and only for a message with no `This reverts commit` line.
pub(crate) fn pull_subject_branch(message: &str) -> Option<String> {
    if !trailer_targets(message).is_empty() {
        return None;
    }
    let first = message.lines().next()?.trim();
    let rest = first.strip_prefix("revert: pull ")?;
    let (name, _) = rest.split_once(" from ")?;
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// The newest merge on the first-parent line before `from` that brought in `branch` (its `Paddock-Member`, else its subject): the merge a
/// `revert: pull <branch> from ...` took out.
fn pulled_merge(git: &Git, from: &str, branch: &str) -> Result<Option<String>, String> {
    let log = git.text(&[
        "log",
        "--first-parent",
        "--merges",
        &format!("--format=%H%x00%s%x00{TRAILERS_FORMAT}%x01"),
        &format!("{from}^"),
    ])?;
    for rec in log.split('\u{1}') {
        let mut f = rec.trim_start().splitn(3, '\0');
        let (Some(sha), Some(subject), Some(block)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        if merge_member(subject, block).branch == branch {
            return Ok(Some(sha.to_string()));
        }
    }
    Ok(None)
}

/// The commits whose revert is still in force: `(reverted, reverter)` from `edges`, `(reverter, reverted)` pairs of full shas.
/// A commit is reverted when some reverter of it is itself not reverted; so a revert-of-revert re-lands the work, however deep the
/// chain. The walk is by memo; a cycle (impossible in a real history) counts as not reverted.
fn live_reverts(edges: &[(String, String)]) -> Vec<(String, String)> {
    let mut reverters: HashMap<&str, Vec<&str>> = HashMap::new();
    for (reverter, reverted) in edges {
        reverters.entry(reverted).or_default().push(reverter);
    }
    fn reverted<'a>(
        sha: &'a str,
        rs: &HashMap<&'a str, Vec<&'a str>>,
        memo: &mut HashMap<&'a str, bool>,
        open: &mut HashSet<&'a str>,
    ) -> bool {
        if let Some(v) = memo.get(sha) {
            return *v;
        }
        if !open.insert(sha) {
            return false;
        }
        let undone = rs.get(sha).is_some_and(|v| v.iter().any(|r| !reverted(r, rs, memo, open)));
        open.remove(sha);
        memo.insert(sha, undone);
        undone
    }
    let mut memo = HashMap::new();
    let mut targets: Vec<&str> = reverters.keys().copied().collect();
    targets.sort_unstable();
    let mut out = Vec::new();
    for t in targets {
        if reverted(t, &reverters, &mut memo, &mut HashSet::new())
            && let Some(r) = reverters[t]
                .iter()
                .find(|r| !reverted(r, &reverters, &mut memo, &mut HashSet::new()))
        {
            out.push((t.to_string(), r.to_string()));
        }
    }
    out
}

/// One commit, as [`log`] reads it.
struct Commit {
    sha: String,
    parents: Vec<String>,
    message: String,
    /// The trailer block git read from the message ([`TRAILERS_FORMAT`]).
    trailers: String,
}

/// The full commit id `name` stands for (a full or abbreviated sha), `None` when this clone has no such commit; any other git
/// failure is an error, never "absent" (ER-33).
pub(super) fn resolve(git: &Git, name: &str) -> Result<Option<String>, String> {
    git.commit_id(name)
}

/// The newest commit before `from` whose subject is exactly `subject` (and is not `from`). Newest is the right pick while a
/// subject repeats: a branch merged more than once gets the same merge subject each time, and a revert that names a subject
/// reverts the merge that was in force when it was made, which is the newest one before it. An older merge of the same branch
/// that the member holds is still found, because every live revert in `member..target` is judged on its own.
fn by_subject(git: &Git, from: &str, subject: &str) -> Result<Option<String>, String> {
    let log = git.text(&["log", "--format=%H%x00%s", "--fixed-strings", "--grep", subject, from])?;
    Ok(log
        .lines()
        .filter_map(|l| l.split_once('\0'))
        .find(|(sha, s)| *sha != from && s.trim() == subject)
        .map(|(sha, _)| sha.to_string()))
}

/// A commit's subject and the member its trailers (or, for a merge made by hand, its subject) name: one read, one reader
/// ([`merge_member`]).
pub(super) fn subject_and_member(git: &Git, sha: &str) -> Result<(String, trailers::MergeMember), String> {
    let (subject, block) = subject_and_trailers(git, sha)?;
    let member = merge_member(&subject, &block);
    Ok((subject, member))
}

fn subject_and_trailers(git: &Git, sha: &str) -> Result<(String, String), String> {
    let out = git.text(&["show", "-s", &format!("--format=%s%x00{TRAILERS_FORMAT}"), sha])?;
    let (subject, block) = out.split_once('\0').unwrap_or((out.as_str(), ""));
    Ok((subject.trim().to_string(), block.to_string()))
}

/// What a merge brought in, and where to.
struct Work {
    /// The parent that was there before: what an undo of the merge goes back to.
    kept: String,
    /// The parent that came in.
    side: String,
    /// The branch that came in.
    branch: String,
}

/// What the merge with these `parents`, `subject` and `trailers` brought in. `kept` is the parent that an undo of it went back to, when
/// git's line names one (`git revert -m`). Otherwise it is the first, except for a merge of main into a branch, the way `./dev land`
/// makes them: there the branch came in, and main was there before.
fn work_of(parents: &[String], subject: &str, trailers: &str, kept: Option<&str>) -> Option<Work> {
    let [first, second] = parents else { return None };
    let named = merge_member(subject, trailers).branch;
    let into = subject
        .rsplit_once(" into ")
        .filter(|_| matches!(named.as_str(), "main" | "origin/main"))
        .map(|(_, branch)| branch.trim().to_string());
    let (kept, side, branch) = match (into, kept) {
        (Some(branch), None) => (second, first, branch),
        (Some(branch), Some(k)) if k == second => (second, first, branch),
        (None, Some(k)) if k == second => (second, first, named),
        _ => (first, second, named),
    };
    Some(Work {
        kept: kept.clone(),
        side: side.clone(),
        branch,
    })
}

/// The parent that the undo of `merge` with this `message` went back to: git's `This reverts commit <merge>, reversing changes made to
/// <parent>` (the line is wrapped, so the words are read, not the lines).
fn went_back_to<'p>(message: &str, merge: &str, parents: &'p [String]) -> Option<&'p str> {
    let words = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let named = words.split("This reverts commit ").skip(1).find_map(|rest| {
        let (undone, rest) = rest.split_once(", reversing changes made to ")?;
        (undone.len() >= 7 && merge.starts_with(undone)).then(|| rest.chars().take_while(char::is_ascii_hexdigit).collect::<String>())
    })?;
    parents
        .iter()
        .find(|p| named.len() >= 7 && p.starts_with(&named))
        .map(String::as_str)
}

/// Whether `tip` holds `merge` or any commit it brought in (the commits of `merge` that `kept` lacks).
fn holds(git: &Git, merge: &str, kept: &str, tip: &str) -> Result<bool, String> {
    let count = |not_tip: bool| -> Result<usize, String> {
        let mut args = vec!["rev-list", "--count", merge, "--not", kept];
        if not_tip {
            args.push(tip);
        }
        git.text(&args)?
            .trim()
            .parse()
            .map_err(|e| format!("git rev-list --count printed no number: {e}"))
    };
    // The commits of the merge that `tip` lacks are fewer than the merge's own: `tip` holds some of them.
    Ok(count(true)? < count(false)?)
}

/// A live undo of a merge whose work the member holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LiveRevert {
    /// The undone merge.
    pub merge: String,
    /// The undo.
    pub revert: String,
    /// The undone merge's subject.
    pub subject: String,
    /// The branch the undone merge brought in.
    pub branch: String,
    /// The parent of the merge that the undo went back to.
    pub kept: String,
}

/// The live undos of merges that `member` holds, oldest undo first: what `merge sync-member` lists.
pub(super) fn live_for_member(git: &Git, target: &str, member: &str) -> Result<Vec<LiveRevert>, String> {
    look(git, target, member).map(|(live, _)| live)
}

/// The merges in `commits` (`git log` arguments that name them) that bring the work of `undone` in anew: a merge of the branch of that
/// name whose side holds none of the undone commits, so it was made anew and git takes all of it. A merge of the same old commits brings
/// back nothing: for git they are merged already.
fn brings_anew(git: &Git, undone: &LiveRevert, merges: &[Commit]) -> Result<bool, String> {
    for c in merges {
        let subject = c.message.lines().next().unwrap_or("");
        let Some(work) = work_of(&c.parents, subject, &c.trailers, None) else {
            continue;
        };
        // per-item: asked only for a merge of the same branch after its undo, of which there are few
        if c.sha != undone.merge && work.branch == undone.branch && !holds(git, &undone.merge, &undone.kept, &work.side)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the work of `undone` is back in one of `heads`, by a commit that `before` lacks: an undo of the undo that nothing undid
/// again, or, among the merges after `merge`, one that brings the work in anew.
pub(super) fn came_back(git: &Git, undone: &LiveRevert, before: &str, merge: Option<&str>, heads: &[&str]) -> Result<bool, String> {
    if reapplied_in(git, &undone.revert, before, heads)? {
        return Ok(true);
    }
    let Some(merge) = merge else { return Ok(false) };
    brings_anew(git, undone, &log(git, &[&["--merges"], heads, &[&format!("^{merge}")]].concat())?)
}

/// Whether a commit in `after..head` re-applies `revert` (git's `This reverts commit <revert>`: the `git revert <revert>` that
/// `merge sync-member` tells the author to run). The one reader of "already re-applied" for `sync-member` and the intake warning.
pub(super) fn reapplied(git: &Git, revert: &str, after: &str, head: &str) -> Result<bool, String> {
    reapplied_in(git, revert, after, &[head])
}

fn reapplied_in(git: &Git, revert: &str, after: &str, heads: &[&str]) -> Result<bool, String> {
    let (says, not) = (format!("This reverts commit {revert}"), format!("^{after}"));
    let hits = git.text(&[&["log", "--format=%H", "--fixed-strings", "--grep", &says], heads, &[&not]].concat())?;
    for hit in hits.lines() {
        // per-item: one question for each undo of an undo, of which there are few; it ends, since a commit is undone only by a later one
        if !reapplied_in(git, hit.trim(), after, heads)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The commits that `git log` lists for `revs`, newest first.
fn log(git: &Git, revs: &[&str]) -> Result<Vec<Commit>, String> {
    let format = format!("--format=%H%x00%P%x00{TRAILERS_FORMAT}%x00%B%x01");
    let text = git.text(&[&["log", &format], revs].concat())?;
    Ok(text
        .split('\u{1}')
        .filter_map(|rec| {
            let mut f = rec.trim_start().splitn(4, '\0');
            let (sha, parents, block, body) = (f.next()?, f.next()?, f.next()?, f.next()?);
            Some(Commit {
                sha: sha.to_string(),
                parents: parents.split_whitespace().map(str::to_string).collect(),
                message: body.to_string(),
                trailers: block.to_string(),
            })
        })
        .collect())
}

/// The live undos in `member..target` of merges whose work `member` holds, oldest undo first, and the undos that could not be read (what
/// they undid is not in this clone): a caller has to say those (ER-33).
pub(super) fn look(git: &Git, target: &str, member: &str) -> Result<(Vec<LiveRevert>, Vec<String>), String> {
    if git.is_shallow()? {
        return Err("this clone is shallow, so the history that shows a revert may be missing (run `git fetch --unshallow`)".into());
    }
    let commits = log(git, &[&format!("{member}..{target}")])?;
    let mut edges = Vec::new();
    let mut unresolved = Vec::new();
    for c in &commits {
        for name in trailer_targets(&c.message) {
            match resolve(git, &name)? {
                Some(full) => edges.push((c.sha.clone(), full)),
                None => unresolved.push(format!("{} reverts {name}, which this clone does not have", short(&c.sha))),
            }
        }
        if let Some(s) = subject_target(&c.message) {
            match by_subject(git, &c.sha, &s)? {
                Some(full) => edges.push((c.sha.clone(), full)),
                None => unresolved.push(format!("{} reverts \"{s}\", and no commit has exactly that subject", short(&c.sha))),
            }
        }
    }
    for c in &commits {
        if let Some(name) = pull_subject_branch(&c.message) {
            match pulled_merge(git, &c.sha, &name)? {
                Some(full) => edges.push((c.sha.clone(), full)),
                None => unresolved.push(format!(
                    "{} pulls {name}, and no merge of it is on the line before it",
                    short(&c.sha)
                )),
            }
        }
    }
    let position: HashMap<&str, usize> = commits.iter().enumerate().map(|(i, c)| (c.sha.as_str(), i)).collect();
    let mut found = Vec::new();
    // In the order the undos were made, not by sha: the output order is the history's order.
    let mut live = live_reverts(&edges);
    live.sort_by_key(|(_, revert)| std::cmp::Reverse(position.get(revert.as_str()).copied().unwrap_or(usize::MAX)));
    for (merge, revert) in live {
        let Some(&at) = position.get(revert.as_str()) else { continue };
        let line = git.text(&["rev-list", "--parents", "-n", "1", &merge])?;
        let parents: Vec<String> = line.split_whitespace().skip(1).map(str::to_string).collect();
        if parents.len() < 2 {
            continue; // not a merge: nothing was brought in
        }
        let (subject, block) = subject_and_trailers(git, &merge)?;
        let kept = went_back_to(&commits[at].message, &merge, &parents);
        let Some(work) = work_of(&parents, &subject, &block, kept) else {
            unresolved.push(format!(
                "{} undoes {}, a merge of more than two parents",
                short(&revert),
                short(&merge)
            ));
            continue;
        };
        let undone = LiveRevert {
            merge,
            revert,
            subject,
            branch: work.branch,
            kept: work.kept,
        };
        if holds(git, &undone.merge, &undone.kept, member)? && !brings_anew(git, &undone, &commits[..at])? {
            found.push(undone);
        }
    }
    Ok((found, unresolved))
}

/// The live reverts of merges of the member's own branch that a plain merge of it would leave in force: the member's commits are
/// already part of the train through the reverted merge, so the merge brings nothing back and the work stays out without a word
/// (train bq: `feat/e2e-prod-build-all` kept 684 reverted lines). `(merge, revert, merge subject, branch)` for each one that the member
/// has not re-applied (`This reverts commit <revert>` in `target..member`) and that `named` (the `Paddock-Reland` trailers or the
/// `--reland` values, full shas) does not carry. A member that only holds another branch's reverted merge stays a warning.
pub(super) fn own_open(git: &Git, target: &str, member: &str, member_name: &str, named: &[String]) -> Result<Vec<LiveRevert>, String> {
    let mut open = Vec::new();
    for r in look(git, target, member)?.0 {
        if !super::sync_member::is_own(&r.branch, member_name) {
            continue;
        }
        let mut carried = false;
        for n in named {
            carried |= resolve(git, n)?.as_deref() == Some(r.revert.as_str());
        }
        if carried {
            continue;
        }
        if !reapplied(git, &r.revert, target, member)? {
            open.push(r);
        }
    }
    Ok(open)
}

/// The one error line for the reverts [`own_open`] found: what happened, the revert, and the two ways out.
pub(super) fn own_open_line(label: &str, member_name: &str, open: &[LiveRevert]) -> String {
    let list = |f: fn(&LiveRevert) -> &str| open.iter().map(|r| short(f(r))).collect::<Vec<_>>().join(", ");
    let first = open.first().map_or("", |r| short(&r.revert));
    format!(
        "::error::{label}: {member_name} was merged into the train and then reverted (merge {}; revert {}), so a plain merge of it brings back nothing \
and the work stays out. Next step: re-apply the revert in the member (`git revert {first}` on {member_name}, merge the train first), push, \
then run `./dev merge member {member_name} --reland {first}`; or name it on a merge made by hand with a `Paddock-Reland: {first}` trailer.",
        list(|r| &r.merge),
        list(|r| &r.revert),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "a111111111111111111111111111111111111111";

    fn revert_of(sha: &str) -> String {
        format!("Revert \"x\"\n\nThis reverts commit {sha}, reversing\nchanges made to {A}.\n")
    }

    fn edge(reverter: &str, reverted: &str) -> (String, String) {
        (reverter.to_string(), reverted.to_string())
    }

    #[test]
    fn a_pull_subject_names_the_branch_and_only_without_the_trailer() {
        assert_eq!(
            pull_subject_branch("revert: pull chore/x from train bl\n\nwhy").as_deref(),
            Some("chore/x")
        );
        assert_eq!(pull_subject_branch("revert: pull chore/x"), None, "no train named");
        assert_eq!(pull_subject_branch("revert: something else from a"), None);
        assert_eq!(
            pull_subject_branch("revert: pull chore/x from t\n\nThis reverts commit abcdef1234567."),
            None,
            "git's own line wins"
        );
    }

    #[test]
    fn the_trailer_is_read_not_the_subject_and_short_shas_and_indents_count() {
        assert_eq!(trailer_targets(&revert_of(A)), vec![A.to_string()]);
        assert_eq!(
            trailer_targets("Revert \"x\"\n\n  This reverts commit abc1234, reversing\n"),
            vec!["abc1234".to_string()]
        );
        assert!(trailer_targets("Revert \"x\"\n\nbecause").is_empty());
        assert!(
            trailer_targets("This reverts commit abc12").is_empty(),
            "too short to name a commit"
        );
    }

    #[test]
    fn a_subject_pull_out_is_read_only_without_the_trailer() {
        assert_eq!(
            subject_target("Revert \"chore: merge x\"\n\nwhy").as_deref(),
            Some("chore: merge x")
        );
        assert_eq!(subject_target("Revert \"Revert \"y\"\""), Some("Revert \"y\"".to_string()));
        assert_eq!(subject_target(&revert_of(A)), None);
        assert_eq!(subject_target("fix: revert the thing"), None);
    }

    #[test]
    fn a_revert_is_live_until_it_is_reverted_and_the_chain_may_be_deep() {
        let (r1, r2, r3) = ("c333", "d444", "e555");
        assert_eq!(live_reverts(&[edge(r1, A)]), vec![edge(A, r1)]);
        assert!(
            live_reverts(&[edge(r1, A), edge(r2, r1)]).iter().all(|(t, _)| t != A),
            "a revert-of-revert re-lands the work"
        );
        assert_eq!(
            live_reverts(&[edge(r1, A), edge(r2, r1), edge(r3, r2)]),
            vec![edge(A, r1), edge(r2, r3)]
        );
    }
}
