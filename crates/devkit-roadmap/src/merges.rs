//! The file of the merges that landings made. It is no part of the roadmap: a fault in it stops no command, it is only said.

use crate::beside::Merge;
use crate::format::{Problem, foreign_comment, line_of, unreadable, version};
use crate::roadmap::is_commit;
use crate::{FORMAT, store::MERGES_FILE};
use serde::Deserialize;
use toml::{Spanned, Value};

/// So many stay, the newest. The board shows those of 60 days.
const MOST: usize = 500;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[expect(
        dead_code,
        reason = "read by `version` first; named here so that it is a known key"
    )]
    format: i64,
    #[serde(default)]
    merge: Vec<Spanned<Record>>,
}

/// Either the files with conflicts, or why nobody knows them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    branch: String,
    commit: String,
    conflicts: Option<Vec<String>>,
    not_known: Option<String>,
}

/// The merges in `text`, the oldest first.
pub(crate) fn parse(text: &str) -> Result<Vec<Merge>, Problem> {
    version(MERGES_FILE, text)?;
    let read: File = toml::from_str(text).map_err(|e| unreadable(MERGES_FILE, text, &e))?;
    let problem = |line: usize, what: String| Problem {
        file: MERGES_FILE.into(),
        line: Some(line),
        what,
        next: "Correct that line, or take back the last edit.".into(),
    };
    if let Some(line) = foreign_comment(text) {
        return Err(problem(
            line,
            "this comment would be lost at the next write".into(),
        ));
    }
    let one = |r: Spanned<Record>| {
        let line = line_of(text, r.span().start);
        let r = r.into_inner();
        let conflicts = match (r.conflicts, r.not_known) {
            (Some(files), None) => Ok(files),
            (None, Some(why)) => Err(why),
            _ => {
                let what = "a merge has either `conflicts` or `not_known`";
                return Err(problem(line, what.into()));
            }
        };
        let merge = Merge {
            branch: r.branch,
            commit: r.commit,
            conflicts,
        };
        match fault(&merge) {
            Some(what) => Err(problem(line, what)),
            None => Ok(merge),
        }
    };
    read.merge.into_iter().map(one).collect()
}

/// What is wrong with a merge, whoever wrote it.
pub(crate) fn fault(merge: &Merge) -> Option<String> {
    if merge.branch.trim().is_empty() {
        return Some("a merge names no branch".into());
    }
    let commit = &merge.commit;
    (!is_commit(commit)).then(|| format!("`{commit}` is no commit: it has 7 to 64 hex digits"))
}

/// `all` with the `new` ones behind them. One that is there already stays once, as it was read last.
pub(crate) fn with(mut all: Vec<Merge>, new: &[Merge]) -> Vec<Merge> {
    for merge in new {
        if all.contains(merge) {
            continue;
        }
        all.retain(|m| (&m.branch, &m.commit) != (&merge.branch, &merge.commit));
        all.push(merge.clone());
    }
    all.drain(..all.len().saturating_sub(MOST));
    all
}

pub(crate) fn render(merges: &[Merge]) -> String {
    let mut out = format!("format = {FORMAT}\n");
    let text = |t: &String| Value::String(t.clone());
    for m in merges {
        let (key, value) = match &m.conflicts {
            Ok(files) => ("conflicts", Value::Array(files.iter().map(text).collect())),
            Err(why) => ("not_known", text(why)),
        };
        out.push_str(&format!(
            "\n[[merge]]\nbranch = {}\ncommit = {}\n{key} = {value}\n",
            text(&m.branch),
            text(&m.commit)
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merge(branch: &str, commit: &str, conflicts: Result<&[&str], &str>) -> Merge {
        Merge {
            branch: branch.into(),
            commit: commit.into(),
            conflicts: conflicts
                .map(|c| c.iter().map(|f| f.to_string()).collect())
                .map_err(Into::into),
        }
    }

    #[test]
    fn what_was_written_reads_back_the_same() {
        let all = vec![
            merge("work/7", "98ecb7f4f8", Ok(&["a \"b\".rs", "c\\d#e.rs"])),
            merge("work/8", "98ecb7f4f9", Ok(&[])),
            merge("work/9", "98ecb7f4fa", Err("git said:\nno")),
        ];
        assert_eq!(parse(&render(&all)), Ok(all));
        assert_eq!(parse(&render(&[])), Ok(vec![]));
    }

    #[test]
    fn a_fault_names_its_line() {
        let good = "format = 1\n\n[[merge]]\nbranch = \"work/7\"\ncommit = \"98ecb7f4f8\"\n";
        for (text, line, what) in [
            (format!("{good}conflicts = 2\n"), Some(6), "invalid type"),
            (
                format!("{good}conflicts = []\nfiles = 1\n"),
                Some(7),
                "unknown field",
            ),
            (
                good.to_string(),
                Some(3),
                "either `conflicts` or `not_known`",
            ),
            (
                format!("{good}conflicts = []\nnot_known = \"why\"\n"),
                Some(3),
                "either `conflicts` or `not_known`",
            ),
            (
                good.replace("98ecb7f4f8", "main") + "conflicts = []\n",
                Some(3),
                "`main` is no commit",
            ),
            (
                good.replace("work/7", " ") + "conflicts = []\n",
                Some(3),
                "names no branch",
            ),
            (
                format!("{good}conflicts = [] # two\n"),
                Some(6),
                "comment would be lost",
            ),
            ("format = 2\n".into(), None, "it is in format 2"),
            (String::new(), None, "does not say its format"),
        ] {
            let no = parse(&text).unwrap_err();
            assert!(no.what.contains(what), "{text}: {no}");
            assert_eq!(no.line, line, "{text}: {no}");
        }
    }

    #[test]
    fn the_newest_stay_and_one_landing_is_there_once() {
        let of = |n: usize| merge("work/7", &format!("{n:010x}"), Ok(&[]));
        let full = with(vec![], &(0..MOST).map(of).collect::<Vec<_>>());
        assert_eq!(full.len(), 500);
        let more = with(full, &[of(500)]);
        assert_eq!((more.len(), &more[0], &more[499]), (500, &of(1), &of(500)));
        // Read again with an answer: the newer one stands.
        let first = merge("work/7", "98ecb7f4f8", Err("no git"));
        let again = merge("work/7", "98ecb7f4f8", Ok(&["a.rs"]));
        assert_eq!(with(vec![first], &[again.clone(), again.clone()]), [again]);
    }
}
