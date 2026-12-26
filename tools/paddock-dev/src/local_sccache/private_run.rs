//! The one way a test or a scratch run gets a PRIVATE sccache setting: its own port, cache folder, tool home and an empty credentials
//! file, set together and before the first call of any client (`--version` included). It refuses the machine's port 4226.
//!
//! Why (lessons.md, 2026-12-20, twice in one day): a client without its own port talks to the shared server on 4226, and a run
//! without its own credentials file reads the user's real one and configures a private server for the real store.

use super::{DEFAULT_PORT, env_file, parse_env_file};
use paddock_ci_config::settings::{PADDOCK_DEV_HOME, PADDOCK_SCCACHE_ENV_FILE};
use std::collections::HashMap;
use std::path::Path;

/// The variables of a private run under `home` (a folder the caller owns), serving on `port`: `SCCACHE_SERVER_PORT`, `SCCACHE_DIR`,
/// `SCCACHE_ERROR_LOG`, `PADDOCK_DEV_HOME` and `PADDOCK_SCCACHE_ENV_FILE` (an empty file made here, so the run is local-disk only).
/// `PATH` is left to the caller. An error, and nothing written, for the default port.
pub(crate) fn private_env(home: &Path, port: u16) -> Result<HashMap<String, String>, String> {
    if port == DEFAULT_PORT {
        return Err(format!(
            "port {DEFAULT_PORT} is the machine's shared sccache server; a private run needs a port of its own"
        ));
    }
    std::fs::create_dir_all(home).map_err(|e| format!("cannot make {}: {e}", home.display()))?;
    let creds = home.join("no-credentials.env");
    std::fs::write(&creds, "").map_err(|e| format!("cannot write {}: {e}", creds.display()))?;
    let s = |p: &Path| p.display().to_string();
    Ok(HashMap::from([
        ("SCCACHE_SERVER_PORT".to_string(), port.to_string()),
        ("SCCACHE_DIR".to_string(), s(&home.join("cache"))),
        ("SCCACHE_ERROR_LOG".to_string(), s(&home.join("sccache.log"))),
        (PADDOCK_DEV_HOME.name.to_string(), s(home)),
        (PADDOCK_SCCACHE_ENV_FILE.name.to_string(), s(&creds)),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_run_has_its_own_port_folders_and_no_credentials() {
        let home = tempfile::tempdir().unwrap();
        let e = private_env(home.path(), 47001).unwrap();
        assert_eq!(e["SCCACHE_SERVER_PORT"], "47001");
        for k in [
            "SCCACHE_DIR",
            "SCCACHE_ERROR_LOG",
            PADDOCK_DEV_HOME.name,
            PADDOCK_SCCACHE_ENV_FILE.name,
        ] {
            assert!(
                Path::new(&e[k]).starts_with(home.path()),
                "{k} stays under the private home: {}",
                e[k]
            );
        }
        let file = env_file(&e).unwrap();
        assert!(
            file.starts_with(home.path()),
            "the credentials file is the private one, never the user's"
        );
        assert!(
            parse_env_file(&std::fs::read_to_string(&file).unwrap()).is_empty(),
            "it holds no keys"
        );
    }

    #[test]
    fn the_machines_own_port_is_refused_and_nothing_is_written() {
        let home = tempfile::tempdir().unwrap();
        let sub = home.path().join("p");
        let err = private_env(&sub, DEFAULT_PORT).unwrap_err();
        assert!(err.contains("shared sccache server"), "{err}");
        assert!(!sub.try_exists().unwrap(), "positive control: a refused call wrote nothing");
        assert!(private_env(&sub, DEFAULT_PORT + 1).is_ok(), "the next port is fine");
    }
}
