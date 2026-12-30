//! What only the machine and the repository know. Each question has an answer or a reason why it was not measured.

/// An answer, or why there is none.
pub type Seen<T> = Result<T, String>;

/// A branch with commits that are not on the main branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    /// Its name, without the server's.
    pub name: String,
    /// The time of its last commit, in seconds since the Unix epoch.
    pub last: i64,
    /// Whether the server has it.
    pub pushed: bool,
}

/// One line of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// The file's path.
    pub file: String,
    /// Its number, from 1.
    pub line: usize,
    /// Its text.
    pub text: String,
}

/// A whole text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    /// Its name, as a person can open it.
    pub file: String,
    /// Its content.
    pub text: String,
}

/// What there is about one decision record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    /// Its text and the texts that amend it, on the main branch.
    pub files: Vec<String>,
    /// The branches whose commits touch them and are not on the main branch, each with its last such commit. A commit that several
    /// branches hold names only one of them.
    pub branches: Vec<(String, String)>,
}

/// The one port to the outside. An adapter answers every question, or says itself why it can't: an answer given in
/// its place would be told to a person as something that was looked at.
pub trait Sight {
    /// The branches that a worktree on this machine has checked out.
    fn worktrees(&self) -> Seen<Vec<String>>;

    /// The landing that runs now, by name; `None` when none does.
    fn landing(&self) -> Seen<Option<String>>;

    /// Whether the clearance of `head` still holds for `branch`: it is at that commit, or at a pure merge of the main branch into it.
    fn holds(&self, branch: &str, head: &str) -> Seen<bool>;

    /// The branches, on this machine and on the server, with commits that are not on the main branch.
    fn branches(&self) -> Seen<Vec<Branch>>;

    /// Those of `branches` that hold a change the main branch does not have, judged by content: a commit that is there under another
    /// number does not count.
    fn unmerged(&self, branches: &[String]) -> Seen<Vec<String>>;

    /// The lines of the project's files, on the main branch, that hold one of `words` (in upper or lower case). `not_in` are paths, or
    /// patterns of paths, that are left out.
    fn lines_with(&self, words: &[String], not_in: &[String]) -> Seen<Vec<Line>>;

    /// The texts `*.md` at or below each of `places`, on the main branch, and for each place that could not be read why: one that is
    /// missing hides no other.
    fn records(&self, places: &[String]) -> (Vec<Text>, Vec<String>);

    /// The texts below `folder` whose name is `key` or begins with it and a dash, and the branches that change them.
    fn record(&self, folder: &str, key: &str) -> Seen<Record>;

    /// The command that lands `branch`, for the text of a warning.
    fn land_command(&self, branch: &str) -> String {
        format!("land {branch}")
    }

    /// The command that lists every branch with commits that are not on the main branch, for the text of a warning.
    fn branches_command(&self) -> String {
        "git branch --remotes --no-merged".into()
    }

    /// Facts for the first line of the overview, in short words.
    fn facts(&self) -> Vec<String> {
        Vec::new()
    }

    /// Sources that no question above covers and that were not read.
    fn unread(&self) -> Vec<String> {
        Vec::new()
    }
}

fn not_connected<T>() -> Seen<T> {
    Err("not connected".into())
}

/// Sees nothing: everything is "not measured".
#[derive(Debug, Clone, Copy, Default)]
pub struct Blind;

impl Sight for Blind {
    fn worktrees(&self) -> Seen<Vec<String>> {
        not_connected()
    }
    fn landing(&self) -> Seen<Option<String>> {
        not_connected()
    }
    fn holds(&self, _: &str, _: &str) -> Seen<bool> {
        not_connected()
    }
    fn branches(&self) -> Seen<Vec<Branch>> {
        not_connected()
    }
    fn unmerged(&self, _: &[String]) -> Seen<Vec<String>> {
        not_connected()
    }
    fn lines_with(&self, _: &[String], _: &[String]) -> Seen<Vec<Line>> {
        not_connected()
    }
    fn records(&self, _: &[String]) -> (Vec<Text>, Vec<String>) {
        let why = not_connected::<()>().err();
        (Vec::new(), why.into_iter().collect())
    }
    fn record(&self, _: &str, _: &str) -> Seen<Record> {
        not_connected()
    }
}
