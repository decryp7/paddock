//! Read only. The GPUI app has folders of its own.
//!
//! Where the Dyno built with Tauri kept its files, for whoever reads something of it once (the history in `dyno.db`). Nothing here
//! looks at a file or makes a folder.

use paddock_env::{tauri_folders, FolderNotKnown, Os, TauriFolders, Vars};
use std::path::PathBuf;

/// The id of the Dyno built with Tauri.
const OLD_ID: &str = "net.decryptology.dyno";

/// The old app's folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldAppFolders {
    /// The folders with Tauri's name: a few files of the window.
    pub tauri: Result<TauriFolders, FolderNotKnown>,
    /// The folder with the plain name.
    pub plain: PlainFolders,
}

/// What lies under the name `Dyno`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlainFolders {
    /// The agent's data folder, with `dyno.db`; `DYNO_DATA_DIR` moves it.
    pub data: Result<PathBuf, FolderNotKnown>,
}

/// The folders on this computer; `vars` is [`paddock_env::ProcessVars`] outside tests.
pub fn old_app_folders(vars: &dyn Vars) -> OldAppFolders {
    old_app_folders_on(Os::current(), vars)
}

fn old_app_folders_on(os: Os, vars: &dyn Vars) -> OldAppFolders {
    OldAppFolders {
        tauri: tauri_folders(OLD_ID, os, vars),
        plain: PlainFolders {
            data: agents_data(os, vars),
        },
    }
}

/// Where today's Dyno keeps its history. Written down here and not asked of the agent, whose own folder is another one by now.
fn agents_data(os: Os, vars: &dyn Vars) -> Result<PathBuf, FolderNotKnown> {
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
    fn each_system_has_its_folder_by_tauris_name() {
        let vars = MapVars::new()
            .with("HOME", "/home/u")
            .with("APPDATA", r"C:\u\Roaming")
            .with("LOCALAPPDATA", r"C:\u\Local")
            // Moves the agent's folder, not Tauri's.
            .with("DYNO_DATA_DIR", "/moved");
        for (os, data, log) in [
            (
                Os::MacOs,
                "/home/u/Library/Application Support/net.decryptology.dyno",
                "/home/u/Library/Logs/net.decryptology.dyno",
            ),
            (
                Os::Windows,
                r"C:\u\Roaming\net.decryptology.dyno",
                r"C:\u\Local\net.decryptology.dyno\logs",
            ),
            (
                Os::Linux,
                "/home/u/.local/share/net.decryptology.dyno",
                "/home/u/.local/share/net.decryptology.dyno/logs",
            ),
        ] {
            let folders = old_app_folders_on(os, &vars).tauri.unwrap();
            assert_eq!((folders.data, folders.log), (PathBuf::from(data), PathBuf::from(log)));
        }
    }

    #[test]
    fn the_history_is_in_the_folder_with_the_plain_name() {
        let home = paddock_testkit::canonical_tempdir();
        let at = home.path();
        let vars = MapVars::new().with("HOME", at).with("LOCALAPPDATA", at);
        let data = if cfg!(windows) {
            at.join("Dyno")
        } else if cfg!(target_os = "macos") {
            at.join("Library/Application Support/Dyno")
        } else {
            at.join(".local/share/dyno")
        };
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("dyno.db"), "").unwrap();
        let found = old_app_folders(&vars).plain.data.unwrap();
        assert!(found.join("dyno.db").metadata().unwrap().is_file());
    }

    #[test]
    fn the_old_folder_is_looked_for_where_todays_dyno_keeps_it() {
        let vars = || {
            MapVars::new()
                .with("HOME", "/home/u")
                .with("APPDATA", r"C:\u\Roaming")
                .with("LOCALAPPDATA", r"C:\u\Local")
        };
        let data = |os, vars: &MapVars| old_app_folders_on(os, vars).plain.data.unwrap();
        for (os, folder) in [
            (Os::MacOs, "/home/u/Library/Application Support/Dyno"),
            (Os::Windows, r"C:\u\Local\Dyno"),
            (Os::Linux, "/home/u/.local/share/dyno"),
        ] {
            assert_eq!(data(os, &vars()), PathBuf::from(folder), "{os:?}");
            // The variable is today's Dyno's, on every system.
            assert_eq!(data(os, &vars().with("DYNO_DATA_DIR", "/moved")), *"/moved");
        }
        assert_eq!(data(Os::Linux, &vars().with("XDG_DATA_HOME", "/x")), *"/x/dyno");
    }

    #[test]
    fn a_folder_that_cannot_be_told_is_not_known() {
        let folders = old_app_folders(&MapVars::new());
        assert!(folders.tauri.is_err() && folders.plain.data.is_err(), "{folders:?}");
    }
}
