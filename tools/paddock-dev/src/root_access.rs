//! `./dev` checks at its start that the worktree root can be read (user decision 421). macOS Privacy & Security can drop the grant for
//! the dev disk while the tool runs; a later `read_dir` or `create` then fails with a bare `Operation not permitted` far from its cause.
//! The check is one `read_dir` of the root the git config `paddock.worktreeRoot` (or `PADDOCK_WORKTREE_ROOT`) names, never a path written
//! here (ER-62). A root that is not configured or does not exist yet is not this check's business (the commands that need it say so);
//! only a root that exists and cannot be read stops the tool, with one line naming the cause and the fix.
//! `ci runner-health` is exempt: it is the program that tells the user the disk is lost.

use crate::worktree::git::Repo;
use paddock_ci_config::settings::PADDOCK_WORKTREE_ROOT;
use paddock_cli::{CliError, Exit};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// The pure verdict: `None` when the root is fine or absent, else the one-line message for what `result` (a `read_dir`) said.
pub fn verdict(root: &Path, result: &std::io::Result<()>) -> Option<String> {
    match result {
        Ok(()) => None,
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => Some(format!(
            "the worktree root {} cannot be read ({e}). Next step: on macOS grant the terminal, or the app that started ./dev, access to \
             that disk in System Settings > Privacy & Security > Files and Folders (or Full Disk Access); then run the command again.",
            root.display()
        )),
    }
}

/// Reads the root's folder once (the one file-system touch of the check).
pub fn read_root(root: &Path) -> std::io::Result<()> {
    std::fs::read_dir(root).map(|_| ())
}

/// The configured worktree root of the repository at `from`: the variable first (no process), then git config.
pub fn configured_root(from: &Path, env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if let Some(v) = env(PADDOCK_WORKTREE_ROOT.name).filter(|v| !v.trim().is_empty()) {
        return Some(PathBuf::from(v.trim()));
    }
    let repo = Repo::discover(from).ok()?;
    crate::worktree::ops::resolve_root(&repo, None, env).ok()
}

/// The start check with its ports given: `root` (what is configured) and the reader. `Err` stops the tool.
pub fn check_with(root: Option<PathBuf>, read: &dyn Fn(&Path) -> std::io::Result<()>) -> Result<(), CliError> {
    let Some(root) = root else { return Ok(()) };
    match verdict(&root, &read(&root)) {
        None => Ok(()),
        Some(m) => Err(CliError::new(Exit::NotMeasured, format!("::error::{m}"))),
    }
}

/// The check `./dev` runs at start, on the real file system.
pub fn check_at_start(from: &Path, env: &dyn Fn(&str) -> Option<String>) -> Result<(), CliError> {
    check_with(configured_root(from, env), &read_root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_root_and_an_unconfigured_one_pass_and_a_readable_one_passes() {
        let tmp = tempfile::tempdir().expect("tmp");
        assert!(check_with(None, &read_root).is_ok());
        assert!(check_with(Some(tmp.path().join("not-made-yet")), &read_root).is_ok());
        assert!(check_with(Some(tmp.path().to_path_buf()), &read_root).is_ok());
    }

    #[test]
    fn a_denied_root_stops_with_the_cause_and_the_fix_on_one_line() {
        let denied = |_: &Path| Err(std::io::Error::from(ErrorKind::PermissionDenied));
        let scratch = tempfile::tempdir().expect("tmp");
        let root = scratch.path().join("disk").join("wt");
        let e = check_with(Some(root.clone()), &denied).expect_err("denied");
        assert_eq!(e.exit, Exit::NotMeasured);
        assert!(!e.message.contains('\n'), "{}", e.message);
        assert!(
            e.message.contains(&root.display().to_string())
                && e.message.contains("permission denied")
                && e.message.contains("Privacy & Security")
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_temporary_folder_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("tmp");
        let root = tmp.path().join("wt");
        std::fs::create_dir(&root).expect("mk");
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o000)).expect("chmod");
        let root_user = std::fs::read_dir(&root).is_ok();
        let got = check_with(Some(root.clone()), &read_root);
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).expect("chmod back");
        if !root_user {
            assert!(got.is_err(), "an unreadable root must stop the tool");
        }
    }

    #[test]
    fn the_variable_names_the_root_without_starting_git() {
        let scratch = tempfile::tempdir().expect("tmp");
        let named = scratch.path().join("from-env");
        let value = named.display().to_string();
        let env = |k: &str| (k == PADDOCK_WORKTREE_ROOT.name).then(|| value.clone());
        assert_eq!(configured_root(&scratch.path().join("not-a-repo"), &env), Some(named));
    }
}
