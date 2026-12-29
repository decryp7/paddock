//! What a run of a check is about ([`Subject`]): the commit and its tree, or the working tree as it is now (repo layer: the push gate, the
//! generator checks, the conformance host and `ci landing-held` all name their subject through it).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::git::Git;
use paddock_cli::Subject;
use paddock_cli::outcome::{LiveRepo, Sha, TreeId};
use std::path::Path;

/// The repository as it is now, for `Evidence::adopt`.
pub struct GitRepo<'a>(pub &'a Path);

impl LiveRepo for GitRepo<'_> {
    fn tree_of(&self, sha: &Sha) -> Option<TreeId> {
        match Git::new(self.0).object_id(&format!("{}^{{tree}}", sha.as_str())) {
            Ok(tree) => tree.map(TreeId::new),
            Err(why) => {
                crate::log_text::eline(&format!("::warning::the tree of {} is not known: {why}", sha.as_str()));
                None
            }
        }
    }
}

/// What a run of the gates at `root` is about: the commit and its tree when `sha` names one, else the working tree.
pub fn subject_of(root: &Path, sha: Option<&str>) -> Subject {
    match sha.and_then(|s| GitRepo(root).tree_of(&Sha::new(s)).map(|t| (s, t))) {
        Some((s, tree)) => Subject::Commit { sha: Sha::new(s), tree },
        None => working_tree(root),
    }
}

/// The head and a SHA-256 of the working tree's state (`git diff HEAD` and the untracked files' names): what a generator check
/// that reads files is a check of. Without a repository there is no commit to compare with: both are `unknown`. When git cannot answer one of them, both are `unknown`, which matches no commit and no other state, and a
/// warning says why: a digest of only the answers there were would look like that of a clean tree.
pub fn working_tree(root: &Path) -> Subject {
    use sha2::{Digest, Sha256};
    let git = crate::git::Git::new(root);
    let state = || {
        let head = git.text(&["rev-parse", "HEAD"])?.trim().to_string();
        let mut h = Sha256::new();
        for args in [
            &["diff", "--no-ext-diff", "--no-textconv", "HEAD"][..],
            &["ls-files", "--others", "--exclude-standard"][..],
        ] {
            h.update(git.text(args)?);
        }
        Ok::<_, crate::git::GitError>((head, crate::input_hash::hex(&h.finalize())))
    };
    let not_known = format!("the state of the files in {} is not known", root.display());
    let (head, hex) = crate::git::repository_above(root)
        .and_then(|_| crate::log_text::or_warn(state(), &not_known))
        .unwrap_or_else(|| ("unknown".into(), "unknown".into()));
    Subject::Files {
        head: paddock_cli::outcome::Sha::new(head),
        digest: paddock_cli::outcome::Sha256::new(hex),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The state of a tree of which git can say only a part is not that of a clean one.
    #[test]
    fn a_working_tree_that_git_cannot_read_has_no_known_state() {
        let d = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = crate::git_env::git().args(args).current_dir(d.path()).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q"]);
        std::fs::write(d.path().join("a"), "a").unwrap();
        git(&["add", "a"]);
        let id = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ];
        git(&[&id[..], &["commit", "-q", "-m", "chore: base"]].concat());
        let state = || match working_tree(d.path()) {
            Subject::Files { head, digest } => (head.as_str().to_string(), digest.as_str().to_string()),
            other => panic!("{other:?}"),
        };
        let clean = state();
        assert!(clean.0.len() == 40 && clean.1.len() == 64, "{clean:?}");
        // A program of the repository's own settings that prints nothing in place of the difference changes no state.
        std::fs::write(d.path().join("a"), "b").unwrap();
        let changed = state();
        git(&["config", "diff.external", "true"]);
        assert_eq!(state(), changed);
        assert_ne!(changed, clean);
        // The head can still be read, what differs from it cannot.
        std::fs::write(d.path().join(".git/index"), "junk").unwrap();
        assert_eq!(state(), ("unknown".to_string(), "unknown".to_string()));
    }
}
