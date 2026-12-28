//! Which folder each row of the push check builds in (roadmap 1783): the one answer, for every row.
//!
//! A run in a worktree builds where that worktree builds anyway ([`crate::worktree::build_dir`], the owner of the names). It used cargo's own
//! `target` inside the worktree, so a builder's lints and tests were compiled a second time there, up to 60 GB of them.

use super::gates::Planned;
use crate::worktree::build_dir::{folder_for, workspace_name};
use crate::worktree::git::Repo;
use paddock_cli::CliError;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Where a run builds when its caller names no folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildsIn {
    /// Cargo's own `target` of each workspace: the main checkout, which has no recorded folders.
    Checkout,
    /// The folders all pushes share, for the throw-away worktree of a pushed commit: it must not hold the builds, or they start cold each time.
    Shared(PathBuf),
    /// The worktree's own folders below the dev-targets folder.
    Worktree {
        /// The dev-targets folder.
        dev_targets: PathBuf,
        /// The worktree whose name and place name its folders.
        worktree: PathBuf,
    },
}

impl BuildsIn {
    /// The folder of the workspace `ws` (its path in the repository); `None`: cargo's own.
    pub fn folder(&self, ws: &str) -> Option<PathBuf> {
        match self {
            BuildsIn::Checkout => None,
            BuildsIn::Shared(base) => Some(base.join(ws.replace('/', "-"))),
            BuildsIn::Worktree { dev_targets, worktree } => Some(folder_for(dev_targets, worktree, &workspace_name(ws))),
        }
    }
}

/// Where a run that checks the tree at `root` itself builds. An error says that it is not known: cargo's own folder is never the fallback.
pub fn of_tree(root: &Path, env: &dyn Fn(&str) -> Option<String>) -> Result<BuildsIn, CliError> {
    let primary = Repo::is_primary(root).map_err(|e| {
        CliError::failure(format!(
            "Where the push check may build is not known: git does not say whether {} is a worktree: {e}.",
            root.display()
        ))
    })?;
    if primary {
        return Ok(BuildsIn::Checkout);
    }
    Ok(BuildsIn::Worktree {
        dev_targets: crate::places::dev_targets(crate::kept_names::For::Kept(crate::kept_names::Kept::WorktreeBuild), root, env)?,
        worktree: root.to_path_buf(),
    })
}

/// Makes the worktree's folders that the rows of this run build in, each with the owner record that lets it go with the worktree. The folders the
/// caller named, the shared ones and cargo's own are somebody else's to record.
pub fn record(builds: &BuildsIn, planned: &[Planned]) -> Result<(), CliError> {
    let BuildsIn::Worktree { dev_targets, worktree } = builds else {
        return Ok(());
    };
    let ours = format!("{}-", crate::kept_folders::worktree_key(worktree));
    let mut folders = BTreeSet::new();
    for p in planned {
        let Planned::Run(g) = p else { continue };
        let handed = g
            .env
            .iter()
            .filter(|(k, _)| k == crate::ci_run::GATE_TARGET_DIR)
            .map(|(_, dir)| dir);
        for dir in g.build_dir.iter().chain(handed) {
            // The Windows lint's folder is inside the workspace's.
            let below = Path::new(dir).strip_prefix(dev_targets).ok().and_then(|p| p.components().next());
            if let Some(name) = below.filter(|c| c.as_os_str().to_string_lossy().starts_with(&ours)) {
                folders.insert(dev_targets.join(name));
            }
        }
    }
    for dir in folders {
        crate::kept_folders::record_owner(&dir, "pre-push", worktree)
            .map_err(|e| CliError::failure(e).with_hint("Check that the dev-targets folder is writable."))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::git_text;

    fn own(dev_targets: &Path, worktree: &Path) -> BuildsIn {
        BuildsIn::Worktree {
            dev_targets: dev_targets.into(),
            worktree: worktree.into(),
        }
    }

    /// The names that builders type for `build-dir` are the push check's too; two workspaces never share one.
    #[test]
    fn each_workspace_has_the_folder_that_build_dir_gives_a_builder() {
        let (targets, wt) = (Path::new("targets"), Path::new("worktrees/one"));
        let builds = own(targets, wt);
        for (ws, typed) in [
            ("crates", "crates"),
            ("tools/paddock-dev", "paddock-dev"),
            ("apps/debrief", "debrief"),
            ("apps/shell-demo/src-tauri", "shell-demo-src-tauri"),
            ("apps/workbench-demo/src-tauri", "workbench-demo-src-tauri"),
        ] {
            assert_eq!(builds.folder(ws), Some(folder_for(targets, wt, typed)), "{ws}");
        }
        assert_eq!(BuildsIn::Checkout.folder("crates"), None);
        assert_eq!(
            BuildsIn::Shared("shared".into()).folder("apps/debrief"),
            Some(Path::new("shared").join("apps-debrief"))
        );
    }

    /// The main checkout keeps cargo's own folders, a worktree has its own, and a place git cannot judge is an error, never the main checkout.
    #[test]
    fn where_a_tree_builds_is_asked_of_git_and_not_known_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        let main = d.path().join("main");
        std::fs::create_dir(&main).unwrap();
        let git = |a: &[&str]| git_text(&main, a).unwrap_or_else(|| panic!("git {a:?}"));
        git(&["init", "-q"]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ]);
        let linked = d.path().join("linked");
        git(&["worktree", "add", "-q", "--detach", &linked.to_string_lossy()]);
        let targets = d.path().join("dev-targets");
        let env = |k: &str| (k == crate::places::DEV_TARGETS_ENV).then(|| targets.to_string_lossy().into_owned());
        assert_eq!(of_tree(&main, &env).unwrap(), BuildsIn::Checkout);
        assert_eq!(of_tree(&linked, &env).unwrap(), own(&targets, &linked));
        assert!(of_tree(&linked, &|_| None).is_err(), "no dev-targets folder is known");
        let nowhere = of_tree(d.path(), &env).unwrap_err();
        assert!(nowhere.message.contains("is not known"), "{nowhere:?}");
    }
}
