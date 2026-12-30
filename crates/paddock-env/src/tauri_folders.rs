//! Where Tauri kept an app's files (tauri 2.12, `src/path/desktop.rs`). The apps that replace the Tauri ones have folders of their own;
//! this rule only finds what the old ones left. It reads variables and nothing else: no file is looked at or made.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::dirs::{Os, Vars, absolute};

/// The folders that Tauri gave the app with one identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TauriFolders {
    /// `app_data_dir`.
    pub data: PathBuf,
    /// `app_config_dir`.
    pub config: PathBuf,
    /// `app_local_data_dir`, also the web view's own folder on Windows and Linux.
    pub local: PathBuf,
    /// `app_cache_dir`.
    pub cache: PathBuf,
    /// `app_log_dir`.
    pub log: PathBuf,
}

/// Where an old app kept its files is not known: the variable that says so is missing, or is no full path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderNotKnown {
    /// The variable.
    pub variable: &'static str,
}

impl fmt::Display for FolderNotKnown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "where the earlier version kept its files is not known: the variable {} is not set to a full path. Set it and try again",
            self.variable
        )
    }
}

impl std::error::Error for FolderNotKnown {}

/// The folders Tauri gave the app `identifier` on `os`:
///
/// | | macOS | Windows | Linux |
/// |---|---|---|---|
/// | data | `~/Library/Application Support/<id>` | `%APPDATA%\<id>` | `$XDG_DATA_HOME/<id>`, else `~/.local/share/<id>` |
/// | config | as data | as data | `$XDG_CONFIG_HOME/<id>`, else `~/.config/<id>` |
/// | local | as data | `%LOCALAPPDATA%\<id>` | as data |
/// | cache | `~/Library/Caches/<id>` | as local | `$XDG_CACHE_HOME/<id>`, else `~/.cache/<id>` |
/// | log | `~/Library/Logs/<id>` | `%LOCALAPPDATA%\<id>\logs` | `<local>/logs` |
///
/// Tauri asks Windows itself for its two folders; the variables hold the same paths in a user's session. XDG variables count only when
/// they hold a full path.
///
/// # Errors
/// The variable that is missing. No other place is guessed.
pub fn tauri_folders(
    identifier: &str,
    os: Os,
    vars: &dyn Vars,
) -> Result<TauriFolders, FolderNotKnown> {
    let need =
        |variable: &'static str| absolute(os, vars, variable).ok_or(FolderNotKnown { variable });
    match os {
        Os::MacOs => {
            let home = need("HOME")?;
            let at = |place: &str| below(os, &home, &["Library", place, identifier]);
            let data = at("Application Support");
            Ok(TauriFolders {
                config: data.clone(),
                local: data.clone(),
                data,
                cache: at("Caches"),
                log: at("Logs"),
            })
        }
        Os::Windows => {
            let data = below(os, &need("APPDATA")?, &[identifier]);
            let local = below(os, &need("LOCALAPPDATA")?, &[identifier]);
            Ok(TauriFolders {
                config: data.clone(),
                data,
                cache: local.clone(),
                log: below(os, &local, &["logs"]),
                local,
            })
        }
        Os::Linux => {
            let at = |variable: &str, in_home: &[&str]| match absolute(os, vars, variable) {
                Some(base) => Ok(below(os, &base, &[identifier])),
                None => {
                    need("HOME").map(|home| below(os, &below(os, &home, in_home), &[identifier]))
                }
            };
            let data = at("XDG_DATA_HOME", &[".local", "share"])?;
            Ok(TauriFolders {
                config: at("XDG_CONFIG_HOME", &[".config"])?,
                cache: at("XDG_CACHE_HOME", &[".cache"])?,
                log: below(os, &data, &["logs"]),
                local: data.clone(),
                data,
            })
        }
    }
}

/// `base` with `parts` below it, separated as `os` does and not as this computer does, so the answer is the same everywhere.
fn below(os: Os, base: &Path, parts: &[&str]) -> PathBuf {
    let windows = os == Os::Windows;
    let mut path = base.as_os_str().to_owned();
    for part in parts {
        let separated = match path.as_encoded_bytes().last() {
            Some(b'/') => true,
            Some(b'\\') => windows,
            _ => false,
        };
        if !separated {
            path.push(if windows { "\\" } else { "/" });
        }
        path.push(part);
    }
    PathBuf::from(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MapVars;

    const ID: &str = "net.decryptology.sample";

    fn folders(os: Os, vars: &[(&str, &str)]) -> Result<[String; 5], FolderNotKnown> {
        let vars = vars
            .iter()
            .fold(MapVars::new(), |all, (key, value)| all.with(key, value));
        let f = tauri_folders(ID, os, &vars)?;
        Ok([f.data, f.config, f.local, f.cache, f.log].map(|p| p.to_string_lossy().into_owned()))
    }

    #[test]
    fn each_system_has_its_folders() {
        assert_eq!(
            folders(Os::MacOs, &[("HOME", "/Users/u"), ("XDG_DATA_HOME", "/x")]).unwrap(),
            [
                "/Users/u/Library/Application Support/net.decryptology.sample",
                "/Users/u/Library/Application Support/net.decryptology.sample",
                "/Users/u/Library/Application Support/net.decryptology.sample",
                "/Users/u/Library/Caches/net.decryptology.sample",
                "/Users/u/Library/Logs/net.decryptology.sample",
            ]
        );
        let windows = [
            ("APPDATA", r"C:\Users\u\AppData\Roaming"),
            ("LOCALAPPDATA", r"C:\Users\u\AppData\Local\"),
        ];
        assert_eq!(
            folders(Os::Windows, &windows).unwrap(),
            [
                r"C:\Users\u\AppData\Roaming\net.decryptology.sample",
                r"C:\Users\u\AppData\Roaming\net.decryptology.sample",
                r"C:\Users\u\AppData\Local\net.decryptology.sample",
                r"C:\Users\u\AppData\Local\net.decryptology.sample",
                r"C:\Users\u\AppData\Local\net.decryptology.sample\logs",
            ]
        );
        // A relative XDG value counts as none.
        for vars in [
            vec![("HOME", "/home/u")],
            vec![("HOME", "/home/u"), ("XDG_CACHE_HOME", "cache")],
        ] {
            assert_eq!(
                folders(Os::Linux, &vars).unwrap(),
                [
                    "/home/u/.local/share/net.decryptology.sample",
                    "/home/u/.config/net.decryptology.sample",
                    "/home/u/.local/share/net.decryptology.sample",
                    "/home/u/.cache/net.decryptology.sample",
                    "/home/u/.local/share/net.decryptology.sample/logs",
                ]
            );
        }
    }

    #[test]
    fn on_linux_the_xdg_variables_move_the_folders() {
        let moved = [
            ("XDG_DATA_HOME", "/d"),
            ("XDG_CONFIG_HOME", "/c"),
            ("XDG_CACHE_HOME", "/k"),
        ];
        assert_eq!(
            folders(Os::Linux, &moved).unwrap(),
            [
                "/d/net.decryptology.sample",
                "/c/net.decryptology.sample",
                "/d/net.decryptology.sample",
                "/k/net.decryptology.sample",
                "/d/net.decryptology.sample/logs",
            ]
        );
    }

    #[test]
    fn a_missing_or_relative_variable_is_named_and_nothing_is_guessed() {
        let missing = |os, vars: &[(&str, &str)]| folders(os, vars).unwrap_err();
        assert_eq!(missing(Os::MacOs, &[]).variable, "HOME");
        assert_eq!(missing(Os::MacOs, &[("HOME", "u")]).variable, "HOME");
        assert_eq!(
            missing(Os::Linux, &[("XDG_DATA_HOME", "/d")]).variable,
            "HOME"
        );
        let profile = ("USERPROFILE", r"C:\Users\u");
        let no_roaming = missing(Os::Windows, &[profile, ("LOCALAPPDATA", r"C:\l")]);
        assert_eq!(no_roaming.variable, "APPDATA");
        let why = missing(Os::Windows, &[profile, ("APPDATA", r"C:\r")]).to_string();
        assert!(
            why.contains("not known") && why.contains("LOCALAPPDATA"),
            "{why}"
        );
    }
}
