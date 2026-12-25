//! no-worktree-prune: worktrees go one by one, by their name.
//!
//! Refused: `git worktree prune` (a dry run passes), and `git worktree remove --force` in a loop, under `xargs` or `find -exec`, where a listing
//! says which.

use crate::rules::loops::loops;
use crate::rules::{Ask, Rule};

/// Refuses to drop worktrees that are not named.
pub struct NoWorktreePrune;

const SEEN: &str = "This drops worktrees that are not named: a `prune` also drops the record of one whose folder is only missing right now, and a forced \
remove of a listing takes every worktree in it.";

impl Rule for NoWorktreePrune {
    fn check(&self, ask: &Ask) -> Option<String> {
        let in_loop = |at: usize| {
            let all = ask.script.map(loops).unwrap_or_default();
            all.iter().any(|lp| lp.commands().any(|c| c == at))
        };
        let drops = ask
            .gits()
            .filter(|(_, git)| git.command == "worktree")
            .any(|(step, git)| {
                let words: Vec<&str> = git.texts().collect();
                let has = |options: [&str; 2]| words.iter().any(|w| options.contains(w));
                match words.first() {
                    Some(&"prune") => !has(["-n", "--dry-run"]),
                    Some(&"remove") => {
                        has(["-f", "--force"]) && (step.fed.is_some() || in_loop(step.at))
                    }
                    _ => false,
                }
            });
        drops.then(|| SEEN.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict(line: &str) -> Option<String> {
        crate::rules::try_out::verdict(&NoWorktreePrune, line)
    }

    #[test]
    fn git_worktree_prune_is_refused_in_every_shape() {
        for line in [
            "git worktree prune",
            "git -C /repo worktree prune",
            "git -c core.x=y worktree prune --expire now",
            "cd /x && git worktree prune",
            "/usr/bin/git worktree prune",
            "bash -c 'git worktree prune'",
            "echo a; git worktree prune; echo b",
            "git --git-dir=/x/.git worktree prune",
        ] {
            assert!(verdict(line).is_some(), "{line}");
        }
    }

    #[test]
    fn other_worktree_commands_and_a_dry_run_are_allowed() {
        for line in [
            "git worktree list",
            "git worktree remove /x/wt",
            "git worktree add -b b /x/wt origin/main",
            "git worktree prune -n",
            "git worktree prune --dry-run",
            "./dev worktree clean",
            "echo git worktree prune",
            "git log --oneline",
        ] {
            assert!(verdict(line).is_none(), "refused: {line}");
        }
    }
}
