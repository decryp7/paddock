//! Where a CI job's own sccache server listens (user decision 677; ER-22: the one function every step reads).
//!
//! Until 2026-12-17 every Linux job used the same port (4227). A runner container that shares its host's network (`network_mode: host`)
//! put two jobs' servers on one port: "Address in use" and "Failed to write dep-info" in five jobs of run 10728. A unix domain socket
//! in the job's own folder cannot collide with another job and needs no number: sccache 0.20.1 listens on `SCCACHE_SERVER_UDS` when it
//! is set, and the cache keys do not depend on the transport (measured 2026-12-18 on macOS: a build through the socket and the same
//! source through a TCP server on the same cache folder hit 1 of 1).
//!
//! - **Unix** (Linux, macOS): `<socket folder>/paddock-sccache.sock`. The socket folder is `PADDOCK_SOCKET_BASE` (job-tmpdir's short
//!   private folder) when the job has one, else the job's temp folder. A path longer than [`MAX_SOCKET_PATH`] bytes cannot be bound
//!   (`sun_path` is 104 bytes on macOS and 108 on Linux), so it takes the slot's port, as below.
//! - **Windows** (sccache has no unix sockets there), and a socket path that is too long: the job slot's own port (`ci isolation port
//!   sccache`, the slot table every host job already has). The server is stopped, then started, as before: nothing checks the port first.
//!
//! The choice is one [`Endpoint`], handed to the later steps as one environment variable ([`Endpoint::env`]); nothing downstream reads a
//! port number or a path of its own.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use std::path::{Path, PathBuf};

/// The variable sccache reads for a unix domain socket.
pub const SOCKET_ENV: &str = "SCCACHE_SERVER_UDS";
/// The variable sccache reads for a TCP port on 127.0.0.1.
pub const PORT_ENV: &str = "SCCACHE_SERVER_PORT";
/// The socket's file name inside the job's folder (the tmpdir sweeps look for it).
pub const SOCKET_FILE: &str = "paddock-sccache.sock";
/// The longest socket path used: below the smaller `sun_path` (104 bytes, macOS) with room for the terminator.
pub const MAX_SOCKET_PATH: usize = 100;

/// Where the job's server listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// A unix domain socket in the job's own folder.
    Socket(PathBuf),
    /// A TCP port on 127.0.0.1.
    Port(u16),
}

impl Endpoint {
    /// The one environment variable that tells every sccache client and the stats step where the server is.
    pub fn env(&self) -> (&'static str, String) {
        match self {
            Endpoint::Socket(p) => (SOCKET_ENV, p.display().to_string()),
            Endpoint::Port(n) => (PORT_ENV, n.to_string()),
        }
    }

    /// The same as one `KEY=value` line of `$GITHUB_ENV`.
    pub fn env_line(&self) -> String {
        let (k, v) = self.env();
        format!("{k}={v}")
    }
}

/// The job's server endpoint: a socket where one fits, else the slot's port (`slot_port` is asked only then). One clear error when the
/// slot has none.
pub fn choose(
    unix: bool,
    socket_base: Option<&Path>,
    temp: &Path,
    slot_port: impl FnOnce() -> Result<u16, String>,
) -> Result<Endpoint, String> {
    let socket = socket_base.unwrap_or(temp).join(SOCKET_FILE);
    if unix && socket.as_os_str().len() <= MAX_SOCKET_PATH {
        return Ok(Endpoint::Socket(socket));
    }
    // A socket that did not fit is named in the error: sccache #2541 fails such a path in the server with "path must be shorter than SUN_LEN".
    let too_long = if unix && socket.as_os_str().len() > MAX_SOCKET_PATH {
        format!(
            "the socket path {} is {} bytes, over the {MAX_SOCKET_PATH} a unix socket can bind (sccache #2541); ",
            socket.display(),
            socket.as_os_str().len()
        )
    } else {
        String::new()
    };
    slot_port().map(Endpoint::Port).map_err(|why| {
        format!(
            "no address for the job's sccache server: {too_long}{why}. Next step: give the job a short temp folder (job-tmpdir sets PADDOCK_SOCKET_BASE) or a slot with a port; the job builds without the compile cache until then"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot() -> Result<u16, String> {
        Ok(4229)
    }

    fn no_slot() -> Result<u16, String> {
        Err("the slot table has no sccache port".to_string())
    }

    #[test]
    fn a_unix_job_listens_on_a_socket_in_its_own_socket_folder_and_asks_for_no_slot() {
        let e = choose(true, Some(Path::new("s/pd-1")), Path::new("t"), no_slot).unwrap();
        assert_eq!(e, Endpoint::Socket(Path::new("s/pd-1").join(SOCKET_FILE)));
        assert_eq!(
            e.env_line(),
            format!("SCCACHE_SERVER_UDS={}", Path::new("s/pd-1").join(SOCKET_FILE).display())
        );
    }

    #[test]
    fn without_a_socket_folder_the_jobs_temp_folder_holds_the_socket() {
        let e = choose(true, None, Path::new("tmp/job"), no_slot).unwrap();
        assert_eq!(e, Endpoint::Socket(Path::new("tmp/job").join(SOCKET_FILE)));
    }

    #[test]
    fn a_path_too_long_for_a_socket_takes_the_slots_port_instead() {
        let e = choose(true, None, &PathBuf::from("a".repeat(90)), slot).unwrap();
        assert_eq!(
            (e.clone(), e.env_line()),
            (Endpoint::Port(4229), "SCCACHE_SERVER_PORT=4229".to_string())
        );
        // The longest path that still fits keeps the socket.
        let fits = PathBuf::from("a".repeat(MAX_SOCKET_PATH - SOCKET_FILE.len() - 1));
        assert!(matches!(choose(true, None, &fits, no_slot).unwrap(), Endpoint::Socket(_)));
    }

    #[test]
    fn windows_takes_the_slots_port_even_when_a_short_socket_folder_exists() {
        assert_eq!(
            choose(false, Some(Path::new("s")), Path::new("t"), slot).unwrap(),
            Endpoint::Port(4229)
        );
    }

    /// sccache #2541: a socket path over the platform's limit fails in the server with "path must be shorter than SUN_LEN". A path over
    /// [`MAX_SOCKET_PATH`] bytes is never handed to sccache; with no slot port to fall back to, the one error names the path, its length and the limit.
    #[test]
    fn a_socket_path_over_100_bytes_is_refused_with_its_length_and_the_limit_when_there_is_no_slot() {
        let long = PathBuf::from("a".repeat(95));
        let err = choose(true, None, &long, no_slot).unwrap_err();
        let path = long.join(SOCKET_FILE);
        assert!(
            err.contains(&path.display().to_string()) && err.contains(&format!("{} bytes", path.as_os_str().len())) && err.contains("100"),
            "{err}"
        );
        assert!(
            err.contains("job-tmpdir sets PADDOCK_SOCKET_BASE"),
            "the next step: a short folder: {err}"
        );
        // A path that fits is never refused.
        assert!(choose(true, None, Path::new("t"), no_slot).is_ok());
    }

    #[test]
    fn a_slot_table_without_a_port_is_one_clear_error_with_the_next_step() {
        let err = choose(false, None, Path::new("t"), no_slot).unwrap_err();
        assert!(
            err.starts_with("no address for the job's sccache server") && err.contains("slot table") && err.contains("Next step"),
            "{err}"
        );
    }
}
