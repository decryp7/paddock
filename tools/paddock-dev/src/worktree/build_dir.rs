//! `build-dir`: the build folder of the worktree the caller is in, made and recorded in one step (user decision 235, 2026-12-03).
//!
//! Agents passed their own `--config build.target-dir=<dev-targets>/<name>-<workspace>` folders; those had no owner record, so
//! `drop` and `disk clean` never found them and 267 of 280 worktrees left theirs behind. The folder's name and record now come
//! from one place: [`crate::kept_folders::worktree_key`] names it and [`crate::kept_folders::record_owner`] links it to the worktree,
//! so [`crate::kept_folders::evict_for_worktree`] removes it with the worktree (ER-51, ER-22: no second mechanism).

use super::git::{Repo, git_at, key};
use super::ops::{check_name, git_failure};
use paddock_ci_config::settings::PADDOCK_AGENT_ID;
use paddock_cli::{CliError, Report};
use paddock_env::{There, there};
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

/// The name of a workspace in the name of its build folder, from its path in the repository: `apps/debrief` is `debrief`, `tools/paddock-dev` is
/// `paddock-dev`, `apps/shell-demo/src-tauri` is `shell-demo-src-tauri`. A name stays as it is, so the push check and a builder who types one
/// share a folder.
pub fn workspace_name(workspace: &str) -> String {
    let path = workspace.trim_end_matches('/');
    ["apps/", "tools/"]
        .iter()
        .find_map(|group| path.strip_prefix(group))
        .unwrap_or(path)
        .replace('/', "-")
}

/// The folder for `workspace` in `worktree` under `dev_targets`: `<dev-targets>/<worktree key>-<workspace>`.
pub fn folder_for(dev_targets: &Path, worktree: &Path, workspace: &str) -> PathBuf {
    dev_targets.join(format!("{}-{workspace}", crate::kept_folders::worktree_key(worktree)))
}

/// The current worktree and its recorded build folder for `workspace`, made in one step (an existing record is only touched): what
/// `build-dir` prints and what other commands that build for the worktree (`./dev debrief test-setup`) use, so the folder has one
/// derivation (ER-22).
pub fn folder(repo: &Repo, workspace: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<(PathBuf, PathBuf), CliError> {
    let workspace = &workspace_name(workspace);
    check_name(workspace)?;
    let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("Cannot read the current folder: {e}.")))?;
    let worktree = worktree_of(repo, &cwd)?;
    let targets = crate::places::dev_targets_in(crate::kept_names::For::Kept(crate::kept_names::Kept::WorktreeBuild), repo, env)?;
    let dir = folder_for(&targets, &worktree, workspace);
    let owner = env(PADDOCK_AGENT_ID.name)
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "worktree-build".to_string());
    crate::kept_folders::record_owner(&dir, &owner, &worktree).map_err(CliError::failure)?;
    Ok((worktree, dir))
}

/// Gives the build folders that the command line `typed` names an owner record when they have none, linked to `worktree`, so that they go with
/// it. Which folders were left out matters to nobody: the clean-up by age still finds them.
///
/// # Errors
///
/// Why a folder has none now.
pub fn record_named(typed: &[String], worktree: &Path, env: &dyn Fn(&str) -> Option<String>) -> Result<(), String> {
    let targets = Repo::discover(worktree)
        .map_err(super::ops::git_failure)
        .and_then(|repo| crate::places::dev_targets_in(crate::kept_names::For::Kept(crate::kept_names::Kept::WorktreeBuild), &repo, env));
    match targets {
        Ok(targets) => record_named_in(typed, worktree, &targets),
        // No such folder is set up here, so no clean-up looks for one and no record is missed
        Err(why) if why.exit == paddock_cli::Exit::Usage => Ok(()),
        Err(why) => Err(why.message),
    }
}

fn record_named_in(typed: &[String], worktree: &Path, dev_targets: &Path) -> Result<(), String> {
    // The main checkout has a folder there: nobody builds in it, and nothing of it is ever dropped.
    match there(worktree.join(".git").metadata()) {
        There::Yes(m) if m.is_file() => {}
        There::Yes(_) | There::No => return Ok(()),
        There::NotKnown(e) => return Err(format!("whether {} is a worktree is not known ({e})", worktree.display())),
    }
    for dir in paddock_run::build_dirs(None, None, typed) {
        if let Some(dir) = own_build_folder(Path::new(dir.trim_matches(['"', '\''])), dev_targets)? {
            crate::kept_folders::record_owner(&dir, "run", worktree)?;
        }
    }
    Ok(())
}

/// The build folder that a build in `dir` belongs to: `dir`, or the folder around it when `dir` is that of the Windows lint. Only one directly in
/// `dev_targets` that is new or that cargo made: everything else there has another owner, and a record would let the clean-up take it. `Err`:
/// whether it is new is not known.
fn own_build_folder(dir: &Path, dev_targets: &Path) -> Result<Option<PathBuf>, String> {
    let folder = match dir.parent() {
        Some(parent) if dir.ends_with(crate::kept_folders::WINDOWS_LINT) => parent,
        _ => dir,
    };
    if folder.parent() != Some(dev_targets) {
        return Ok(None);
    }
    let there_is = folder
        .try_exists()
        .map_err(|e| format!("whether {} is new is not known ({e})", folder.display()))?;
    let is_cargos = |d: &Path| match there(std::fs::read_to_string(d.join("CACHEDIR.TAG"))) {
        There::Yes(tag) => Ok(tag.contains("created by cargo")),
        There::No => Ok(false),
        There::NotKnown(e) => Err(format!("whether cargo made {} is not known ({e})", d.display())),
    };
    let ours = !there_is || is_cargos(folder)? || is_cargos(dir)?;
    Ok(ours.then(|| folder.to_path_buf()))
}

/// `build-dir <workspace>`: makes the folder, gives it the owner record that links it to the current worktree (an existing record is
/// only touched) and prints its path, nothing else, for `--config "build.target-dir='$(./dev worktree build-dir crates)'"`
/// (cargo refuses the path without the inner quotes).
/// With `windows_lint` it prints the folder of the Windows lint inside it.
pub fn run(repo: &Repo, workspace: &str, windows_lint: bool, env: &dyn Fn(&str) -> Option<String>) -> Result<Report, CliError> {
    let (worktree, mut dir) = folder(repo, workspace, env)?;
    if windows_lint {
        dir.push(crate::kept_folders::WINDOWS_LINT);
    }
    Ok(Report::new(
        json!({"path": dir.display().to_string(), "worktree": key(&worktree), "workspace": workspace}),
        dir.display().to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without a dev-targets folder there is nothing to record. Where git cannot say whether there is one, the folder has no owner, and that
    /// is an error.
    #[test]
    fn a_folder_goes_without_an_owner_only_where_no_clean_up_is_set_up() {
        let d = tempfile::tempdir().unwrap();
        let typed: Vec<String> = ["cargo", "build", "--target-dir", "x"].map(String::from).into();
        let record = || record_named(&typed, d.path(), &|_| None);
        crate::git::git_text(d.path(), &["init", "-q"]).unwrap();
        // A root that this machine's own git settings name for every repository would be used.
        crate::git::git_text(d.path(), &["config", "paddock.worktreeRoot", ""]).unwrap();
        assert_eq!(record(), Ok(()));
        std::fs::write(d.path().join(".git/config"), "[no").unwrap();
        assert!(record().is_err());
    }

    #[test]
    fn the_folder_carries_the_worktree_key_and_the_workspace() {
        let d = tempfile::tempdir().unwrap();
        let (targets, one, two) = (d.path().join("t"), d.path().join("w/one"), d.path().join("w/two"));
        let a = folder_for(&targets, &one, "crates");
        let b = folder_for(&targets, &two, "crates");
        assert_ne!(a, b, "two worktrees never share a folder");
        assert!(a.to_string_lossy().ends_with("-crates") && a.starts_with(&targets), "{a:?}");
    }

    /// A folder that cannot be looked at (a name with a zero byte, for root too) is not a new one.
    #[test]
    fn a_folder_that_cannot_be_looked_at_is_not_a_new_one() {
        let d = tempfile::tempdir().unwrap();
        assert!(own_build_folder(&d.path().join("new"), d.path()).unwrap().is_some());
        let why = own_build_folder(&d.path().join("a\0b"), d.path()).unwrap_err();
        assert!(why.contains("is new is not known"), "{why}");
        // Nor is one whose tag cannot be read (a folder in its place) somebody else's.
        std::fs::create_dir_all(d.path().join("old/CACHEDIR.TAG")).unwrap();
        let why = own_build_folder(&d.path().join("old"), d.path()).unwrap_err();
        assert!(why.contains("whether cargo made"), "{why}");
    }

    /// A build folder that somebody names by hand gets a record; a folder with another owner, or none that cargo knows, never does: a record
    /// would let the clean-up take it (roadmap 1636).
    #[test]
    fn a_build_folder_named_by_hand_gets_a_record_and_nothing_else_does() {
        let d = tempfile::tempdir().unwrap();
        let (targets, wt) = (d.path().join("t"), d.path().join("one"));
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: elsewhere\n").unwrap();
        let tag = |dir: &str| {
            std::fs::create_dir_all(targets.join(dir)).unwrap();
            std::fs::write(targets.join(dir).join("CACHEDIR.TAG"), "# created by cargo.\n").unwrap();
        };
        tag("old");
        tag("lint/xwin");
        tag("gen-check/one");
        std::fs::create_dir_all(targets.join("review")).unwrap();
        let named = |dir: &str, from: &Path| {
            let dir = targets.join(dir);
            let typed = ["cargo", "build", "--config", &format!("build.target-dir='{}'", dir.display())].map(String::from);
            record_named_in(&typed, from, &targets).unwrap();
        };
        let owner = |dir: &str| {
            crate::disk::record::read(&targets.join(dir))
                .ok()
                .flatten()
                .map(|r| (r.owner, r.link))
        };
        let ours = Some(("run".to_string(), key(&wt)));
        for dir in ["new", "old", "lint/xwin", "gen-check/one", "review", "review/xwin", "."] {
            named(dir, &wt);
        }
        assert_eq!([owner("new"), owner("old"), owner("lint")], [ours.clone(), ours.clone(), ours]);
        for dir in ["lint/xwin", "gen-check", "gen-check/one", "review", "."] {
            assert_eq!(owner(dir), None, "{dir}");
        }
        // One that has an owner keeps it, and the main checkout owns none.
        let main = d.path().join("main");
        std::fs::create_dir_all(main.join(".git")).unwrap();
        named("mains", &main);
        assert!(!targets.join("mains").try_exists().unwrap());
        crate::kept_folders::record_owner(&targets.join("theirs"), "another", &wt).unwrap();
        named("theirs", &wt);
        assert_eq!(owner("theirs").unwrap().0, "another");
    }
}
