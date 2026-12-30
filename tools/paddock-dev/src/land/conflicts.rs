//! Where a branch that landed and main had changed the same lines, read from its commits after the landing.
//!
//! `./dev land` itself makes no merge that conflicts: it sets such a branch aside, and somebody merges main into it by hand. So what is counted
//! stands in the merges of main that the branch brings, and git makes each of them once more, without a checkout.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::git::Git;
use std::collections::{BTreeSet, HashSet};

/// The files that conflicted in the merges of main between `main`, where the branch landed on, and `landed`, the commit that landed. A merge of
/// another branch of the same work doesn't count: it has no parent that main held.
pub fn of_landing(git: &Git, main: &str, landed: &str) -> Result<Vec<String>, String> {
    let range = format!("{main}..{landed}");
    let commits = git.text(&["rev-list", "--parents", &range]).map_err(|e| e.to_string())?;
    let commits: Vec<Vec<&str>> = commits.lines().map(|l| l.split(' ').collect()).collect();
    let brought: HashSet<&str> = commits.iter().filter_map(|c| c.first().copied()).collect();
    let mut files = BTreeSet::new();
    for commit in &commits {
        let [merge, parents @ ..] = commit.as_slice() else { continue };
        if parents.len() < 2 || parents.iter().all(|p| brought.contains(p)) {
            continue;
        }
        let [ours, theirs] = parents else {
            return Err(format!("the merge {merge:.10} has more than two parents"));
        };
        // per-item: git makes one merge at a time, and a landing brings a few.
        let made = git
            .merge_probe(ours, theirs)
            .map_err(|e| format!("the merge {merge:.10} could not be made again: {e}"))?;
        files.extend(made.conflicted);
    }
    Ok(files.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
        let who = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "core.hooksPath=no-hooks",
        ];
        let all: Vec<&str> = who.iter().chain(args).copied().collect();
        crate::worktree::git::git_at(dir)
            .text(&all)
            .map(|s| s.trim().to_string())
            .map_err(|e| e.to_string())
    }

    fn commit(dir: &Path, files: &[(&str, &str)]) -> String {
        for (file, text) in files {
            std::fs::write(dir.join(file), text).unwrap();
        }
        git(dir, &["add", "-A"]).unwrap();
        git(dir, &["commit", "-q", "-m", "a step"]).unwrap();
        git(dir, &["rev-parse", "HEAD"]).unwrap()
    }

    /// Two files conflict with main, in two merges, and one with a side branch of the same work.
    #[test]
    fn the_files_that_conflicted_with_main_are_named_and_no_others() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path();
        git(at, &["init", "-q", "-b", "main"]).unwrap();
        commit(at, &[("tides", "one\n"), ("lamps", "one\n"), ("ports", "one\n"), ("calm", "one\n")]);
        git(at, &["branch", "side"]).unwrap();
        git(at, &["checkout", "-q", "-b", "work"]).unwrap();
        commit(at, &[("tides", "work\n"), ("lamps", "work\n"), ("ports", "work\n")]);
        let by_hand = |from: &str| {
            assert!(git(at, &["merge", "-q", from]).is_err(), "{from} conflicts");
            commit(at, &[("ports", "both\n"), ("tides", "both\n"), ("lamps", "both\n")])
        };
        git(at, &["checkout", "-q", "side"]).unwrap();
        commit(at, &[("ports", "side\n")]);
        git(at, &["checkout", "-q", "work"]).unwrap();
        by_hand("side");
        let mut main = String::new();
        for (file, text) in [("tides", "main\n"), ("lamps", "main\n"), ("calm", "main\n")] {
            git(at, &["checkout", "-q", "main"]).unwrap();
            main = commit(at, &[(file, text)]);
            git(at, &["checkout", "-q", "work"]).unwrap();
            if file == "calm" {
                git(at, &["merge", "-q", "--no-edit", "main"]).unwrap();
            } else {
                by_hand("main");
            }
        }
        let landed = git(at, &["rev-parse", "work"]).unwrap();
        let asked = Git::new(at);
        assert_eq!(of_landing(&asked, &main, &landed), Ok(vec!["lamps".into(), "tides".into()]));
        assert_eq!(of_landing(&asked, &landed, &landed), Ok(vec![]), "nothing was brought");
        assert!(of_landing(&asked, "gone", &landed).is_err());
    }

    /// git's own merge takes two sides, so what conflicted in a merge of three is not known, and that is not "none".
    #[test]
    fn a_merge_with_three_parents_is_not_known() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path();
        git(at, &["init", "-q", "-b", "main"]).unwrap();
        commit(at, &[("calm", "one\n")]);
        for (branch, file) in [("work", "tides"), ("side", "ports")] {
            git(at, &["checkout", "-q", "-b", branch, "main"]).unwrap();
            commit(at, &[(file, "one\n")]);
        }
        git(at, &["checkout", "-q", "main"]).unwrap();
        let main = commit(at, &[("lamps", "one\n")]);
        git(at, &["checkout", "-q", "work"]).unwrap();
        git(at, &["merge", "-q", "--no-edit", "side", "main"]).unwrap();
        let landed = git(at, &["rev-parse", "HEAD"]).unwrap();
        let why = of_landing(&Git::new(at), &main, &landed).unwrap_err();
        assert!(why.contains(&landed[..10]) && why.contains("more than two parents"), "{why}");
    }
}
