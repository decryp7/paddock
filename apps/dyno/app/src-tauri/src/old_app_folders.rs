//! Read only. The GPUI app has folders of its own.
//!
//! Where the window of the Dyno built with Tauri kept its files, for whoever reads something of it once. Nothing here looks at a file or
//! makes a folder. Its history is the agent's: `dyno_agent::old_history` knows where that lies.

use paddock_env::{tauri_folders, FolderNotKnown, Os, TauriFolders, Vars};

/// The id of the Dyno built with Tauri.
const OLD_ID: &str = "net.decryptology.dyno";

/// The folders with Tauri's name on this computer: a few files of the window. `vars` is [`paddock_env::ProcessVars`] outside tests.
///
/// # Errors
/// A variable that names them is missing.
pub fn old_app_folders(vars: &dyn Vars) -> Result<TauriFolders, FolderNotKnown> {
    tauri_folders(OLD_ID, Os::current(), vars)
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_env::MapVars;
    use std::path::PathBuf;

    #[test]
    fn each_system_has_its_folder_by_tauris_name() {
        let vars = MapVars::new()
            .with("HOME", "/home/u")
            .with("APPDATA", r"C:\u\Roaming")
            .with("LOCALAPPDATA", r"C:\u\Local")
            // Moves the agent's folder, not the window's.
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
            let folders = tauri_folders(OLD_ID, os, &vars).unwrap();
            assert_eq!((folders.data, folders.log), (PathBuf::from(data), PathBuf::from(log)));
        }
    }

    #[test]
    fn a_folder_that_cannot_be_told_is_not_known() {
        assert!(old_app_folders(&MapVars::new()).is_err());
    }
}
