//! no-loose-push: a push goes out only when the commit before it was made.
//!
//! A hook can refuse the commit; `git commit; git push` then pushes what was there before, and it looks as if all went well.

use crate::rules::lex::Sep;
use crate::rules::no_loose_cd::stops_when_it_fails;
use crate::rules::{Ask, Rule};

/// Refuses `git push` behind a `git commit` that is not joined to it by `&&`.
pub struct NoLoosePush;

impl Rule for NoLoosePush {
    fn check(&self, ask: &Ask) -> Option<String> {
        let script = ask.script?;
        // A commit whose failure would not stop what follows, and whether it is in the chain that is open.
        let (mut commit, mut chained) = (false, false);
        for (k, step) in ask.steps.iter().enumerate() {
            let git = crate::rules::git::Git::of(step, ask.see).filter(|_| !step.condition);
            match git.map(|g| g.command) {
                Some("push") if commit && !chained => {
                    return Some(
                        "This `git push` also runs when the `git commit` before it was refused; it then pushes something else.".into(),
                    );
                }
                Some("commit") if !step.stops && !stops_when_it_fails(script, ask.steps, k) => {
                    (commit, chained) = (true, true);
                }
                _ => {}
            }
            if matches!(step.ends, Some(Sep::Semi | Sep::Newline | Sep::Amp)) {
                chained = false;
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_push_is_joined_to_its_commit() {
        for (line, refused) in [
            ("git commit -m x; git push", true),
            ("git commit -m x\ngit push origin b", true),
            ("git commit -m x && echo ok; git push", true),
            ("git commit -m x || echo no; git push", true),
            ("git commit -m x && git push", false),
            ("git add . && git commit -m x && echo ok && git push", false),
            ("git commit -m x || exit 1; git push", false),
            ("git commit -m x || { echo no; exit 1; }\ngit push", false),
            ("set -e\ngit commit -m x\ngit push", false),
            ("git push; git commit -m x", false),
            ("if git commit -m x; then git push; fi", false),
        ] {
            let said = crate::rules::try_out::verdict(&NoLoosePush, line);
            assert_eq!(said.is_some(), refused, "{line:?}: {said:?}");
        }
    }
}
