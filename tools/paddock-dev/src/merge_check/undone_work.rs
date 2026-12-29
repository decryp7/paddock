//! Is the work there that an undo took out? The one answer of [`super::merged_intake`], read from the files of one tree and never from
//! something that only goes along with it: not from a branch's name, not from another branch, not from a file that merely looks edited.
//!
//! Git is asked first: the undo is undone on top of the tree (what `git revert <undo>` would do), and when that changes nothing, all of
//! the work is there. Git follows renamed files and tells equal lines apart by their place. A file that git would still change without a
//! conflict lacks the work, also when the same line stands somewhere else in it. A file that conflicts there was edited at that very place,
//! and may hold the work next to that edit. So its lines are counted: every line that the undo took out has to be there as often as before
//! the undo, and a line that the undo put back must not be there more often. There is no share that is enough: one line may be the whole
//! fix. A file that conflicts and has no line to count (a binary file) lacks the work.
//!
//! What the counting doesn't see. It is asked only where git conflicts: somebody put work back by hand, or edited the line beside it after the
//! undo. There, these pass: a line of fewer than four letters or digits (`7,`) that is still missing, a line that is back with another
//! indentation (outside its `if`), lines that are back in another order, and a missing line that somebody also wrote at another place of the
//! file (main undoes `check_rights()?;` in one function, edits the line beside it, and puts the same line into another function).

use super::readded::counts;
use crate::git::Git;
use std::collections::{BTreeSet, HashMap};

/// One file that lacks work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lacks {
    /// The file, by the name it had when the work was there.
    pub path: String,
    /// How many of the undone lines it lacks; 0 when all of them stand somewhere in it, but not where the work had them.
    pub lines: usize,
    /// How many lines the undo changed in it; 0 when it has none to count.
    pub of: usize,
}

/// The files in which `tree` lacks work that `undo` took out; none: all of the work is there.
pub fn lacks(git: &Git, undo: &str, tree: &str) -> Result<Vec<Lacks>, String> {
    let before = git.known_commit(&format!("{undo}^1"))?;
    let redone = git.undo_on(undo, tree, &before)?;
    let mut files: BTreeSet<String> = git.changed_paths(tree, &redone.tree)?.into_iter().collect();
    files.extend(redone.conflicted.iter().cloned());
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let renamed = renames(git, &before, tree)?;
    let mut out = BTreeSet::new();
    for file in files {
        let (old, new) = renamed
            .iter()
            .find(|(old, new)| *old == file || *new == file)
            .map_or((file.as_str(), file.as_str()), |(old, new)| (old, new));
        // per-item: three files for each file of the undo that git would still change
        let (had, left, has) = (read(git, &before, old)?, read(git, undo, old)?, read(git, tree, new)?);
        let (lines, of) = lost_lines(&had, &left, &has);
        if lines > 0 || of == 0 || !redone.conflicted.contains(&file) {
            out.insert((old.to_string(), lines, of));
        }
    }
    Ok(out.into_iter().map(|(path, lines, of)| Lacks { path, lines, of }).collect())
}

/// A file's text; empty when the tree has no such file.
fn read(git: &Git, tree: &str, path: &str) -> Result<String, String> {
    let bytes = git.file_at(tree, path)?.unwrap_or_default();
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// How many of the lines that changed from `had` to `left` are in `has` as the undo left them, and how many changed.
fn lost_lines(had: &str, left: &str, has: &str) -> (usize, usize) {
    let (had, left, has) = (counts(had.lines()), counts(left.lines()), counts(has.lines()));
    let of = |lines: &HashMap<&str, usize>, line: &str| lines.get(line).copied().unwrap_or(0);
    let all: BTreeSet<&str> = had.keys().chain(left.keys()).copied().collect();
    let (mut lost, mut changed) = (0, 0);
    for line in all {
        let (had, left, has) = (of(&had, line), of(&left, line), of(&has, line));
        changed += had.abs_diff(left);
        lost += if had > left {
            had.saturating_sub(has).min(had - left)
        } else {
            has.saturating_sub(had).min(left - had)
        };
    }
    (lost, changed)
}

/// The files that have another name in `to` than in `from`: `(old, new)`.
fn renames(git: &Git, from: &str, to: &str) -> Result<Vec<(String, String)>, String> {
    let text = git.text(&["diff", "-M", "--diff-filter=R", "--name-status", "-z", from, to])?;
    let words: Vec<&str> = text.split('\0').filter(|w| !w.is_empty()).collect();
    if !words.len().is_multiple_of(3) {
        return Err(format!(
            "git diff --name-status listed {} words for its renames, not three each",
            words.len()
        ));
    }
    Ok(words.chunks(3).map(|w| (w[1].to_string(), w[2].to_string())).collect())
}

#[cfg(test)]
mod tests {
    use super::lost_lines;

    /// One missing line is a loss, however many are there; what else is in the file says nothing.
    #[test]
    fn every_line_of_the_work_counts() {
        let (had, left) = ("one line\ntwo line\nthree line\n", "one line\n");
        for (has, lost) in [
            ("one line\ntwo line\nthree line\n", 0),
            ("two line\nthree line\nsomething else\n", 0),
            ("  three line\n  two line\n", 0),
            ("one line\nthree line\n", 1),
            ("one line\nmore edited lines\n", 2),
            ("", 2),
        ] {
            assert_eq!(lost_lines(had, left, has), (lost, 2), "{has:?}");
        }
    }

    /// Work that took lines out is lost when they are back.
    #[test]
    fn a_line_that_the_work_removed_must_not_be_back() {
        let (had, left) = ("one line\n", "one line\nold line\nold line\n");
        for (has, lost) in [
            ("one line\n", 0),
            ("one line\nold line\n", 1),
            ("old line\nold line\nold line\n", 2),
        ] {
            assert_eq!(lost_lines(had, left, has), (lost, 2), "{has:?}");
        }
    }

    /// Nothing to count is said as such: the caller goes by git's own answer then.
    #[test]
    fn a_file_without_a_line_to_count_has_none() {
        assert_eq!(lost_lines("}\n", "", ""), (0, 0));
        assert_eq!(lost_lines("  indented\n", "indented\n", "indented\n"), (0, 0));
    }
}
