//! Read only. The GPUI app has folders of its own.
//!
//! Where the Spotter built with Tauri kept its files, for whoever reads something of it once (today nothing). Nothing here
//! looks at a file or makes a folder.

use crate::state::{resolve_data_dir, DATA_DIR_ENV};
use paddock_env::{tauri_folders, FolderNotKnown, Os, TauriFolders, Vars};
use std::path::PathBuf;

/// The identifier in the old app's `tauri.conf.json`: the name of its folders.
const IDENTIFIER: &str = "net.decryptology.spotter";
/// The name of the old app's entry that starts it at login (`tauri-plugin-autostart` takes the product name).
pub const NAME_AT_LOGIN: &str = "Spotter";

/// The old app's folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldAppFolders {
    /// The folders with Tauri's name; `SPOTTER_DATA_DIR` moves the data folder.
    pub tauri: Result<TauriFolders, FolderNotKnown>,
    /// The folder with the plain name.
    pub plain: PlainFolders,
}

/// What lies under the name `Spotter`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlainFolders {
    /// The app's log folder.
    pub log: Result<PathBuf, FolderNotKnown>,
}

/// The folders on this computer; `vars` is [`paddock_env::ProcessVars`] outside tests.
pub fn old_app_folders(vars: &dyn Vars) -> OldAppFolders {
    old_app_folders_on(Os::current(), vars)
}

/// `os` chooses Tauri's folders only: the log's own rule knows no other system than the one it runs on.
fn old_app_folders_on(os: Os, vars: &dyn Vars) -> OldAppFolders {
    let env = |key: &str| vars.get(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    let variable = if cfg!(windows) { "LOCALAPPDATA" } else { "HOME" };
    OldAppFolders {
        tauri: with_moved_data(os, vars),
        plain: PlainFolders {
            log: crate::applog::dir_with(env).ok_or(FolderNotKnown { variable }),
        },
    }
}

fn with_moved_data(os: Os, vars: &dyn Vars) -> Result<TauriFolders, FolderNotKnown> {
    let folders = tauri_folders(IDENTIFIER, os, vars)?;
    // One that is set and is no text is not "not set": the files may lie where it points.
    let moved = vars
        .get(DATA_DIR_ENV)
        .map(|v| v.into_string().map_err(|_| FolderNotKnown { variable: DATA_DIR_ENV }))
        .transpose()?;
    Ok(TauriFolders {
        data: resolve_data_dir(moved.as_deref(), folders.data.clone()),
        ..folders
    })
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
            .with("LOCALAPPDATA", r"C:\u\Local");
        for (os, data, log) in [
            (
                Os::MacOs,
                "/home/u/Library/Application Support/net.decryptology.spotter",
                "/home/u/Library/Logs/net.decryptology.spotter",
            ),
            (
                Os::Windows,
                r"C:\u\Roaming\net.decryptology.spotter",
                r"C:\u\Local\net.decryptology.spotter\logs",
            ),
            (
                Os::Linux,
                "/home/u/.local/share/net.decryptology.spotter",
                "/home/u/.local/share/net.decryptology.spotter/logs",
            ),
        ] {
            let folders = old_app_folders_on(os, &vars).tauri.unwrap();
            assert_eq!((folders.data, folders.log), (PathBuf::from(data), PathBuf::from(log)));
        }
    }

    #[test]
    fn the_variables_move_the_data_and_the_log() {
        let (moved, state) = if cfg!(windows) { (r"C:\moved", r"C:\s") } else { ("/moved", "/s") };
        let vars = MapVars::new()
            .with("HOME", "/home/u")
            .with("APPDATA", r"C:\u\Roaming")
            .with("LOCALAPPDATA", r"C:\u\Local");
        let usual = old_app_folders(&vars);
        let after = old_app_folders(&vars.with("SPOTTER_DATA_DIR", moved).with("XDG_STATE_HOME", state));
        let expected = TauriFolders {
            data: moved.into(),
            ..usual.tauri.unwrap()
        };
        assert_eq!(after.tauri, Ok(expected), "the data folder and no other");
        let (log, moved_log) = if cfg!(windows) {
            (r"C:\u\Local\Spotter\logs", r"C:\u\Local\Spotter\logs")
        } else if cfg!(target_os = "macos") {
            ("/home/u/Library/Logs/Spotter", "/home/u/Library/Logs/Spotter")
        } else {
            ("/home/u/.local/state/Spotter", "/s/Spotter")
        };
        assert_eq!(
            (usual.plain.log, after.plain.log),
            (Ok(PathBuf::from(log)), Ok(PathBuf::from(moved_log)))
        );
    }

    #[test]
    fn a_folder_that_cannot_be_told_is_not_known() {
        let folders = old_app_folders(&MapVars::new());
        assert!(folders.tauri.is_err() && folders.plain.log.is_err(), "{folders:?}");
    }

    /// Where it points nobody can say as text, and the usual folder would be the wrong one.
    #[cfg(unix)]
    #[test]
    fn a_moved_folder_whose_name_is_no_text_is_not_known() {
        use std::os::unix::ffi::OsStringExt as _;
        let vars = MapVars::new()
            .with("HOME", "/home/u")
            .with("SPOTTER_DATA_DIR", std::ffi::OsString::from_vec(b"/m\xff".to_vec()));
        assert_eq!(
            old_app_folders(&vars).tauri,
            Err(FolderNotKnown {
                variable: "SPOTTER_DATA_DIR"
            })
        );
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
        assert_eq!(conf["productName"], NAME_AT_LOGIN);
    }
}
