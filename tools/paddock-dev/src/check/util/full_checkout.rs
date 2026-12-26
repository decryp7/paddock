//! A sparse checkout that lacks folders the gates read makes conformance fail with a bare ENOENT, and agents then add folders one
//! by one. This says it once, with the folders and the fix (ER-27). It compares the tracked folders (the top level, and the
//! children of `apps/`) with the disk, so it needs no list of what the gates read. The port of `util/full-checkout.mjs`.

use paddock_ci_config::settings::PADDOCK_ALLOW_SPARSE;
use paddock_proc::{Limits, run_bounded};
use std::path::Path;
use std::time::Duration;

/// What git answered; `None` when it did not run or ended badly (`git config --get` does for a key nobody set).
fn git(root: &Path, args: &[&str]) -> Result<Option<String>, paddock_proc::Cut> {
    let mut cmd = crate::git_env::git();
    cmd.arg("-C").arg(root).args(args);
    match run_bounded(cmd, Limits::new(Duration::from_secs(60)).max_output(1 << 24)) {
        Ok(out) if out.success() => out.stdout().text().map(Some),
        Ok(_) | Err(_) => Ok(None),
    }
}

/// `None` when `root` is not a sparse checkout or has every tracked folder, else the `::error::` line to print. A workflow run
/// (`GITHUB_ACTIONS=true`) is never judged (CI checks out sparse on purpose); `PADDOCK_ALLOW_SPARSE` skips the check elsewhere.
pub fn problem(root: &Path, env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    if env("GITHUB_ACTIONS").as_deref() == Some("true") || env(PADDOCK_ALLOW_SPARSE.name).is_some_and(|v| !v.is_empty()) {
        return None;
    }
    let not_known = |cut| format!("::error::Whether this checkout has every folder the gates read is not known: {cut}.");
    match git(root, &["config", "--get", "core.sparseCheckout"]) {
        Ok(Some(sparse)) if sparse.trim() == "true" => {}
        Ok(_) => return None,
        Err(cut) => return Some(not_known(cut)),
    }
    let mut folders: Vec<String> = Vec::new();
    for args in [
        ["ls-tree", "-d", "--name-only", "HEAD"].as_slice(),
        &["ls-tree", "-d", "--name-only", "HEAD", "apps/"],
    ] {
        match git(root, args) {
            Ok(listed) => folders.extend(listed?.split('\n').map(|f| f.trim().to_string())),
            Err(cut) => return Some(not_known(cut)),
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
