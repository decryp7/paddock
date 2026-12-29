//! `build-dir`: the build folder of the worktree the caller is in, made and recorded in one step (user decision 235, 2026-12-03).
//!
//! Agents passed their own `--config build.target-dir=<dev-targets>/<name>-<workspace>` folders; those had no owner record, so
//! `drop` and `disk clean` never found them and 267 of 280 worktrees left theirs behind. The folder's name and record now come
//! from one place: [`crate::kept_folders::worktree_key`] names it and [`crate::kept_folders::record_owner`] links it to the worktree,
//! so [`crate::kept_folders::evict_for_worktree`] removes it with the worktree (ER-51, ER-22: no second mechanism).

use super::git::{Repo, git_at, key};
use super::ops::{check_name, dev_targets, git_failure};
use paddock_ci_config::settings::PADDOCK_AGENT_ID;
use paddock_cli::{CliError, Report};
use serde_json::json;
use std::path::{Path, PathBuf};

/// The worktree that holds `cwd`: git's top level, never the primary checkout (nobody builds there).
pub fn worktree_of(repo: &Repo, cwd: &Path) -> Result<PathBuf, CliError> {
    let top = git_at(cwd)
        .text(&["rev-parse", "--show-toplevel"])
        .map_err(git_failure)
        .map_err(|e| e.with_hint("Run it inside your own worktree."))?;
    let top = PathBuf::from(top.trim());
    if key(&top) == key(&repo.primary) {
        return Err(CliError::refused("This is the primary checkout; nobody builds there.")
            .with_hint("Run it in your own worktree (`./dev worktree add`)."));
    }
    Ok(top)
}

/// The folder for `workspace` in `worktree` under `dev_targets`: `<dev-targets>/<worktree key>-<workspace>`.
pub fn folder_for(dev_targets: &Path, worktree: &Path, workspace: &str) -> PathBuf {
    dev_targets.join(format!("{}-{workspace}", crate::kept_folders::worktree_key(worktree)))
}

/// The current worktree and its recorded build folder for `workspace`, made in one step (an existing record is only touched): what
/// `build-dir` prints and what other commands that build for the worktree (`./dev debrief test-setup`) use, so the folder has one
/// derivation (ER-22).
pub fn folder(repo: &Repo, workspace: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<(PathBuf, PathBuf), CliError> {
    check_name(workspace)?;
    let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("Cannot read the current folder: {e}.")))?;
    let worktree = worktree_of(repo, &cwd)?;
    let targets = dev_targets(repo, env)?;
    let dir = folder_for(&targets, &worktree, workspace);
    let owner = env(PADDOCK_AGENT_ID.name)
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "worktree-build".to_string());
    crate::kept_folders::record_owner(&dir, &owner, &worktree)
        .map_err(|e| CliError::failure(e).with_hint("Check the dev-targets folder is writable."))?;
    Ok((worktree, dir))
}

/// `build-dir <workspace>`: makes the folder, gives it the owner record that links it to the current worktree (an existing record is
/// only touched) and prints its path, nothing else, so `--config build.target-dir="$(./dev worktree build-dir crates)"` works.
pub fn run(repo: &Repo, workspace: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<Report, CliError> {
    let (worktree, dir) = folder(repo, workspace, env)?;
    Ok(Report::new(
        json!({"path": dir.display().to_string(), "worktree": key(&worktree), "workspace": workspace}),
        dir.display().to_string(),
    ))
}

/// `scratch-dir`: makes the worktree's agent scratch folder (owner record kind scratch, linked to the worktree) and prints its path,
/// nothing else (roadmap 1683: agent notes and copies went to `<dev-targets>/runs`, which nothing ever removed them from).
pub fn scratch(repo: &Repo, env: &dyn Fn(&str) -> Option<String>) -> Result<Report, CliError> {
    crate::gm::hit(321);
    let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("Cannot read the current folder: {e}.")))?;
    crate::gm::hit(322);
    let worktree = worktree_of(repo, &cwd)?;
    crate::gm::hit(323);
    let dir = dev_targets(repo, env)?
        .join(crate::kept_folders::SCRATCH_CONTAINER)
        .join(crate::kept_folders::worktree_key(&worktree));
    crate::gm::hit(324);
    if crate::gm::on(325) {
        crate::kept_folders::record_scratch(&dir, &worktree)
            .map_err(|e| CliError::failure(e).with_hint("Check the dev-targets folder is writable."))?;
    }
    crate::gm::hit(326);
    Ok(Report::new(
        json!({"path": dir.display().to_string(), "worktree": key(&worktree)}),
        dir.display().to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_carries_the_worktree_key_and_the_workspace() {
        let d = tempfile::tempdir().unwrap();
        let (targets, one, two) = (d.path().join("t"), d.path().join("w/one"), d.path().join("w/two"));
        let a = folder_for(&targets, &one, "crates");
        let b = folder_for(&targets, &two, "crates");
        assert_ne!(a, b, "two worktrees never share a folder");
        assert!(a.to_string_lossy().ends_with("-crates") && a.starts_with(&targets), "{a:?}");
    }
}
