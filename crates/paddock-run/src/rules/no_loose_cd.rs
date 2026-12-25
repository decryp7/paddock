//! no-loose-cd: what stands behind a `cd` runs only when the `cd` worked.
//!
//! Refused: `cd X;` or a line end with more behind it, `cd X || <something that goes on>`, and a git command that changes a repository behind a
//! `cd X && ...` that has ended. `set -e`, `cd X && ...`, `cd X || exit 1` and `git -C X` are the ways that hold.

use crate::rules::lex::{Item, Script, Sep};
use crate::rules::no_main_checkout_writes::writes;
use crate::rules::walk::Step;
use crate::rules::{Ask, Rule};

/// Refuses commands that run in the wrong folder when a `cd` failed.
pub struct NoLooseCd;

/// Words that only end a block.
const CLOSERS: &[&str] = &["fi", "done", "esac", "}"];

impl Rule for NoLooseCd {
    fn check(&self, ask: &Ask) -> Option<String> {
        let script = ask.script?;
        let goes_on = |k: usize| {
            let behind = &ask.steps[k + 1..];
            behind.iter().any(|s| !CLOSERS.contains(&s.program()))
        };
        for (k, step) in ask.steps.iter().enumerate() {
            let looked_at = step.program() == "cd" && !step.condition && !step.inner && !step.stops;
            let loose = match step.ends {
                Some(Sep::Semi | Sep::Newline) => goes_on(k),
                Some(Sep::Or) => !stops_when_it_fails(script, ask.steps, k),
                _ => false,
            };
            if looked_at && loose {
                let to = step.args().first().map_or("", |w| w.text.as_str());
                return Some(format!(
                    "If `cd {to}` fails, what stands behind it runs in the wrong folder."
                ));
            }
        }
        let (_, git) = ask
            .gits()
            .find(|(step, git)| step.astray && !git.placed && writes(git))?;
        Some(format!(
            "`git {}` stands behind a `cd ... &&` that has ended: if the `cd` failed, it runs in the wrong folder.",
            git.command
        ))
    }
}

/// Whether the shell ends when step `k`, which a `||` follows, fails: by `exit` or `return`, alone or in a `{ ...; }`.
pub(super) fn stops_when_it_fails(script: &Script, steps: &[Step], k: usize) -> bool {
    if steps[k].ends != Some(Sep::Or) {
        return false;
    }
    let mut open = 0;
    for step in &steps[k + 1..] {
        let words = match &script.items[step.at] {
            Item::Cmd(cmd) => &cmd.words[..cmd.words.len() - cmd.command().len()],
            _ => &[],
        };
        open += words.iter().filter(|w| w.text == "{").count();
        match step.program() {
            "exit" | "return" => return true,
            "}" => open = open.saturating_sub(1),
            _ => {}
        }
        if open == 0 {
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cd_holds_what_stands_behind_it_only_by_and_or_by_a_stop() {
        for (line, refused) in [
            ("cd /x; make", true),
            ("cd /x\nmake", true),
            ("(cd /x; make)", true),
            ("cd /x || echo no; make", true),
            ("cd /x || { echo no; }; make", true),
            ("cd /x && git fetch; git merge y", true),
            ("cd /x && git fetch\ngit commit -m a", true),
            ("cd /x && make", false),
            ("cd /x && make; echo done", false),
            ("cd /x && git fetch; git status", false),
            ("cd /x && git fetch; git -C /x merge y", false),
            ("cd /x || exit 1; make", false),
            ("cd /x || { echo no >&2; exit 1; }; make", false),
            (
                "cd /x || { if true; then { echo a; }; fi; exit 1; }\nmake",
                false,
            ),
            ("set -e; cd /x; make", false),
            ("if cd /x; then make; fi", false),
            ("cd /x;", false),
            ("cd /x\n", false),
            ("if true; then cd /x; fi", false),
            ("echo 'cd /x; make'", false),
        ] {
            let said = crate::rules::try_out::verdict(&NoLooseCd, line);
            assert_eq!(said.is_some(), refused, "{line:?}: {said:?}");
        }
    }
}
