//! no-main-checkout-writes: the main checkout belongs to everybody, so an agent works in a worktree of its own.
//!
//! The main checkout is the one whose `.git` is the common folder of the repository the rules are of; a clone somewhere else is none. The
//! main session keeps it current: `pull`, `merge --ff-only`, `branch -d` of a merged branch and a push pass for it, not for a subagent.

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
    if matches!(first, "-h" | "--help") {
        return false;
    }
    match git.command {
        "checkout" | "switch" | "commit" | "merge" | "rebase" | "reset" | "push"
        | "cherry-pick" | "revert" | "am" | "pull" | "restore" | "update-ref" => true,
        "clean" => !has(&["--dry-run"]) && !git.texts().any(|t| short(t, 'n')),
        "stash" => !matches!(first, "list" | "show"),
        "branch" => has(&[
            "-D", "-d", "-m", "-M", "--delete", "--move", "--force", "-f", "-C", "-c", "--copy",
        ]),
        "tag" => {
            names_a_tag(git)
                && !git.texts().any(|t| short(t, 'n'))
                && !has(&[
                    "-l",
                    "--list",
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

/// `letter` among the short options of `text` that stand before one with a value (`-e pattern`, `-m text`...).
fn short(text: &str, letter: char) -> bool {
    let flags = text.strip_prefix('-').filter(|t| !t.starts_with('-'));
    flags.is_some_and(|t| {
        t.chars()
            .take_while(|c| !"emFu".contains(*c))
            .any(|c| c == letter)
    })
}

/// Whether a `git tag` has more than options for how it lists: without a name it only shows the tags.
fn names_a_tag(git: &Git) -> bool {
    let mut words = git.texts();
    while let Some(word) = words.next() {
        match word {
            "--sort" | "--format" => {
                words.next();
            }
            _ if word.starts_with("--sort=") || word.starts_with("--format=") => {}
            _ => return true,
        }
    }
    false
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::try_out::verdict;

    /// `try_out`'s machine cannot say which checkout a folder is in: that is no yes.
    #[test]
    fn a_folder_whose_checkout_is_not_known_is_refused_with_the_cause() {
        let said = verdict(&NoMainCheckoutWrites, "git -C /x commit -m a").unwrap();
        assert!(said.contains("is not known: it cannot be read"), "{said}");
        let said = verdict(&NoMainCheckoutWrites, "git -C \"$(pwd)\" commit -m a").unwrap();
        assert!(said.contains("does not show in which folder"), "{said}");
        assert_eq!(verdict(&NoMainCheckoutWrites, "git -C /x log"), None);
    }
}
