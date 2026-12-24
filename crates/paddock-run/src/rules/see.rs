//! The machine behind [`See`]: what a rule asks about the shell, the files and the processes here.

use super::copy::Checkout;
use super::{Place, See};
use std::path::{Path, PathBuf};

/// This machine, as the asking program sees it. An agent's hook has the environment of the shell that will run the command.
pub struct Machine {
    /// The git common folder of the repository whose rules hold.
    pub common: PathBuf,
}

impl See for Machine {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn checkout(&self, folder: &str) -> Result<Option<Place>, String> {
        let Some(found) = Checkout::of(Path::new(folder))? else {
            return Ok(None);
        };
        let real = |path: &Path| {
            let said = |e| format!("{} cannot be read: {e}", path.display());
            path.canonicalize().map_err(said)
        };
        let main = found.main && real(&found.common)? == real(&self.common)?;
        let root = found.root.display().to_string();
        Ok(Some(Place { root, main }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_main_checkout_is_the_one_with_the_git_folder_of_the_rules() {
        let t = tempfile::tempdir().unwrap();
        let at = |name: &str| t.path().join(name);
        for dir in ["main/.git/worktrees/w", "main/a", "clone/.git", "none", "w"] {
            std::fs::create_dir_all(at(dir)).unwrap();
        }
        let own = at("main/.git/worktrees/w");
        std::fs::write(own.join("commondir"), "../..\n").unwrap();
        std::fs::write(at("w/.git"), format!("gitdir: {}\n", own.display())).unwrap();
        let common = at("main/a/../.git");
        let main = |folder: &str| {
            let place = Machine {
                common: common.clone(),
            }
            .checkout(at(folder).to_str().unwrap());
            place.map(|p| p.map(|p| p.main))
        };
        assert_eq!(main("main/a"), Ok(Some(true)));
        assert_eq!(main("main/not/there"), Ok(Some(true)));
        assert_eq!(main("w"), Ok(Some(false)));
        assert_eq!(main("clone"), Ok(Some(false)));
        assert_eq!(main("none"), Ok(None));
        std::fs::write(at("w/.git"), "damaged").unwrap();
        assert!(main("w").is_err());
    }
}
