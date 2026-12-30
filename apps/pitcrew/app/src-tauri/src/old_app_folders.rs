//! Read only. The GPUI app has folders of its own.
//!
//! Where the Pitcrew built with Tauri kept its files, for whoever reads something of it once (the runners in `pitcrew.toml`). Nothing here
//! looks at a file or makes a folder.

use paddock_env::{tauri_folders, FolderNotKnown, Os, TauriFolders, Vars};
use pitcrew_core::{platform, service_paths};
use std::path::PathBuf;

/// The identifier in the old app's `tauri.conf.json`: the name of its folders.
const IDENTIFIER: &str = "net.decryptology.pitcrew";
/// The name of the old app's entry that starts it at login (`tauri-plugin-autostart` takes the product name).
pub const NAME_AT_LOGIN: &str = "Pitcrew";

/// The old app's folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldAppFolders {
    /// The folders with Tauri's name: the app's own files.
    pub tauri: Result<TauriFolders, FolderNotKnown>,
    /// The folders with the plain name.
    pub plain: PlainFolders,
}

/// What lies under the name `Pitcrew`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlainFolders {
    /// The service's folder, with `pitcrew.toml`.
    pub service: Result<PathBuf, FolderNotKnown>,
    /// The app's log folder.
    pub log: Result<PathBuf, FolderNotKnown>,
}

/// The folders on this computer; `vars` is [`paddock_env::ProcessVars`] outside tests.
pub fn old_app_folders(vars: &dyn Vars) -> OldAppFolders {
    old_app_folders_on(Os::current(), vars)
}

/// The log's own rule knows no other system than the one it runs on; `os` chooses the others.
fn old_app_folders_on(os: Os, vars: &dyn Vars) -> OldAppFolders {
    let env = |key: &str| vars.get(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    let (service_os, variable) = match os {
        Os::Windows => (platform::Os::Windows, "ProgramData"),
        Os::MacOs => (platform::Os::Macos, "HOME"),
        Os::Linux => (platform::Os::Linux, "HOME"),
    };
    let log_variable = if cfg!(windows) { "LOCALAPPDATA" } else { "HOME" };
    OldAppFolders {
        tauri: tauri_folders(IDENTIFIER, os, vars),
        plain: PlainFolders {
            service: service_paths::data_dir(service_os, &env).ok_or(FolderNotKnown { variable }),
            log: crate::applog::path_with(env)
                .and_then(|file| file.parent().map(PathBuf::from))
                .ok_or(FolderNotKnown { variable: log_variable }),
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
            .with("LOCALAPPDATA", r"C:\u\Local");
        for (os, data, log) in [
            (
                Os::MacOs,
                "/home/u/Library/Application Support/net.decryptology.pitcrew",
                "/home/u/Library/Logs/net.decryptology.pitcrew",
            ),
            (
                Os::Windows,
                r"C:\u\Roaming\net.decryptology.pitcrew",
                r"C:\u\Local\net.decryptology.pitcrew\logs",
            ),
            (
                Os::Linux,
                "/home/u/.local/share/net.decryptology.pitcrew",
                "/home/u/.local/share/net.decryptology.pitcrew/logs",
            ),
        ] {
            let folders = old_app_folders_on(os, &vars).tauri.unwrap();
            assert_eq!((folders.data, folders.log), (PathBuf::from(data), PathBuf::from(log)));
        }
    }

    #[test]
    fn each_system_has_its_folder_by_the_plain_name_and_the_variables_move_it() {
        let vars = MapVars::new()
            .with("HOME", "/home/u")
            .with("ProgramData", r"C:\ProgramData")
            .with("LOCALAPPDATA", "/local");
        let service = |os, vars: &MapVars| old_app_folders_on(os, vars).plain.service.unwrap();
        for (os, folder) in [
            (Os::MacOs, "/home/u/Library/Application Support/Pitcrew"),
            (Os::Windows, r"C:\ProgramData\Pitcrew"),
            (Os::Linux, "/home/u/.local/share/Pitcrew"),
        ] {
            assert_eq!(service(os, &vars), PathBuf::from(folder));
        }
        let log = |vars: &MapVars| old_app_folders(vars).plain.log.unwrap();
        let (usual, moved) = if cfg!(windows) {
            ("/local/Pitcrew/logs", "/local/Pitcrew/logs")
        } else if cfg!(target_os = "macos") {
            ("/home/u/Library/Logs/Pitcrew", "/home/u/Library/Logs/Pitcrew")
        } else {
            ("/home/u/.local/state/Pitcrew", "/s/Pitcrew")
        };
        assert_eq!(log(&vars), PathBuf::from(usual));
        // XDG variables count on Linux only.
        let xdg = if cfg!(windows) { r"C:\s" } else { "/s" };
        let vars = vars.with("XDG_DATA_HOME", "/x").with("XDG_STATE_HOME", xdg);
        assert_eq!(service(Os::Linux, &vars), PathBuf::from("/x/Pitcrew"));
        assert_eq!(log(&vars), PathBuf::from(moved));
    }

    #[test]
    fn the_runners_are_in_the_services_folder() {
        let home = paddock_testkit::canonical_tempdir();
        let at = home.path();
        let vars = MapVars::new().with("HOME", at).with("ProgramData", at);
        let service = if cfg!(windows) {
            at.join("Pitcrew")
        } else if cfg!(target_os = "macos") {
            at.join("Library/Application Support/Pitcrew")
        } else {
            at.join(".local/share/Pitcrew")
        };
        std::fs::create_dir_all(&service).unwrap();
        std::fs::write(service.join("pitcrew.toml"), "").unwrap();
        let found = old_app_folders(&vars).plain.service.unwrap();
        assert!(found.join("pitcrew.toml").metadata().unwrap().is_file());
    }

    #[test]
    fn a_folder_that_cannot_be_told_is_not_known() {
        let folders = old_app_folders(&MapVars::new());
        assert!(folders.tauri.is_err(), "{folders:?}");
        assert!(folders.plain.service.is_err() && folders.plain.log.is_err(), "{folders:?}");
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
