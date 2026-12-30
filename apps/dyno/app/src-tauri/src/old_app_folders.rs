//! Read only. The GPUI app has folders of its own.
//!
//! Where the Dyno built with Tauri kept its files, for whoever reads something of it once (the history in `dyno.db`). Nothing here
//! looks at a file or makes a folder.

use paddock_env::{tauri_folders, FolderNotKnown, Os, TauriFolders, Vars};
use std::path::PathBuf;

/// The identifier in the old app's `tauri.conf.json`: the name of its folders.
const IDENTIFIER: &str = "net.decryptology.dyno";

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

/// `os` chooses Tauri's folders only: the agent's own rule knows no other system than the one it runs on.
fn old_app_folders_on(os: Os, vars: &dyn Vars) -> OldAppFolders {
    let env = |key: &str| vars.get(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    let variable = if cfg!(windows) { "LOCALAPPDATA" } else { "HOME" };
    OldAppFolders {
        tauri: tauri_folders(IDENTIFIER, os, vars),
        plain: PlainFolders {
            data: dyno_agent::paths::data_folder(&env).ok_or(FolderNotKnown { variable }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_env::{MapVars, ProcessVars};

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
        assert!(dyno_agent::paths::Dirs::at(found).database().metadata().unwrap().is_file());
    }

    #[test]
    fn the_variables_move_the_folder_with_the_plain_name() {
        let vars = MapVars::new()
            .with("HOME", "/home/u")
            .with("LOCALAPPDATA", "/home/u")
            .with("XDG_DATA_HOME", "/x");
        let data = |vars: &MapVars| old_app_folders(vars).plain.data.unwrap();
        assert_eq!(data(&vars) == *"/x/dyno", cfg!(all(unix, not(target_os = "macos"))));
        assert_eq!(data(&vars.with("DYNO_DATA_DIR", "/moved")), PathBuf::from("/moved"));
    }

    #[test]
    fn a_folder_that_cannot_be_told_is_not_known() {
        let folders = old_app_folders(&MapVars::new());
        assert!(folders.tauri.is_err() && folders.plain.data.is_err(), "{folders:?}");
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
