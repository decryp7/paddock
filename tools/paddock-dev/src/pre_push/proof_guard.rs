//! The guard of red proofs (roadmap 1810). A red proof is a branch `measure/*`: its own tool may have guards taken out, so main's tool
//! checks it, and only with rows that run none of its code (`gate_rows::RowKind::reads_only`).
//!
//! The git hook decides which tool starts, before any does (`tools/githooks/pre-push`). This guard stands behind it: with an older hook, or
//! none of ours, the worktree's own tool runs, and it refuses. It also keeps a red proof alone in its push. A red proof in a worktree
//! without a branch that is pushed under another name cannot be recognised here either.

use crate::trailers::MEASURE_PREFIX;
use paddock_cli::Exit;
use std::path::Path;

/// The branch that is checked out in `root` as a full ref; `None` when none is.
fn branch_of(root: &Path) -> Result<Option<String>, String> {
    let out = crate::git_env::git()
        .arg("-C")
        .arg(root)
        .args(["symbolic-ref", "--quiet", "HEAD"])
        .output()
        .map_err(|e| format!("git could not be run: {e}"))?;
    match out.status.code() {
        Some(0) => Ok(Some(String::from_utf8_lossy(&out.stdout).trim().to_string())),
        Some(1) => Ok(None),
        _ => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    }
}

/// The refusal of the push in git's lines `stdin` from the checkout `root`, or `None`: no red proof is in it, or it goes alone and
/// `mains_tool` says that this program is main's.
pub fn check(root: &Path, stdin: &str, mains_tool: &dyn Fn() -> Result<(), String>) -> Option<(Exit, String)> {
    let branch = match branch_of(root) {
        Ok(b) => b.unwrap_or_default(),
        Err(why) => {
            return Some((
                Exit::NotMeasured,
                format!(
                    "::error::pre-push: refused: git cannot say which branch is checked out in {}, so whether this is a red proof (measure/*) is not known: {why}. Next step: run git status there, repair what it names, then push again.",
                    root.display()
                ),
            ));
        }
    };
    let sent: Vec<(&str, &str)> = stdin
        .lines()
        .filter_map(|l| match l.split_whitespace().collect::<Vec<_>>()[..] {
            [local, sha, remote, _] if !super::main_guard::is_zero(sha) => Some((local, remote)),
            _ => None,
        })
        .collect();
    let proof = |r: &str| r.starts_with(MEASURE_PREFIX);
    if !proof(&branch) && !sent.iter().any(|(local, remote)| proof(local) || proof(remote)) {
        return None;
    }
    let others: Vec<&str> = sent.iter().map(|(_, remote)| *remote).filter(|r| !proof(r)).collect();
    if !others.is_empty() {
        return Some((
            Exit::Findings,
            format!(
                "::error::pre-push: refused: a red proof (measure/*) is pushed alone and to a measure/ name, and this push also sends something to {}. Next step: push the measure/ branch by itself; push the rest from a worktree whose branch is not measure/*.",
                others.join(", ")
            ),
        ));
    }
    let why = mains_tool().err()?;
    Some((
        Exit::NotMeasured,
        format!(
            "::error::pre-push: refused: main's tool checks a red proof (measure/*), because its own may have guards taken out, and {why}. Next step: run ./dev hooks install once in a checkout of origin/main, then push again; or push the commit from such a checkout: git push origin <sha>:refs/heads/measure/<name>."
        ),
    ))
}

/// Whether a tool built from `own` (`None`: it does not know) is the one of `main`.
pub fn is_mains(own: Option<&str>, main: &str) -> Result<(), String> {
    match own {
        Some(own) if own == main => Ok(()),
        own => Err(format!("this one ({}) is not main's ({main})", own.unwrap_or("of unknown origin"))),
    }
}

#[cfg(test)]
mod tests {
    use super::is_mains;

    #[test]
    fn only_the_tool_built_from_mains_inputs_is_mains() {
        assert_eq!(is_mains(Some("a"), "a"), Ok(()));
        assert!(is_mains(Some("b"), "a").unwrap_err().contains("(b) is not main's (a)"));
        assert!(is_mains(None, "a").is_err());
    }
}
