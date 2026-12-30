//! Read only. The GPUI app has folders of its own.
//!
//! Where the Pitwall built with Tauri kept its files, for whoever reads something of it once (the models in `models/`). Nothing here
//! looks at a file or makes a folder.

use crate::app_state;
use paddock_env::{tauri_folders, FolderNotKnown, Os, TauriFolders, Vars};
use std::path::PathBuf;

/// The identifier in the old app's `tauri.conf.json`: the name of its folders.
const IDENTIFIER: &str = "net.decryptology.pitwall";

/// The old app's folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldAppFolders {
    /// The folders with Tauri's name: a few files of the window.
    pub tauri: Result<TauriFolders, FolderNotKnown>,
    /// The folder with the plain name.
    pub plain: PlainFolders,
}

/// What lies under the name `Pitwall`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlainFolders {
    /// The server's data folder, with `models/`; `PITWALL_HOME` moves it.
    pub data: Result<PathBuf, FolderNotKnown>,
}

/// The folders on this computer; `vars` is [`paddock_env::ProcessVars`] outside tests.
pub fn old_app_folders(vars: &dyn Vars) -> OldAppFolders {
    old_app_folders_on(Os::current(), vars)
}

fn old_app_folders_on(os: Os, vars: &dyn Vars) -> OldAppFolders {
    OldAppFolders {
        tauri: tauri_folders(IDENTIFIER, os, vars),
        plain: PlainFolders {
            data: plain_data(os, vars),
        },
    }
}

fn plain_data(os: Os, vars: &dyn Vars) -> Result<PathBuf, FolderNotKnown> {
    // One that is set and is no text is not "not set": the files may lie where it points.
    let get = |variable: &'static str| match vars.get(variable).filter(|v| !v.is_empty()) {
        Some(value) => value.into_string().map(Some).map_err(|_| FolderNotKnown { variable }),
        None => Ok(None),
    };
    let env = app_state::Env {
        pitwall_home: get("PITWALL_HOME")?,
        home: get("HOME")?,
        appdata: get("APPDATA")?,
        xdg_data_home: get("XDG_DATA_HOME")?,
    };
    let (os, variable) = match os {
        Os::Windows => (app_state::Os::Windows, "APPDATA"),
        Os::MacOs => (app_state::Os::MacOs, "HOME"),
        Os::Linux => (app_state::Os::Linux, "HOME"),
    };
    app_state::data_dir_for(os, &env)
        .map(PathBuf::from)
        .ok_or(FolderNotKnown { variable })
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
            // Moves the server's folder, not Tauri's.
            .with("PITWALL_HOME", "/moved");
        for (os, data, log) in [
            (
                Os::MacOs,
                "/home/u/Library/Application Support/net.decryptology.pitwall",
                "/home/u/Library/Logs/net.decryptology.pitwall",
            ),
            (
                Os::Windows,
                r"C:\u\Roaming\net.decryptology.pitwall",
                r"C:\u\Local\net.decryptology.pitwall\logs",
            ),
            (
                Os::Linux,
                "/home/u/.local/share/net.decryptology.pitwall",
                "/home/u/.local/share/net.decryptology.pitwall/logs",
            ),
        ] {
            let folders = old_app_folders_on(os, &vars).tauri.unwrap();
            assert_eq!((folders.data, folders.log), (PathBuf::from(data), PathBuf::from(log)));
        }
    }

    #[test]
    fn each_system_has_its_folder_by_the_plain_name_and_the_variables_move_it() {
        let vars = MapVars::new().with("HOME", "/home/u").with("APPDATA", r"C:\u\Roaming");
        let data = |os, vars: &MapVars| old_app_folders_on(os, vars).plain.data.unwrap();
        for (os, folder) in [
            (Os::MacOs, "/home/u/Library/Application Support/Pitwall"),
            (Os::Windows, r"C:\u\Roaming\Pitwall"),
            (Os::Linux, "/home/u/.local/share/pitwall"),
        ] {
            assert_eq!(data(os, &vars), PathBuf::from(folder));
            assert_eq!(data(os, &vars.clone().with("PITWALL_HOME", "/moved")), PathBuf::from("/moved"));
        }
        assert_eq!(data(Os::Linux, &vars.with("XDG_DATA_HOME", "/x")), PathBuf::from("/x/pitwall"));
    }

    #[test]
    fn the_models_are_in_the_folder_with_the_plain_name() {
        let home = paddock_testkit::canonical_tempdir();
        std::fs::create_dir(home.path().join("models")).unwrap();
        let found = old_app_folders(&MapVars::new().with("PITWALL_HOME", home.path()))
            .plain
            .data
            .unwrap();
        assert!(found.join("models").metadata().unwrap().is_dir());
    }

    #[test]
    fn a_folder_that_cannot_be_told_is_not_known() {
        let folders = old_app_folders(&MapVars::new());
        assert!(folders.tauri.is_err() && folders.plain.data.is_err(), "{folders:?}");
    }

    /// Where it points nobody can say as text, and the usual folder would be the wrong one.
    #[cfg(unix)]
    #[test]
    fn a_moved_folder_whose_name_is_no_text_is_not_known() {
        use std::os::unix::ffi::OsStringExt as _;
        let vars = MapVars::new()
            .with("HOME", "/home/u")
            .with("PITWALL_HOME", std::ffi::OsString::from_vec(b"/m\xff".to_vec()));
        assert_eq!(old_app_folders(&vars).plain.data, Err(FolderNotKnown { variable: "PITWALL_HOME" }));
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
