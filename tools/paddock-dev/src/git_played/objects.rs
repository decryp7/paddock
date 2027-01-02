//! The three questions that [`crate::git::Git`] asks its object reader. They are played as such, because most are answered without a program:
//! `walk <tree>`, `info <object>` and `file_at <revision> <path>` stand in an [`Order`] in place of git's words, with one setting,
//! [`READER`]. An answer with code 1 is "there is no such object".

use super::{Order, answer, aside, busy};
use paddock_git::{Entry, GitError, Info, Kind, Mode};
use paddock_proc::{Outcome, Output};
use std::path::Path;

/// What stands in an order instead of git's settings.
pub(crate) const READER: &str = "the object reader";

/// A kind of answer, as text.
pub(crate) trait Told: Sized {
    fn text(&self) -> String;
    /// `None`: no answer of this kind.
    fn read(text: &str) -> Option<Self>;
}

impl Told for Vec<Entry> {
    fn text(&self) -> String {
        let line = |e: &Entry| format!("{:06o} {}\t{}\n", e.mode.bits(), e.oid, e.path);
        self.iter().map(line).collect()
    }
    fn read(text: &str) -> Option<Self> {
        let entry = |line: &str| {
            let (head, path) = line.split_once('\t')?;
            let (mode, oid) = head.split_once(' ')?;
            Some(Entry {
                mode: Mode::parse(mode.as_bytes())?,
                path: path.into(),
                oid: oid.into(),
            })
        };
        text.lines().map(entry).collect()
    }
}

const KINDS: [(Kind, &str); 4] = [
    (Kind::Blob, "blob"),
    (Kind::Tree, "tree"),
    (Kind::Commit, "commit"),
    (Kind::Tag, "tag"),
];

impl Told for Info {
    fn text(&self) -> String {
        let kind = KINDS.iter().find(|(k, _)| *k == self.kind).expect("each kind has a word").1;
        format!("{} {kind} {}\n", self.oid, self.size)
    }
    fn read(text: &str) -> Option<Self> {
        let mut words = text.split_whitespace();
        Some(Info {
            oid: words.next()?.into(),
            kind: words.next().and_then(|w| KINDS.iter().find(|(_, k)| *k == w))?.0,
            size: words.next()?.parse().ok()?,
        })
    }
}

impl Told for Vec<u8> {
    fn text(&self) -> String {
        String::from_utf8(self.clone()).expect("a file that is played is text")
    }
    fn read(text: &str) -> Option<Self> {
        Some(text.as_bytes().to_vec())
    }
}

/// The answer to `words` about the repository `root`: played when this thread plays git, else what `real` reads.
pub(crate) fn object<T: Told>(
    root: &Path,
    words: &[&str],
    real: impl FnOnce() -> Result<Option<T>, GitError>,
) -> Result<Option<T>, GitError> {
    if !busy() {
        return real();
    }
    let order = Order {
        folder: root.to_path_buf(),
        settings: vec![READER.into()],
        words: words.iter().map(ToString::to_string).collect(),
        input: None,
    };
    let real = std::cell::Cell::new(Some(real));
    let ask = || {
        let real = real.take().expect("one question is asked once");
        // It may start its own git, which stays for the next question.
        let said = aside(real).map_err(|e| e.to_string())?;
        let (code, text) = said.map_or((1, String::new()), |t| (0, t.text()));
        Ok(Output::fake(Outcome::fake_exit(code), &text, ""))
    };
    let said = answer(&order, &ask).map_err(GitError::Protocol)?;
    let (out, words) = crate::git::answer(&said).map_err(|cut| GitError::Protocol(cut.to_string()))?;
    let bad = |why: String| Err(GitError::Protocol(why));
    match said.outcome {
        _ if !words.is_empty() => bad(words),
        Outcome::Exited(end) if end.code() == Some(0) => T::read(&out).map_or_else(|| bad(out.clone()), |t| Ok(Some(t))),
        Outcome::Exited(end) if end.code() == Some(1) => Ok(None),
        _ => bad("it did not answer".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Bad, MockStart, Plan, Played, watch};
    use crate::git::Git;

    /// The real answers come through as they are, and no bad end of a question is an answer: neither "nothing there" nor a part.
    #[test]
    fn no_bad_end_of_the_object_reader_is_an_answer() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| crate::base_ref::fixture::git(dir.path(), args);
        git(&["init", "-q"]);
        std::fs::write(dir.path().join("f"), "text\n").unwrap();
        git(&["add", "f"]);
        git(&["commit", "-q", "-m", "chore: one"]);
        type Ask<'a> = &'a dyn Fn(&Git) -> Result<String, String>;
        let questions: [(&str, Ask); 4] = [
            ("info HEAD^{commit}", &|g| g.has_commit("HEAD").map(|y| y.to_string())),
            ("info none^{commit}", &|g| g.has_commit("none").map(|y| y.to_string())),
            ("file_at HEAD f", &|g| g.file_at("HEAD", "f").map(|t| format!("{t:?}"))),
            ("walk HEAD^{tree}", &|g| {
                g.blob_ids("HEAD").map(|m| m.keys().cloned().collect::<Vec<_>>().join(" "))
            }),
        ];
        for (words, ask) in questions {
            let real = ask(&Git::new(dir.path())).unwrap();
            let (said, seen) = watch(None, || ask(&Git::new(dir.path())));
            assert_eq!(said.unwrap(), real, "{words}");
            assert!(seen.len() == 1 && seen[0].ends_with(words), "{seen:?}");
            for how in Bad::ALL {
                let all = Plan {
                    at: 0,
                    and_all_after: true,
                    how,
                };
                let (said, _) = watch(Some(all), || ask(&Git::new(dir.path())));
                assert!(said.is_err(), "{words} {how:?}: {said:?}");
            }
        }
    }

    #[test]
    #[should_panic(expected = "nobody prepared an answer")]
    fn a_question_to_the_object_reader_is_played_too() {
        let _played = Played::new(MockStart::new());
        let ask = || Git::new(std::path::Path::new("no such folder")).has_commit("HEAD");
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(ask)).unwrap_err();
    }
}
