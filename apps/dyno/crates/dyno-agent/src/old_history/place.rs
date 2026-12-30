//! Where the Dyno that people have installed before this one keeps its files. Written down by hand and not asked of [`crate::paths`],
//! whose folders are this Dyno's own.

use paddock_env::{tauri_folders, FolderNotKnown, Os, Vars};
use std::path::PathBuf;

/// Its data folder. `DYNO_DATA_DIR` moves it, and nothing of this Dyno.
pub fn old_folder(os: Os, vars: &dyn Vars) -> Result<PathBuf, FolderNotKnown> {
    if let Some(moved) = vars.get("DYNO_DATA_DIR").filter(|v| !v.is_empty()) {
        return Ok(moved.into());
    }
    let name = if os == Os::Linux { "dyno" } else { "Dyno" };
    // Tauri's place for local data is the one that the agent chose too, under a name of its own.
    tauri_folders(name, os, vars).map(|folders| folders.local)
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_env::MapVars;

    #[test]
    fn the_old_folder_is_looked_for_where_todays_dyno_keeps_it() {
        let vars = || {
            MapVars::new()
                .with("HOME", "/home/u")
                .with("APPDATA", r"C:\u\Roaming")
                .with("LOCALAPPDATA", r"C:\u\Local")
        };
        let data = |os, vars: &MapVars| old_folder(os, vars).unwrap();
        for (os, folder) in [
            (Os::MacOs, "/home/u/Library/Application Support/Dyno"),
            (Os::Windows, r"C:\u\Local\Dyno"),
            (Os::Linux, "/home/u/.local/share/dyno"),
        ] {
            assert_eq!(data(os, &vars()), PathBuf::from(folder), "{os:?}");
            // The variable is the earlier Dyno's, on every system.
            assert_eq!(data(os, &vars().with("DYNO_DATA_DIR", "/moved")), *"/moved");
        }
        assert_eq!(data(Os::Linux, &vars().with("XDG_DATA_HOME", "/x")), *"/x/dyno");
    }

    #[test]
    fn a_folder_that_cannot_be_told_is_not_known() {
        assert!(old_folder(Os::current(), &MapVars::new()).is_err());
    }
}
