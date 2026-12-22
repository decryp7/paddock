//! What only the machine and the repository know. Each question has an answer or a reason why it was not measured.

/// An answer, or why there is none.
pub type Seen<T> = Result<T, String>;

/// The one port to the outside. Every question is answered "not connected" until an adapter answers it.
pub trait Sight {
    /// The branches that a worktree on this machine has checked out.
    fn worktrees(&self) -> Seen<Vec<String>> {
        not_connected()
    }

    /// The landing that runs now, by name; `None` when none does.
    fn landing(&self) -> Seen<Option<String>> {
        not_connected()
    }

    /// Whether the clearance of `head` still holds for `branch`: it is at that commit, or at a pure merge of the main branch into it.
    fn holds(&self, _branch: &str, _head: &str) -> Seen<bool> {
        not_connected()
    }

    /// The command that lands `branch`, for the text of a warning.
    fn land_command(&self, branch: &str) -> String {
        format!("land {branch}")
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

impl Sight for Blind {}
