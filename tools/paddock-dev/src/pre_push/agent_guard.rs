//! What a coding agent may not push: a branch or tag that exists on the server is neither replaced nor deleted. A typed `git push` is judged by
//! its words before it starts ([`paddock_run::rules`]); this looks at the commits, so it also sees a push that a script starts. What is
//! forbidden, and why, stands once ([`paddock_run::rules::push`]).
//!
//! Who asks is told by the agent's sign ([`paddock_run::rules::AGENT_VAR`]); a person pushes as before. New branches and tags pass, and so do
//! refs that are neither (the reservations below `refs/paddock/`). Main is [`super::main_guard`]'s, which refuses both for everybody.
//!
//! It does not see `git push --no-verify`, nor a push with other hooks: `./dev ci dispatch` replaces its own `trial/...` branch that way.

use super::main_guard::{MAIN_REF, is_zero};
use crate::git::Git;
use crate::git_ask::Ancestry;
use paddock_cli::Exit;
use paddock_run::rules::push::Harm;
use std::path::Path;

/// The refusal for the pushed lines in `stdin` (githooks(5), "pre-push"), or `None` when nothing in them does harm.
pub fn check(root: &Path, stdin: &str) -> Option<(Exit, String)> {
    let not_known = |why: String| Some((Exit::NotMeasured, format!("::error::pre-push: refused: {why}")));
    for line in stdin.lines().filter(|l| !l.trim().is_empty()) {
        let [_, new, name, old] = line.split_whitespace().collect::<Vec<_>>()[..] else {
            return not_known(format!(
                "a line of the push could not be read ({line:?}), so what it does to the server is not known. Next step: push again; report it if git sent this line."
            ));
        };
        let of_others = name.starts_with("refs/heads/") || name.starts_with("refs/tags/");
        if !of_others || name == MAIN_REF || (is_zero(old) && !is_zero(new)) || old == new {
            continue;
        }
        let harm = if is_zero(new) {
            Harm::Delete
        } else if name.starts_with("refs/tags/") {
            // A tag names one commit for good.
            Harm::Force
        } else {
            match Git::new(root).is_ancestor(old, new).and_then(Ancestry::known) {
                Ok(true) => continue,
                Ok(false) => Harm::Force,
                Err(why) => {
                    return not_known(format!(
                        "whether this push replaces commits of {name} is not known: git cannot compare {old}, which the server has, with yours ({why}). Next step: git fetch origin, then push again."
                    ));
                }
            }
        };
        return Some((
            Exit::Findings,
            format!(
                "::error::pre-push: refused by the command rule `{}` ({name}): {} Next step: {}",
                harm.rule(),
                harm.reason(),
                harm.next()
            ),
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::git_text;

    const NONE: &str = "0000000000000000000000000000000000000000";

    /// one-two, and `side` beside two.
    fn repo() -> (tempfile::TempDir, [String; 3]) {
        let d = tempfile::tempdir().unwrap();
        let git = |a: &[&str]| git_text(d.path(), a).unwrap_or_else(|| panic!("git {a:?}"));
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "t@t"]);
        git(&["config", "user.name", "t"]);
        let commit = |name: &str| {
            git(&["commit", "-q", "--allow-empty", "-m", name]);
            git(&["rev-parse", "HEAD"]).trim().to_string()
        };
        let (one, two) = (commit("one"), commit("two"));
        git(&["checkout", "-q", "-b", "side", &one]);
        let side = commit("side");
        (d, [one, two, side])
    }

    #[test]
    fn a_branch_or_tag_that_is_there_is_neither_replaced_nor_deleted() {
        let (d, [one, two, side]) = repo();
        let gone = "1".repeat(40);
        type Row<'a> = (&'a str, &'a str, &'a str, Option<(Exit, &'a str)>);
        let rows: &[Row] = &[
            // The new commit, the ref, the commit the server has, and the answer.
            (&two, "refs/heads/x", &one, None),
            (&two, "refs/heads/x", NONE, None),
            (&two, "refs/tags/v1", NONE, None),
            (&two, "refs/heads/x", &two, None),
            (&side, "refs/heads/x", &two, Some((Exit::Findings, "no-force-push"))),
            (&one, "refs/heads/x", &two, Some((Exit::Findings, "no-force-push"))),
            (&two, "refs/tags/v1", &one, Some((Exit::Findings, "no-force-push"))),
            (NONE, "refs/heads/x", &two, Some((Exit::Findings, "no-remote-delete"))),
            (NONE, "refs/tags/v1", &two, Some((Exit::Findings, "no-remote-delete"))),
            (&two, "refs/heads/x", &gone, Some((Exit::NotMeasured, "git fetch"))),
            // Reservations of ids and ports are taken and given back.
            (NONE, "refs/paddock/ports/4300", &two, None),
            // Main has a guard of its own.
            (NONE, MAIN_REF, &two, None),
        ];
        for (new, name, old, want) in rows {
            let line = format!("refs/heads/l {new} {name} {old}\n");
            let got = check(d.path(), &line);
            let got = got.as_ref().map(|(exit, text)| (*exit, text.as_str()));
            match (got, want) {
                (None, None) => {}
                (Some((exit, text)), Some((want, part))) => assert!(exit == *want && text.contains(part), "{line}{text}"),
                _ => panic!("{line}{got:?}"),
            }
        }
        // One of several, and a line that git would not send.
        let two_lines = format!("refs/heads/a {two} refs/heads/a {one}\n(delete) {NONE} refs/heads/b {one}\n");
        assert!(check(d.path(), &two_lines).is_some());
        assert_eq!(check(d.path(), "refs/heads/a").map(|r| r.0), Some(Exit::NotMeasured));
        assert_eq!(check(d.path(), ""), None);
    }
}
