//! The guard of pushes to `refs/heads/main` (user, 2026-11-28; ER-49, ER-33): a push to main lands only a commit that
//! `ci landing-held` says may land (the complete green CI run on that exact commit, and rule 54 when it is due), and only as a
//! fast-forward. It reads git's pre-push lines (`<local ref> <local sha> <remote ref> <remote sha>`, githooks(5), "pre-push")
//! and asks [`super::known::Lookups::landing`], which is [`super::landing_held::landing_of`]: the one definition (ER-22).
//! A delete of main is refused (a landing is the only change main takes); deletes of other refs and every other ref are left
//! alone. Anything that cannot be read refuses (never a pass, ER-33).

use super::known::Lookups;
use super::train_split::Landing;
use paddock_cli::Exit;
use std::path::Path;

/// The remote ref the guard protects.
pub const MAIN_REF: &str = "refs/heads/main";

/// Whether `sha` is git's all-zero id (a new remote ref, or a delete when it is the local side).
pub(super) fn is_zero(sha: &str) -> bool {
    !sha.is_empty() && sha.bytes().all(|b| b == b'0')
}

/// Whether `ancestor` is an ancestor of `descendant`: `Err` when git cannot say (a commit missing here).
pub(super) fn is_ancestor(root: &Path, ancestor: &str, descendant: &str) -> Result<bool, String> {
    let out = crate::git_env::git()
        .arg("-C")
        .arg(root)
        .args(["merge-base", "--is-ancestor", ancestor, descendant])
        .output()
        .map_err(|e| format!("git could not be run: {e}"))?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    }
}

/// The refusal for the pushed lines in `stdin`, or `None` when no push to main is in them or every one may land. The exit is
/// `Findings` for a refusal that is a fact (not a fast-forward, red CI, another ref in the push) and `NotMeasured` for one that is not
/// held or could not be read. One `::error::` line, with the cause and the next step.
pub fn check(root: &Path, stdin: &str, look: &dyn Lookups) -> Option<(Exit, String)> {
    // Main goes alone (review P2-2, ER-33): the guard and the rows of a push to main judge main's commit only, so another ref in the same push
    // would ride along unchecked.
    let refs: Vec<&str> = stdin
        .lines()
        .filter_map(|l| {
            Some(l.split_whitespace().collect::<Vec<_>>())
                .filter(|f| f.len() == 4)
                .map(|f| f[2])
        })
        .collect();
    if refs.contains(&MAIN_REF) && refs.iter().any(|r| *r != MAIN_REF) {
        return Some((
            Exit::Findings,
            format!(
                "::error::pre-push: refused: this push carries {MAIN_REF} and another ref ({}); main is pushed alone, because only main's commit is judged. Next step: git push origin <sha>:main, then push the other ref in its own push.",
                refs.iter().filter(|r| **r != MAIN_REF).copied().collect::<Vec<_>>().join(", ")
            ),
        ));
    }
    for line in stdin.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.is_empty() {
            continue;
        }
        let [local_ref, local, remote_ref, remote] = f[..] else {
            return Some((
                Exit::NotMeasured,
                format!(
                    "::error::pre-push: refused: a line of the push could not be read ({line:?}), so whether it is a push to main is not measured. Next step: push again; report it if git sent this line."
                ),
            ));
        };
        if remote_ref != MAIN_REF {
            continue;
        }
        if is_zero(local) {
            return Some((
                Exit::Findings,
                format!(
                    "::error::pre-push: refused: this push deletes {MAIN_REF}; main changes only by a landing (a fast-forward of a landing-held commit). Next step: delete the branch you meant, not main."
                ),
            ));
        }
        if let Some(why) = crate::trailers::measurement_refusal(local_ref) {
            return Some((Exit::Findings, format!("::error::pre-push: refused: {why}")));
        }
        if !is_zero(remote) {
            match is_ancestor(root, remote, local) {
                Ok(true) => {}
                Ok(false) => {
                    return Some((
                        Exit::Findings,
                        format!(
                            "::error::pre-push: refused: the push to main is not a fast-forward ({remote} is not an ancestor of {local}). Next step: merge origin/main into the branch, let it land through its train, and push the result."
                        ),
                    ));
                }
                Err(why) => {
                    return Some((
                        Exit::NotMeasured,
                        format!(
                            "::error::pre-push: refused: whether the push to main is a fast-forward could not be read ({why}). Next step: git fetch origin, then push again."
                        ),
                    ));
                }
            }
        }
        match look.landing(local) {
            Landing::Landable => {}
            Landing::Refused(why) => {
                return Some((
                    Exit::Findings,
                    format!(
                        "::error::pre-push: refused: {local} may not land on main: {why}. Next step: fix it and get a complete green run on that commit (./dev ci landing-held --sha {local})."
                    ),
                ));
            }
            Landing::NotHeld(why) => {
                return Some((
                    Exit::NotMeasured,
                    format!(
                        "::error::pre-push: refused: {local} is not held for landing on main: {why}. Next step: wait for or run the checks, then ./dev ci landing-held --sha {local} must say it may land."
                    ),
                ));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::git_text;
    use std::path::PathBuf;

    /// The landing answer of a fake CI (and rule 54); nothing else is looked up.
    struct Fake(Landing);
    impl Lookups for Fake {
        fn ls_remote(&self, _: &str) -> Option<String> {
            None
        }
        fn ci_green(&self, _: &str) -> Result<u64, String> {
            Err("not used by the guard".into())
        }
        fn landing(&self, _: &str) -> Landing {
            self.0.clone()
        }
        fn mains_tool(&self) -> Result<(), String> {
            Err("not used by the guard".into())
        }
    }

    /// main: one-two; `side` forks from one (so two is not its ancestor).
    fn repo() -> (tempfile::TempDir, PathBuf, String, String, String) {
        let d = tempfile::tempdir().unwrap();
        let r = d.path().join("r");
        std::fs::create_dir(&r).unwrap();
        let git = |a: &[&str]| git_text(&r, a).unwrap_or_else(|| panic!("git {a:?}"));
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "t@t"]);
        git(&["config", "user.name", "t"]);
        let commit = |f: &str| {
            std::fs::write(r.join(f), f).unwrap();
            git(&["add", f]);
            git(&["commit", "-q", "-m", f]);
            git(&["rev-parse", "HEAD"]).trim().to_string()
        };
        let one = commit("one");
        let two = commit("two");
        git(&["checkout", "-q", "-b", "side", &one]);
        let side = commit("side");
        (d, r, one, two, side)
    }

    fn line(local_ref: &str, local: &str, remote_ref: &str, remote: &str) -> String {
        format!("{local_ref} {local} {remote_ref} {remote}\n")
    }
    fn zero() -> String {
        "0".repeat(40)
    }

    /// Decision 268 (ER-33): a line the guard cannot read is not measured and refuses; it is never skipped as "not about main".
    #[test]
    fn a_line_the_guard_cannot_read_refuses_not_measured_naming_the_line() {
        let (_d, r, one, two, _) = repo();
        let input = format!("{}refs/heads/x only three\n", line("refs/heads/main", &two, MAIN_REF, &one));
        let (exit, text) = check(&r, &input, &Fake(Landing::Landable)).expect("an unreadable line refuses");
        assert_eq!(exit, Exit::NotMeasured, "{text}");
        assert!(text.contains("refs/heads/x only three") && text.contains("::error::"), "{text}");
        assert_eq!(text.lines().count(), 1, "{text}");
    }

    #[test]
    fn a_fast_forward_of_a_landing_held_commit_passes() {
        let (_d, r, one, two, _) = repo();
        let got = check(&r, &line("refs/heads/main", &two, MAIN_REF, &one), &Fake(Landing::Landable));
        assert_eq!(got, None);
    }

    /// Decision 939: a measurement branch was pushed with the fast rows only and never lands, not even by `git push origin measure/x:main`.
    #[test]
    fn a_measurement_branch_is_not_pushed_to_main() {
        let (_d, r, one, two, _) = repo();
        let l = Fake(Landing::Landable);
        let (exit, text) = check(&r, &line("refs/heads/measure/x", &two, MAIN_REF, &one), &l).expect("refused");
        assert_eq!(exit, Exit::Findings);
        assert!(text.contains("measurement branch") && text.contains("Next step"), "{text}");
        assert!(text.starts_with("::error::pre-push: refused:") && !text.contains('\n'), "{text}");
        // The control: the same commit from another ref may land.
        assert_eq!(check(&r, &line("refs/heads/fix/x", &two, MAIN_REF, &one), &l), None);
    }

    #[test]
    fn a_commit_without_a_green_run_is_refused_with_its_cause_and_next_step() {
        let (_d, r, one, two, _) = repo();
        let why = "CI: no complete run of ci.yml on it".to_string();
        let (exit, text) = check(
            &r,
            &line("refs/heads/x", &two, MAIN_REF, &one),
            &Fake(Landing::NotHeld(why.clone())),
        )
        .unwrap();
        assert_eq!(exit, Exit::NotMeasured);
        assert_eq!(
            text,
            format!(
                "::error::pre-push: refused: {two} is not held for landing on main: {why}. Next step: wait for or run the checks, then ./dev ci landing-held --sha {two} must say it may land."
            )
        );
        let (exit, text) = check(
            &r,
            &line("refs/heads/x", &two, MAIN_REF, &one),
            &Fake(Landing::Refused("CI is not green: red".into())),
        )
        .unwrap();
        assert_eq!(exit, Exit::Findings);
        assert!(
            text.contains(&format!("{two} may not land on main: CI is not green: red")),
            "{text}"
        );
    }

    #[test]
    fn a_non_fast_forward_is_refused_even_when_the_commit_may_land() {
        let (_d, r, _one, two, side) = repo();
        let (exit, text) = check(&r, &line("refs/heads/side", &side, MAIN_REF, &two), &Fake(Landing::Landable)).unwrap();
        assert_eq!(exit, Exit::Findings);
        assert_eq!(
            text,
            format!(
                "::error::pre-push: refused: the push to main is not a fast-forward ({two} is not an ancestor of {side}). Next step: merge origin/main into the branch, let it land through its train, and push the result."
            )
        );
    }

    #[test]
    fn a_remote_commit_git_cannot_find_or_an_unreadable_verdict_refuses_never_passes() {
        let (_d, r, one, two, _) = repo();
        let missing = "1".repeat(40);
        let (exit, text) = check(&r, &line("refs/heads/x", &two, MAIN_REF, &missing), &Fake(Landing::Landable)).unwrap();
        assert_eq!(exit, Exit::NotMeasured);
        assert!(text.contains("could not be read") && text.contains("git fetch origin"), "{text}");
        let unread = Landing::NotHeld("CI: GITEA_TOKEN is not set, so the runs cannot be read".into());
        let (exit, text) = check(&r, &line("refs/heads/x", &two, MAIN_REF, &one), &Fake(unread)).unwrap();
        assert_eq!(exit, Exit::NotMeasured);
        assert!(text.contains("GITEA_TOKEN is not set"), "{text}");
    }

    /// Review P2-2: a push of main beside another ref is refused with the next step, even when main's commit may land.
    #[test]
    fn main_goes_alone() {
        let (_d, r, one, two, _) = repo();
        let l = Fake(Landing::Landable);
        let main = line("refs/heads/x", &two, MAIN_REF, &one);
        let both = format!("{main}{}", line("refs/heads/y", &two, "refs/heads/y", &zero()));
        let (exit, text) = check(&r, &both, &l).expect("refused");
        assert_eq!(exit, Exit::Findings);
        assert!(text.contains("refs/heads/y") && text.contains("Next step"), "{text}");
        // The control: main alone passes with the same landing.
        assert_eq!(check(&r, &main, &l), None);
    }

    #[test]
    fn a_new_main_needs_a_landing_too() {
        let (_d, r, _one, two, _) = repo();
        let l = line("refs/heads/x", &two, MAIN_REF, &zero());
        assert_eq!(check(&r, &l, &Fake(Landing::Landable)), None);
        assert!(check(&r, &l, &Fake(Landing::NotHeld("x".into()))).is_some());
    }

    #[test]
    fn other_branches_tags_and_deletes_are_unaffected() {
        let (_d, r, one, two, side) = repo();
        let never = Fake(Landing::NotHeld("must not matter".into()));
        for l in [
            line("refs/heads/x", &two, "refs/heads/feat/x", &zero()),
            line("refs/heads/x", &side, "refs/heads/train/t", &two),
            line("refs/heads/x", &two, "refs/heads/main2", &one),
            line("refs/tags/v1.0.0", &two, "refs/tags/v1.0.0", &zero()),
            line("(delete)", &zero(), "refs/heads/old", &two),
            String::new(),
        ] {
            assert_eq!(check(&r, &l, &never), None, "{l}");
        }
    }

    /// Nothing but a landing changes main: a delete of it is refused whatever else the push carries, with the reason and next step.
    #[test]
    fn deleting_main_is_refused_alone_or_among_other_refs() {
        let (_d, r, _one, two, _) = repo();
        let never = Fake(Landing::Landable);
        let del = line("(delete)", &zero(), MAIN_REF, &two);
        let (exit, text) = check(&r, &del, &never).unwrap();
        assert_eq!(exit, Exit::Findings);
        assert!(
            text.starts_with("::error::pre-push: refused: this push deletes refs/heads/main;")
                && text.contains("Next step:")
                && !text.contains('\n'),
            "{text}"
        );
        let mixed = line("refs/heads/a", &two, "refs/heads/feat/a", &zero()) + &del;
        assert_eq!(check(&r, &mixed, &never).map(|(e, _)| e), Some(Exit::Findings));
    }

    #[test]
    fn main_is_found_among_several_refs_of_one_push() {
        let (_d, r, one, two, _) = repo();
        let l = line("refs/heads/a", &two, "refs/heads/feat/a", &zero()) + &line("refs/heads/b", &two, MAIN_REF, &one);
        assert!(check(&r, &l, &Fake(Landing::NotHeld("x".into()))).is_some());
        // Main goes alone (`main_goes_alone`): even a landable main is refused beside another ref.
        assert_eq!(check(&r, &l, &Fake(Landing::Landable)).map(|(e, _)| e), Some(Exit::Findings));
    }
}
