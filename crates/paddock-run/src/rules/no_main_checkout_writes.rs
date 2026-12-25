//! no-main-checkout-writes: the main checkout belongs to everybody, so an agent works in a worktree of its own.
//!
//! The main checkout is the one whose `.git` is the common folder of the repository the rules are of; a clone somewhere else is none. The
//! main session keeps it current: a fast-forward, `branch -d` of a merged branch, `worktree lock` and a push pass for it, not for a subagent.

use crate::rules::git::Git;
use crate::rules::{Ask, Rule};

/// Refuses git commands that change the main checkout or its branches.
pub struct NoMainCheckoutWrites;

impl Rule for NoMainCheckoutWrites {
    fn check(&self, ask: &Ask) -> Option<String> {
        ask.gits()
            .filter(|(_, git)| writes(git) && (ask.sub || !keeps_current(git)))
            .find_map(|(_, git)| {
                let Some(folder) = git.folder.as_deref() else {
                    return Some(format!(
                        "The line does not show in which folder `git {}` runs, so it may change the main checkout, which all agents share.",
                        git.command
                    ));
                };
                match ask.see.checkout(folder) {
                    Ok(Some(place)) if place.main => Some(format!(
                        "`git {}` would change the main checkout ({}), which all agents share.",
                        git.command, place.root
                    )),
                    Ok(_) => None,
                    Err(why) => Some(format!(
                        "Whether `git {}` would change the main checkout is not known: {why}.",
                        git.command
                    )),
                }
            })
    }
}

/// What `git` does changes the working tree, a branch or a tag.
pub(super) fn writes(git: &Git) -> bool {
    let has = |options: &[&str]| git.texts().any(|t| options.contains(&t));
    let first = git.texts().next().unwrap_or("");
    match git.command {
        "checkout" | "switch" | "commit" | "merge" | "rebase" | "reset" | "push"
        | "cherry-pick" | "revert" | "am" | "pull" | "restore" | "update-ref" => true,
        "clean" => !has(&["-n", "--dry-run"]),
        "stash" => !matches!(first, "list" | "show"),
        "branch" => has(&[
            "-D", "-d", "-m", "-M", "--delete", "--move", "--force", "-f", "-C", "-c", "--copy",
        ]),
        "tag" => {
            !first.is_empty()
                && !has(&[
                    "-l",
                    "--list",
                    "-n",
                    "-v",
                    "--contains",
                    "--points-at",
                    "--no-contains",
                    "--merged",
                    "--no-merged",
                ])
        }
        "worktree" => matches!(first, "remove" | "move" | "repair" | "prune"),
        _ => false,
    }
}

/// What the main session may do there.
fn keeps_current(git: &Git) -> bool {
    match git.command {
        "pull" | "push" => true,
        "merge" => git.texts().any(|t| t == "--ff-only"),
        "branch" => git
            .texts()
            .all(|t| matches!(t, "-d" | "--delete") || !t.starts_with('-')),
        _ => false,
    }
}
