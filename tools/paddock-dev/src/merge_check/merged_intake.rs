//! Work that a merge loses without a word, because one of its sides had undone it: git takes the newer undo, and nothing in the merge
//! says so. `./dev merge check` asks it of every merge, whether it is given one merge, several or a range, through [`of_merge`]; it
//! blocks (decision 932 of 2026-12-23), and `./dev land` and the push row `merge-check` run that command.
//!
//! The failures: train au (2 December 2026) merged two branches, took main in, and main held reverts of both; a train whose member was
//! pulled and merged again brought nothing back (decision 407). Both sides of a merge are asked, by the one reader
//! [`super::reverted_base::look`]: which merge did this side undo whose work the other side holds? Then two questions, each with one place:
//!
//! 1. **Is the work there?** The files of the merge's result answer it ([`super::undone_work`]). It may also be back in a later commit; then
//!    every branch that was asked about and holds this merge has to have it ([`back_later`]).
//! 2. **If not, was the undo meant for this result?** Somebody said so ([`accepted`]), as `Hunks-dropped:` accepts a dropped hunk:
//!    `Revert-accepted: <the undo's sha, 7 digits or more>: <why>` in the merge's own message ([`ACCEPT_TRAILER`]), which holds for the branch's
//!    later merges too. Or history says so ([`meant`]).
//!
//! What it can't tell: a branch that had the undone merge only from main is refused like the branch whose work it is. And a plain commit
//! that main took back is not seen at all, because every branch holds that commit.
//!
//! What can't be read (a shallow clone, an undo whose commit this clone lacks, main when the answer hangs on it) is an `::error::` that
//! says NOT MEASURED and exit 6, never a pass (ER-33). `Revert-accepted` answers an undo that can't be read too.

use super::many::main_commit;
use super::reverted_base::{LiveRevert, look};
use super::undone_work::{Lacks, lacks};
use crate::git::{Git, short};
use crate::git_ask::Ancestry;
use serde_json::json;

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
    /// Where the result lacks the work; empty when there is no result, because the merge conflicts.
    pub lacks: Vec<Lacks>,
    /// Where the way out starts.
    pub from: Start,
}

/// Where somebody stands who makes the merge again: on `at`, taking `other` in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    /// The commit to stand on: the side that isn't main's.
    pub at: String,
    /// The commit to take in.
    pub other: String,
}

/// Something that could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    /// The merge that was asked about, and what is not known.
    pub what: String,
    /// The undo that can't be read, and where the way out starts; `None` when it is something else.
    pub undo: Option<(String, Start)>,
}

/// What the look found: the lost merges and what could not be read.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Intake {
    /// The merges that lose work.
    pub lost: Vec<Lost>,
    /// What could not be read.
    pub unread: Vec<Unread>,
}

impl Intake {
    fn not_read(why: String) -> Intake {
        Intake {
            lost: Vec::new(),
            unread: vec![Unread { what: why, undo: None }],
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
    /// The files it has: the commit's, or what git makes of it. `None` when it conflicts.
    pub tree: Option<&'a str>,
    /// The heads of the branches that are asked about: work may come back in a later commit. A head that doesn't hold the merge says nothing.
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

/// Whether `undo` is accepted with a reason: in the message of the merge itself, or in one of the merges that the branch `undoing` made before
/// and that `holding` lacks (so that a reason is given once, and not again whenever main moves on). A landing puts a branch's own merges on
/// main's line, so what is said there was said for that branch: it doesn't count when `undoing` is on main.
fn accepted(git: &Git, asked: &Asked, undo: &str, undoing: &str, holding: &str) -> Result<bool, String> {
    let said = |args: &[&str]| -> Result<bool, String> {
        let text = git.text(&[&["log", "--format=%B%x01"], args].concat())?;
        Ok(text.split('\u{1}').any(|message| accepts(message, undo)))
    };
    if let Some(commit) = asked.commit
        && said(&["-1", commit])?
    {
        return Ok(true);
    }
    let not = format!("^{holding}");
    let before = [
        "--first-parent",
        "--merges",
        "--fixed-strings",
        "--grep",
        ACCEPT_TRAILER,
        undoing,
        &not,
    ];
    Ok(said(&before)? && !on_main(git, undoing)?)
}

/// Whether `commit` is on origin's main.
fn on_main(git: &Git, commit: &str) -> Result<bool, String> {
    git.is_ancestor(commit, &main_commit(git)?).and_then(Ancestry::known)
}

/// Whether the undo is meant for this result, by what history knows of the UNDO and the merge that it undid. `holding` has to hold that
/// merge, and not only the commits that it brought: otherwise the undo is about another merge. The first answer counts:
///
/// 1. `holding` is on main: meant. A branch that undoes what main has wants main without it.
/// 2. The undo is on main: not meant. Main took the work back, and whoever still holds it doesn't know.
/// 3. The undone merge is on main: meant. Somebody undid a landing, and main doesn't have that undo yet.
/// 4. Main knows neither. Meant when `holding` comes in (`incoming`) and the undone merge stands on its first-parent line: that side made the
///    merge, and the branch undoes it.
fn meant(git: &Git, undone: &LiveRevert, holding: &str, incoming: bool) -> Result<bool, String> {
    if !git.is_ancestor(&undone.merge, holding).and_then(Ancestry::known)? {
        return Ok(false);
    }
    if on_main(git, holding)? {
        return Ok(true);
    }
    if on_main(git, &undone.revert)? {
        return Ok(false);
    }
    if on_main(git, &undone.merge)? {
        return Ok(true);
    }
    if !incoming {
        return Ok(false);
    }
    // The line down to the merge, the merge included: what its parents hold is left out.
    let line = git.text(&["rev-list", "--first-parent", holding, "--not", &format!("{}^@", undone.merge)])?;
    Ok(line.lines().any(|c| c.trim() == undone.merge))
}

/// Whether the work is back after the merge: at every one of the heads that hold it, and there is one. At a head the work is back when
/// nothing in its history undoes the merge any more, or when its files have it.
fn back_later(git: &Git, asked: &Asked, undone: &LiveRevert, holding: &str) -> Result<bool, String> {
    let Some(commit) = asked.commit else { return Ok(false) };
    let mut back = false;
    for head in asked.heads {
        // per-item: a few questions for each range or checkout that was named, and only when work is missing
        if head == commit {
            return Ok(false);
        }
        if !git.is_ancestor(commit, head).and_then(Ancestry::known)? {
            continue;
        }
        let (live, unread) = look(git, head, holding)?;
        let undone_still = !unread.is_empty() || live.iter().any(|l| l.merge == undone.merge);
        if undone_still && !lacks(git, &undone.revert, head)?.is_empty() {
            return Ok(false);
        }
        back = true;
    }
    Ok(back)
}

/// Where the way out starts: on the side that isn't main's, which is the branch. Without main known it is the first parent.
fn start(git: &Git, first: &str, incoming: &str) -> Start {
    // conformance: dropped-error — it only chooses which of two right ways the text prints; what hangs on main is asked in `meant`, and said there
    let into_main = on_main(git, first) == Ok(true);
    let (at, other) = if into_main { (incoming, first) } else { (first, incoming) };
    Start {
        at: at.to_string(),
        other: other.to_string(),
    }
}

/// The work that one merge loses: the one judgement of every form of `merge check`.
pub fn of_merge(git: &Git, asked: &Asked) -> Intake {
    let mut out = Intake::default();
    let Some((first, incoming)) = asked.parents.split_first() else {
        return Intake::not_read(format!("{} has no parents", asked.label));
    };
    for second in incoming {
        for (undoing, holding, holder_comes_in) in [(second, first, false), (first, second, true)] {
            if let Err(why) = one_side(git, asked, (undoing, holding, holder_comes_in), (first, second), &mut out) {
                out.add(Intake::not_read(format!("{}: {why}", asked.label)));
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
    (first, incoming): (&str, &str),
    out: &mut Intake,
) -> Result<(), String> {
    let (live, unread) = look(git, undoing, holding)?;
    for u in unread {
        // per-item: an undo that names nothing is rare
        if !accepted(git, asked, &u.undo, undoing, holding)? {
            out.unread.push(Unread {
                what: format!("{}: {}", asked.label, u.why),
                undo: Some((u.undo, start(git, first, incoming))),
            });
        }
    }
    for undone in live {
        // per-item: a merge meets few live undos, most of them none
        let missing = asked.tree.map(|tree| lacks(git, &undone.revert, tree)).transpose()?;
        if missing.as_ref().is_some_and(Vec::is_empty)
            || back_later(git, asked, &undone, holding)?
            || accepted(git, asked, &undone.revert, undoing, holding)?
            || meant(git, &undone, holding, holder_comes_in)?
        {
            continue;
        }
        out.lost.push(Lost {
            intake: asked.commit.unwrap_or(asked.label).to_string(),
            incoming: incoming.to_string(),
            revert: undone.revert,
            undone: undone.merge,
            subject: undone.subject,
            lacks: missing.unwrap_or_default(),
            from: start(git, first, incoming),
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

/// The commands of the next step, with their placeholders: the refusal is built from them, and a test runs what it prints.
const STAND: &str = "git switch -c <new-name> <at>";
const MERGE: &str = "git merge --no-ff -m \"Merge <other>\"";
const KEEP: &str = "git revert --no-edit <undo>";

/// The commands that make a merge from `from` again with a reason for each of `undos`.
fn accept(from: &Start, undos: &[&str]) -> String {
    let reasons: String = undos
        .iter()
        .map(|undo| format!(" -m \"{ACCEPT_TRAILER} {}: <why>\"", short(undo)))
        .collect();
    format!("`{}` and `{}{reasons} {}`", stand(from), merge(from), short(&from.other))
}

fn stand(from: &Start) -> String {
    STAND.replace("<at>", short(&from.at))
}

fn merge(from: &Start) -> String {
    MERGE.replace("<other>", short(&from.other))
}

/// Where the work is missing, in words.
fn place(lacks: &[Lacks]) -> String {
    let Some(first) = lacks.first() else {
        return "the merge conflicts".to_string();
    };
    let more = match lacks.len() {
        1 => String::new(),
        n => format!(", and more in {} other file(s)", n - 1),
    };
    match (first.lines, first.of) {
        (_, 0) => format!("{} is as the undo left it{more}", first.path),
        (0, _) => format!("{} lacks the work at its place{more}", first.path),
        (_, of) => format!("{} lacks {} of {of} changed lines{more}", first.path, first.lines),
    }
}

/// The `::error::` lines for what the look found.
pub fn lines(found: &Intake) -> Vec<String> {
    let mut text: Vec<String> = found
        .lost
        .iter()
        .map(|l| {
            // The merge is made again once, so it names every undo that it takes in.
            let undos: Vec<&str> = found
                .lost
                .iter()
                .filter(|o| o.intake == l.intake && o.from == l.from)
                .map(|o| o.revert.as_str())
                .collect();
            format!(
                "::error::merged-revert-intake: merge {} loses work: one side holds {} (\"{}\"), the other side undid it in {}, and git leaves it out without a word ({}). Next step, one of two. The work should stay: `{}` on your branch, after the merge (a later commit counts here). If the merge isn't on your branch (`./dev land`, a trial or `--branch` made it), make it there first: `{}` and `{} {}`. Or the work should go, for example because a side branch undid on purpose what your branch had merged, or it is there already in a better form: make the merge with the reason (`Revert-accepted`), {}. Your own branch will do for the new one if it ends at that commit.",
                if l.intake.contains(' ') { l.intake.as_str() } else { short(&l.intake) },
                short(&l.undone),
                l.subject,
                short(&l.revert),
                place(&l.lacks),
                KEEP.replace("<undo>", short(&l.revert)),
                stand(&l.from),
                merge(&l.from),
                short(&l.from.other),
                accept(&l.from, &undos),
            )
        })
        .collect();
    let mut starts: Vec<&Start> = Vec::new();
    for (_, from) in found.unread.iter().filter_map(|u| u.undo.as_ref()) {
        if !starts.contains(&from) {
            starts.push(from);
        }
    }
    for from in starts {
        let here = || found.unread.iter().filter(|u| u.undo.as_ref().is_some_and(|(_, f)| f == from));
        let what: Vec<&str> = here().map(|u| u.what.as_str()).collect();
        let undos: Vec<&str> = here().filter_map(|u| u.undo.as_ref()).map(|(undo, _)| undo.as_str()).collect();
        text.push(format!(
            "::error::merged-revert-intake NOT MEASURED for: {}. Next step: run `git fetch origin` and ask again. If nobody has what the undo names, read the undo (`git show {}`), and when the merge may take it in, make the merge with the reason: {}.",
            what.join("; "),
            undos.iter().map(|u| short(u)).collect::<Vec<_>>().join(" "),
            accept(from, &undos),
        ));
    }
    let other: Vec<&str> = found.unread.iter().filter(|u| u.undo.is_none()).map(|u| u.what.as_str()).collect();
    if !other.is_empty() {
        text.push(format!(
            "::error::merged-revert-intake NOT MEASURED for: {}. Next step: run `git fetch origin` and ask again.",
            other.join("; ")
        ));
    }
    text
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
    let item = |l: &Lost| {
        json!({"intake": l.intake, "revert": l.revert, "undone": l.undone, "subject": l.subject,
            "lacks": l.lacks.iter().map(|f| json!({"path": f.path, "lines": f.lines, "of": f.of})).collect::<Vec<_>>()})
    };
    json!({"lost": found.lost.iter().map(item).collect::<Vec<_>>(), "unread": found.unread.iter().map(|u| &u.what).collect::<Vec<_>>()})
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
