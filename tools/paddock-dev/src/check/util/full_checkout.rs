//! A sparse checkout that lacks folders the gates read makes conformance fail with a bare ENOENT, and agents then add folders one
//! by one. This says it once, with the folders and the fix (ER-27). It compares the tracked folders (the top level, and the
//! children of `apps/`) with the disk, so it needs no list of what the gates read. The port of `util/full-checkout.mjs`.

use paddock_ci_config::settings::PADDOCK_ALLOW_SPARSE;
use paddock_proc::{Limits, run_bounded};
use std::path::Path;

/// What git answered; `None` for its exit 1 (`git config --get` for a key that nobody set). `Err`: why there is no answer.
fn git(root: &Path, args: &[&str]) -> Result<Option<String>, String> {
    let mut cmd = crate::git_env::git();
    cmd.arg("-C").arg(root).args(args);
    match run_bounded(cmd, Limits::hang_guarded().max_output(1 << 24)) {
        Ok(out) if out.success() => out.stdout().text().map(Some).map_err(|cut| cut.to_string()),
        Ok(out) if matches!(out.outcome, paddock_proc::Outcome::Exited(s) if s.code() == Some(1)) => Ok(None),
        Ok(out) => {
            let words = out.stderr().last_words();
            Err(format!(
                "git {}: {}",
                args.first().unwrap_or(&""),
                out.unfinished().unwrap_or(words.trim())
            ))
        }
        Err(e) => Err(format!("git cannot be run: {e}")),
    }
}

/// `None` when `root` is not a sparse checkout or has every tracked folder, else the `::error::` line to print. A workflow run
/// (`GITHUB_ACTIONS=true`) is never judged (CI checks out sparse on purpose); `PADDOCK_ALLOW_SPARSE` skips the check elsewhere.
pub fn problem(root: &Path, env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    if env("GITHUB_ACTIONS").as_deref() == Some("true") || env(PADDOCK_ALLOW_SPARSE.name).is_some_and(|v| !v.is_empty()) {
        return None;
    }
    let not_known = |why: String| format!("::error::Whether this checkout has every folder the gates read is not known: {why}.");
    match git(root, &["config", "--get", "core.sparseCheckout"]) {
        Ok(Some(sparse)) if sparse.trim() == "true" => {}
        Ok(_) => return None,
        Err(why) => return Some(not_known(why)),
    }
    let mut folders: Vec<String> = Vec::new();
    for args in [
        ["ls-tree", "-d", "--name-only", "HEAD"].as_slice(),
        &["ls-tree", "-d", "--name-only", "HEAD", "apps/"],
    ] {
        match git(root, args) {
            Ok(listed) => folders.extend(listed?.split('\n').map(|f| f.trim().to_string())),
            Err(why) => return Some(not_known(why)),
        }
    }
    let mut missing: Vec<String> = Vec::new();
    for f in folders.into_iter().filter(|f| !f.is_empty()) {
        match root.join(&f).try_exists() {
            Ok(true) => {}
            Ok(false) if missing.contains(&f) => {}
            Ok(false) => missing.push(f),
            Err(e) => {
                return Some(format!(
                    "::error::Whether this checkout has {f}, which the gates read, is not known ({e}). Fix: give this user the right to look at it."
                ));
            }
        }
    }
    if missing.is_empty() {
        return None;
    }
    Some(format!(
        "::error::This checkout is sparse and lacks {}, which the gates read. Fix: run `git sparse-checkout disable`, or `git sparse-checkout add {}`. New worktrees from `./dev worktree add` are full checkouts.",
        missing.join(", "),
        missing.join(" ")
    ))
}

#[cfg(test)]
mod tests {
    use super::problem;

    /// Only git's exit 1 says that the checkout is not sparse. A git that fails (here for a folder that is not there) says nothing.
    #[test]
    fn a_git_that_fails_does_not_say_that_the_checkout_is_whole() {
        let t = tempfile::tempdir().unwrap();
        let said = problem(&t.path().join("gone"), &|_| None).expect("not known");
        assert!(said.contains("is not known: git config: "), "{said}");
        let made = paddock_testkit::TestCommand::new("git")
            .args(["init", "-q"])
            .arg(t.path())
            .output()
            .unwrap();
        assert!(made.status.success());
        assert_eq!(problem(t.path(), &|_| None), None);
    }
}
