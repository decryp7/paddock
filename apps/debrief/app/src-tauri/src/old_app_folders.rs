//! Read only. The GPUI app has folders of its own.
//!
//! Where the Debrief built with Tauri kept its files, for whoever reads something of it once (today nothing). Nothing here
//! looks at a file or makes a folder. Debrief has no folder with its plain name. `DEBRIEF_DATA_DIR` moves
//! the folders of a debug build only.

use paddock_env::{tauri_folders, FolderNotKnown, Os, TauriFolders, Vars};

/// The identifier in the old app's `tauri.conf.json`: the name of its folders.
const IDENTIFIER: &str = "net.decryptology.debrief";

/// The old app's folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldAppFolders {
    /// The folders with Tauri's name.
    pub tauri: Result<TauriFolders, FolderNotKnown>,
}

/// The folders on this computer; `vars` is [`paddock_env::ProcessVars`] outside tests.
pub fn old_app_folders(vars: &dyn Vars) -> OldAppFolders {
    old_app_folders_on(Os::current(), vars)
}

fn old_app_folders_on(os: Os, vars: &dyn Vars) -> OldAppFolders {
    OldAppFolders {
        tauri: tauri_folders(IDENTIFIER, os, vars),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_env::{MapVars, ProcessVars};
    use std::path::PathBuf;

    #[test]
    fn each_system_has_its_folder_by_tauris_name() {
        let vars = MapVars::new()
            .with("HOME", "/home/u")
            .with("APPDATA", r"C:\u\Roaming")
            .with("LOCALAPPDATA", r"C:\u\Local");
        for (os, data, log) in [
            (
                Os::MacOs,
                "/home/u/Library/Application Support/net.decryptology.debrief",
                "/home/u/Library/Logs/net.decryptology.debrief",
            ),
            (
                Os::Windows,
                r"C:\u\Roaming\net.decryptology.debrief",
                r"C:\u\Local\net.decryptology.debrief\logs",
            ),
            (
                Os::Linux,
                "/home/u/.local/share/net.decryptology.debrief",
                "/home/u/.local/share/net.decryptology.debrief/logs",
            ),
        ] {
            let folders = old_app_folders_on(os, &vars).tauri.unwrap();
            assert_eq!((folders.data, folders.log), (PathBuf::from(data), PathBuf::from(log)));
        }
    }

    #[test]
    fn a_folder_that_cannot_be_told_is_not_known() {
        assert!(old_app_folders(&MapVars::new()).tauri.is_err());
    }

    /// Goes with Tauri: the mock runtime, no window and no event loop.
    #[test]
    fn tauri_names_the_same_folders() {
        use tauri::Manager as _;
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let mut context = tauri::test::mock_context(tauri::test::noop_assets());
        context.config_mut().identifier = conf["identifier"].as_str().unwrap().into();
        let app = tauri::test::mock_builder().build(context).unwrap();
        let path = app.path();
        let tauris = TauriFolders {
            data: path.app_data_dir().unwrap(),
            config: path.app_config_dir().unwrap(),
            local: path.app_local_data_dir().unwrap(),
            cache: path.app_cache_dir().unwrap(),
            log: path.app_log_dir().unwrap(),
        };
        assert_eq!(tauri_folders(IDENTIFIER, Os::current(), &ProcessVars), Ok(tauris));
    }
}
