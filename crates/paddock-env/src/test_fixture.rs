//! The mark of a git repository that a test kit built as a fixture (user decision 695: test scratch is freed with its worktree).
//!
//! A fixture repository (a `paddock_testkit::git_fixture` template, a clone made from it) has no remote and commits of its own, so the
//! safe-remove check of `./dev worktree clean` kept the whole test temp folder holding it ("it has N commits that are on no remote").
//! The kit writes [`MARKER`] into the repository's own `.git` folder (git ignores files it does not know there, so `git status` stays
//! clean), and paddock-dev's `safe_remove` skips the git proof for a marked repository only inside a worktree's test temp folder. The
//! writer and the reader share this one definition.

use std::io;
use std::path::Path;

/// The file in a fixture repository's `.git` folder that marks it as the kit's.
pub const MARKER: &str = "paddock-test-fixture";

/// Marks the repository at `repo` (a folder with a `.git` folder) as a test fixture. A linked worktree (`.git` is a file) is not
/// marked: its history is another repository's.
///
/// # Errors
/// When `repo/.git` is no folder or the marker cannot be written.
pub fn mark(repo: &Path) -> io::Result<()> {
    let git = repo.join(".git");
    if !git.metadata().is_ok_and(|found| found.is_dir()) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is no git folder", git.display()),
        ));
    }
    std::fs::write(
        git.join(MARKER),
        "a test fixture: built from its recipe, nothing in it is anyone's work\n",
    )
}

/// Whether the repository at `repo` carries the mark. A mark that cannot be looked at is none: whoever wants to delete the repository then
/// has to ask git, as for any other.
pub fn is_marked(repo: &Path) -> bool {
    let mark = repo.join(".git").join(MARKER);
    mark.metadata().is_ok_and(|found| found.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marked_repository_reads_as_marked_and_a_linked_worktree_is_refused() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join(".git")).unwrap();
        assert!(!is_marked(d.path()));
        mark(d.path()).unwrap();
        assert!(is_marked(d.path()));
        let linked = tempfile::tempdir().unwrap();
        std::fs::write(linked.path().join(".git"), "gitdir: elsewhere\n").unwrap();
        assert!(mark(linked.path()).is_err());
        assert!(!is_marked(linked.path()));
    }
}
