//! The paths of `.gitea` and `conformance` that differ from HEAD, read from git: what files mode needs to refuse a committed workflow
//! (the I/O half of [`crate::plan_gitea::committed_unreadable`]).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::git::Git;
use paddock_repo_graph::GraphError;
use std::collections::BTreeSet;
use std::path::Path;

/// The lines git prints for `args`. A failure (no repository, a bad revision, a timeout) is an error that names the command: the
/// planner must fail, never plan from an empty list.
fn git_lines(root: &Path, args: &[&str]) -> Result<Vec<String>, GraphError> {
    Git::new(root)
        .text(args)
        .map(|t| t.split('\n').filter(|l| !l.is_empty()).map(str::to_string).collect())
        .map_err(|e| GraphError::History(format!("git {} failed in {}: {e}", args.join(" "), root.display())))
}

/// The paths under `.gitea` and `conformance` that differ from HEAD in the working tree (files mode: a committed change cannot be
/// diffed there). A failing git read is an error that names the command, never an empty set.
pub fn dirty_paths(root: &Path) -> Result<BTreeSet<String>, GraphError> {
    // `git status --porcelain` lines are `XY path`.
    Ok(
        git_lines(root, &["status", "--porcelain", "--no-renames", "--", ".gitea", "conformance"])?
            .into_iter()
            .map(|l| l.chars().skip(3).collect::<String>())
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failing_git_read_is_an_error_never_an_empty_list() {
        let dir = tempfile::tempdir().unwrap();
        let err = dirty_paths(dir.path()).expect_err("not a repository");
        assert!(err.to_string().contains("git "), "{err}");
    }
}
