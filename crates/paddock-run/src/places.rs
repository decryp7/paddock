//! Where the state is kept, and where an outside caller can say otherwise.
//!
//! Precedence: (1) the environment, `DEVKIT_RUN_DIR`; (2) the `dir` key of the user's `config.toml`; (3) the folder of the program around it;
//! (4) the per-user state folder of the platform. A process with no `HOME` (a launchd daemon with `UserName`, a service) finds the home
//! through the user database. The core here is pure: the machine is the [`Host`],
//! and nothing is created here.

use crate::program::Around;
use paddock_env::{Os, There, there};
use std::path::{Path, PathBuf};

/// The name of its folder among those of other programs.
pub const FOLDER: &str = "devkit-run";

/// The user's settings file, in [`config_file`]'s folder.
pub const CONFIG_FILE: &str = "config.toml";

/// What the resolver needs from the machine: the OS, the user database, files and the dev-targets folder. Tests build their own.
pub struct Host<'a> {
    /// The platform whose conventions apply.
    pub os: Os,
    /// The home folder from the user database (asked only when the environment gives none).
    pub user_home: &'a dyn Fn() -> Option<PathBuf>,
    /// A small text file's contents; `None`: there is no such file. An error says why nobody knows what it holds.
    pub read_file: &'a dyn Fn(&Path) -> Result<Option<String>, String>,
    /// The state folder of the program around it ([`crate::program::Around::state`]).
    pub state: Option<PathBuf>,
    /// Its folder of the run logs ([`crate::program::Around::runs`]).
    pub runs: Option<PathBuf>,
    /// Its earlier state folders ([`crate::program::Around::earlier`]).
    pub earlier: Vec<PathBuf>,
}

impl Host<'static> {
    /// A machine with no home, no files and no old folders: what a test starts from.
    pub fn none() -> Host<'static> {
        Host {
            os: Os::Linux,
            user_home: &|| None,
            read_file: &|_| Ok(None),
            state: None,
            runs: None,
            earlier: Vec::new(),
        }
    }

    /// The real machine, with what `around` knows.
    pub fn real(around: &Around) -> Host<'static> {
        Host {
            os: Os::current(),
            user_home: &crate::userdb::home_of_current_user,
            read_file: &|p| match there(std::fs::read_to_string(p)) {
                There::Yes(text) if text.len() > 1 << 16 => Err("it is larger than 64 KiB".into()),
                There::Yes(text) => Ok(Some(text)),
                There::No => Ok(None),
                There::NotKnown(e) => Err(e.to_string()),
            },
            state: around.state.clone(),
            runs: around.runs.clone(),
            earlier: around.earlier.clone(),
        }
    }
}

fn looks_absolute(os: Os, p: &str) -> bool {
    if os == Os::Windows {
        let b = p.as_bytes();
        b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b[2] == b'\\' || b[2] == b'/')
    } else {
        p.starts_with('/')
    }
}

fn absolute(get: &dyn Fn(&str) -> Option<String>, os: Os, key: &str) -> Option<PathBuf> {
    get(key)
        .filter(|v| looks_absolute(os, v))
        .map(PathBuf::from)
}

/// The home folder: `HOME` (`USERPROFILE` on Windows) when it is absolute, else the user database's.
pub fn home(get: &dyn Fn(&str) -> Option<String>, host: &Host<'_>) -> Option<PathBuf> {
    let key = if host.os == Os::Windows {
        "USERPROFILE"
    } else {
        "HOME"
    };
    absolute(get, host.os, key).or_else(|| (host.user_home)())
}

/// The per-user state folder: macOS `~/Library/Application Support/devkit-run`, Linux `$XDG_STATE_HOME/devkit-run` else `~/.local/state/devkit-run`,
/// Windows `%LOCALAPPDATA%\devkit-run`. `None` when no home can be found.
pub fn state_dir(get: &dyn Fn(&str) -> Option<String>, host: &Host<'_>) -> Option<PathBuf> {
    let base = match host.os {
        Os::MacOs => home(get, host)?.join("Library").join("Application Support"),
        Os::Linux => absolute(get, host.os, "XDG_STATE_HOME")
            .or_else(|| home(get, host).map(|h| h.join(".local").join("state")))?,
        Os::Windows => absolute(get, host.os, "LOCALAPPDATA")
            .or_else(|| home(get, host).map(|h| h.join("AppData").join("Local")))?,
    };
    Some(base.join(FOLDER))
}

/// The user's settings file: macOS `~/Library/Application Support/devkit-run/config.toml`, Linux `$XDG_CONFIG_HOME/devkit-run/config.toml` else
/// `~/.config/devkit-run/config.toml`, Windows `%APPDATA%\devkit-run\config.toml`.
pub fn config_file(get: &dyn Fn(&str) -> Option<String>, host: &Host<'_>) -> Option<PathBuf> {
    let base = match host.os {
        Os::MacOs => home(get, host)?.join("Library").join("Application Support"),
        Os::Linux => absolute(get, host.os, "XDG_CONFIG_HOME")
            .or_else(|| home(get, host).map(|h| h.join(".config")))?,
        Os::Windows => absolute(get, host.os, "APPDATA")
            .or_else(|| home(get, host).map(|h| h.join("AppData").join("Roaming")))?,
    };
    Some(base.join(FOLDER).join(CONFIG_FILE))
}

/// The `dir` key of a `config.toml`: a top-level string (`dir = "/x"` or `dir = '/x'`); comments, blank lines
/// and other keys are skipped, and the first table header ends the top level. `Err` says what is wrong with the value.
pub fn dir_from_config(text: &str, os: Os) -> Result<Option<PathBuf>, String> {
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            break;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() != "dir" {
            continue;
        }
        let v = value.trim();
        let parsed = if let Some(rest) = v.strip_prefix('\'') {
            rest.split_once('\'').map(|(s, _)| s.to_string())
        } else if let Some(rest) = v.strip_prefix('"') {
            let mut out = String::new();
            let mut chars = rest.chars();
            let mut closed = false;
            while let Some(c) = chars.next() {
                match c {
                    '"' => {
                        closed = true;
                        break;
                    }
                    '\\' => match chars.next() {
                        Some('\\') => out.push('\\'),
                        Some('"') => out.push('"'),
                        _ => {
                            return Err(format!(
                                "dir = {v}: only \\\\ and \\\" are escapes (use a 'literal string' for a Windows path)"
                            ));
                        }
                    },
                    c => out.push(c),
                }
            }
            closed.then_some(out)
        } else {
            None
        };
        let Some(dir) = parsed.filter(|d| !d.is_empty()) else {
            return Err(format!("dir = {v} is not a quoted, non-empty string"));
        };
        return if looks_absolute(os, &dir) {
            Ok(Some(PathBuf::from(dir)))
        } else {
            Err(format!("dir = {dir:?} is not an absolute folder"))
        };
    }
    Ok(None)
}

/// The `record` key of a `config.toml`: whether this machine keeps a record of its own commands. Off unless the line `record = true` stands
/// before the first table.
pub fn record_from_config(text: &str) -> bool {
    key_from_config(text, "record").is_some_and(|v| v == "true")
}

/// The value of a key that takes no string, as it stands before the first table.
pub fn key_from_config(text: &str, key: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .take_while(|l| !l.starts_with('['))
        .filter_map(|l| l.split('#').next()?.split_once('='))
        .find(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim().to_string())
}

/// Which step of the precedence gave the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The environment.
    Env,
    /// The user's `config.toml`.
    ConfigFile(PathBuf),
    /// The one of the program around it.
    Around,
    /// The platform's per-user state folder.
    Default,
    /// Nothing above worked (no home): `$TMPDIR/devkit-run`.
    TempFallback,
}

/// The state folder, how it was found, and what to tell the user about a settings file that could not be used.
pub fn resolve_root(
    get: &dyn Fn(&str) -> Option<String>,
    host: &Host<'_>,
    warnings: &mut Vec<String>,
) -> (PathBuf, Source) {
    let first = |names: &[&str]| names.iter().find_map(|n| get(n).filter(|v| !v.is_empty()));
    if let Some(v) = first(&["DEVKIT_RUN_DIR"]) {
        return (PathBuf::from(v), Source::Env);
    }
    if let Some(file) = config_file(get, host)
        // conformance: dropped-error — the reader of all its settings (`boot::config_of`) reads the same file and says why it cannot
        && let Ok(Some(text)) = (host.read_file)(&file)
    {
        match dir_from_config(&text, host.os) {
            Ok(Some(dir)) => return (dir, Source::ConfigFile(file)),
            Ok(None) => {}
            Err(e) => warnings.push(format!("{}: {e}; using the default folder", file.display())),
        }
    }
    if let Some(dir) = &host.state {
        return (dir.clone(), Source::Around);
    }
    if let Some(dir) = state_dir(get, host) {
        return (dir, Source::Default);
    }
    let base = first(&["TMPDIR", "TEMP"]).unwrap_or_else(|| "/tmp".into());
    (PathBuf::from(base).join("devkit-run"), Source::TempFallback)
}

/// The earlier state folders whose history goes on in `root`. None where the environment names the folder: a caller that names it (a test, a
/// CI job) never reads the machine's older ones (ER-14).
pub fn earlier(host: &Host<'_>, root: &Path, source: &Source) -> Vec<PathBuf> {
    if matches!(source, Source::Env | Source::TempFallback) {
        return Vec::new();
    }
    host.earlier
        .iter()
        .filter(|e| *e != root)
        .cloned()
        .collect()
}

// The cases are Unix path text (`/h`, `/Users/u`, XDG values): `Path::is_absolute` reads them as absolute only on Unix, where `run`'s
// tests run (C171: a Unix-only case sits behind `cfg(unix)`).
#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect()
    }

    fn host(
        os: Os,
        user_home: &'static dyn Fn() -> Option<PathBuf>,
        read: &'static dyn Fn(&Path) -> Result<Option<String>, String>,
    ) -> Host<'static> {
        Host {
            os,
            user_home,
            read_file: read,
            ..Host::none()
        }
    }

    fn root_of(m: &HashMap<String, String>, h: &Host<'_>) -> (PathBuf, Source) {
        resolve_root(&|k| m.get(k).cloned(), h, &mut Vec::new())
    }

    #[test]
    fn the_default_is_the_platforms_per_user_state_folder() {
        let m = env(&[("HOME", "/Users/u")]);
        let none = &|| None;
        let nofile = &|_: &Path| Ok(None);
        let (d, s) = root_of(&m, &host(Os::MacOs, none, nofile));
        assert_eq!(
            (d, s),
            (
                PathBuf::from("/Users/u/Library/Application Support/devkit-run"),
                Source::Default
            )
        );
        assert_eq!(
            root_of(&m, &host(Os::Linux, none, nofile)).0,
            PathBuf::from("/Users/u/.local/state/devkit-run")
        );
        let m2 = env(&[("HOME", "/h"), ("XDG_STATE_HOME", "/xs")]);
        assert_eq!(
            root_of(&m2, &host(Os::Linux, none, nofile)).0,
            PathBuf::from("/xs/devkit-run")
        );
        let relative = env(&[("HOME", "/h"), ("XDG_STATE_HOME", "rel")]);
        assert_eq!(
            root_of(&relative, &host(Os::Linux, none, nofile)).0,
            PathBuf::from("/h/.local/state/devkit-run"),
            "a relative XDG value is ignored"
        );
        let win = env(&[("LOCALAPPDATA", "C:\\Users\\u\\AppData\\Local")]);
        assert_eq!(
            root_of(&win, &host(Os::Windows, none, nofile)).0,
            PathBuf::from("C:\\Users\\u\\AppData\\Local").join("devkit-run")
        );
    }

    #[test]
    fn precedence_is_the_environment_then_the_config_file_then_the_default() {
        let none = &|| None;
        let file = &|p: &Path| {
            Ok(p.ends_with("devkit-run/config.toml")
                .then(|| "dir = \"/from/config\"\n".to_string()))
        };
        let h = host(Os::Linux, none, file);
        let m = env(&[("HOME", "/h")]);
        assert_eq!(
            root_of(&m, &h),
            (
                PathBuf::from("/from/config"),
                Source::ConfigFile(PathBuf::from("/h/.config/devkit-run/config.toml"))
            )
        );
        // The environment wins over the file; the names of the tool that is gone say nothing.
        let m = env(&[("HOME", "/h"), ("DEVKIT_RUN_DIR", "/e1")]);
        assert_eq!(root_of(&m, &h), (PathBuf::from("/e1"), Source::Env));
        let m = env(&[("HOME", "/h"), ("PLOCK_DIR", "/e2")]);
        assert_eq!(root_of(&m, &h).0, PathBuf::from("/from/config"));
        // Without the file the default is used.
        let nofile = &|_: &Path| Ok(None);
        assert_eq!(
            root_of(&env(&[("HOME", "/h")]), &host(Os::Linux, none, nofile)).0,
            PathBuf::from("/h/.local/state/devkit-run")
        );
    }

    #[test]
    fn a_daemon_without_home_finds_it_through_the_user_database() {
        let db = &|| Some(PathBuf::from("/Users/runner"));
        let nofile = &|_: &Path| Ok(None);
        let (d, s) = root_of(&HashMap::new(), &host(Os::MacOs, db, nofile));
        assert_eq!(
            (d, s),
            (
                PathBuf::from("/Users/runner/Library/Application Support/devkit-run"),
                Source::Default
            )
        );
        // The config file is looked up under the same home.
        let file = &|p: &Path| {
            let its = "/Users/runner/Library/Application Support/devkit-run/config.toml";
            Ok((p == Path::new(its)).then(|| "dir = '/cfg'".to_string()))
        };
        assert_eq!(
            root_of(&HashMap::new(), &host(Os::MacOs, db, file)).0,
            PathBuf::from("/cfg")
        );
        // An empty or relative HOME is no home either.
        for bad in ["", "rel"] {
            assert_eq!(
                root_of(&env(&[("HOME", bad)]), &host(Os::MacOs, db, nofile)).0,
                PathBuf::from("/Users/runner/Library/Application Support/devkit-run")
            );
        }
        // No home anywhere: the temp fallback, never a panic.
        let none = &|| None;
        let m = env(&[("TMPDIR", "/t")]);
        assert_eq!(
            root_of(&m, &host(Os::MacOs, none, nofile)),
            (PathBuf::from("/t/devkit-run"), Source::TempFallback)
        );
    }

    #[test]
    fn the_config_files_dir_key() {
        let l = Os::Linux;
        assert_eq!(
            dir_from_config("# c\nother = 1\ndir = \"/a b\"  # x\n", l),
            Ok(Some(PathBuf::from("/a b")))
        );
        assert_eq!(
            dir_from_config("dir = '/lit'", l),
            Ok(Some(PathBuf::from("/lit")))
        );
        assert_eq!(
            dir_from_config("dir = 'C:\\x\\t'", Os::Windows),
            Ok(Some(PathBuf::from("C:\\x\\t")))
        );
        assert_eq!(
            dir_from_config("dir = \"C:\\\\x\"", Os::Windows),
            Ok(Some(PathBuf::from("C:\\x")))
        );
        assert_eq!(dir_from_config("", l), Ok(None));
        assert_eq!(
            dir_from_config("[t]\ndir = \"/in-table\"", l),
            Ok(None),
            "only the top level counts"
        );
        for bad in [
            "dir = /nope",
            "dir = \"\"",
            "dir = \"rel/dir\"",
            "dir = \"/open",
            "dir = \"C:\\x\"",
        ] {
            assert!(dir_from_config(bad, l).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_bad_config_file_is_reported_and_the_default_used() {
        let file = &|_: &Path| Ok(Some("dir = \"rel\"".to_string()));
        let none = &|| None;
        let h = host(Os::Linux, none, file);
        let m = env(&[("HOME", "/h")]);
        let mut w = Vec::new();
        let (d, s) = resolve_root(&|k| m.get(k).cloned(), &h, &mut w);
        assert_eq!(
            (d, s),
            (PathBuf::from("/h/.local/state/devkit-run"), Source::Default)
        );
        assert!(
            w.len() == 1 && w[0].contains("config.toml") && w[0].contains("absolute"),
            "{w:?}"
        );
    }

    #[test]
    fn the_folder_of_the_program_around_it_stands_between_the_settings_and_the_default() {
        let mut h = Host::none();
        h.state = Some(PathBuf::from("/around"));
        let home = env(&[("HOME", "/h")]);
        assert_eq!(
            root_of(&home, &h),
            (PathBuf::from("/around"), Source::Around)
        );
        let named = env(&[("HOME", "/h"), ("DEVKIT_RUN_DIR", "/e")]);
        assert_eq!(root_of(&named, &h).1, Source::Env);
        h.read_file = &|_| Ok(Some("dir = '/cfg'".into()));
        assert_eq!(root_of(&home, &h).0, PathBuf::from("/cfg"));
    }

    #[test]
    fn an_earlier_folder_is_read_unless_the_environment_names_the_folder() {
        let mut h = Host::none();
        h.earlier = vec![PathBuf::from("/old"), PathBuf::from("/older")];
        let of = |root: &str, s: &Source| earlier(&h, Path::new(root), s);
        assert_eq!(of("/new", &Source::Around), h.earlier);
        assert_eq!(
            of("/old", &Source::Default),
            [PathBuf::from("/older")],
            "the folder itself did not move"
        );
        assert!(of("/new", &Source::Env).is_empty());
    }
}
