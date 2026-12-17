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
//!   sccache`, the slot table every host job already has), checked free before the server starts: nothing may answer on it. No new
//!   listener is opened to find a number (docs/ipc-endpoints.toml lists every listen site).
//!
//! The choice is one [`Endpoint`], handed to the later steps as one environment variable ([`Endpoint::env`]); nothing downstream reads a
//! port number or a path of its own.

use std::path::{Path, PathBuf};

/// The variable sccache reads for a unix domain socket.
pub const SOCKET_ENV: &str = "SCCACHE_SERVER_UDS";
/// The variable sccache reads for a TCP port on 127.0.0.1.
pub const PORT_ENV: &str = "SCCACHE_SERVER_PORT";
/// The socket's file name inside the job's folder.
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

/// What the choice asks of the machine: whether a port is free. A test gives a fake; [`LocalPorts`] is the real one.
pub trait Ports {
    /// `Ok` when nothing answers on 127.0.0.1:`port`.
    fn verify(&self, port: u16) -> Result<(), String>;
}

/// The real look: a connect to 127.0.0.1 that must be refused.
pub struct LocalPorts;

impl Ports for LocalPorts {
    fn verify(&self, port: u16) -> Result<(), String> {
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        match std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(2)) {
            Ok(_) => Err(format!("port {port} on 127.0.0.1 already has a listener")),
            Err(_) => Ok(()),
        }
    }
}

/// What the choice reads.
pub struct Inputs<'a> {
    /// A unix runner (sockets work).
    pub unix: bool,
    /// `PADDOCK_SOCKET_BASE`: the job's short private socket folder, when job-tmpdir made one.
    pub socket_base: Option<&'a Path>,
    /// The job's own temp folder.
    pub temp: &'a Path,
    /// The job slot's own port, asked only when no socket can be used.
    pub slot_port: &'a dyn Fn() -> Result<u16, String>,
}

/// The one clear error: no way to give the server an address.
fn no_address(why: &str) -> String {
    format!(
        "no address for the job's sccache server: {why}. Next step: free the port or give the job a short temp folder (job-tmpdir sets PADDOCK_SOCKET_BASE); the job builds without the compile cache until then"
    )
}

/// The socket path the job would use, when a socket can be used at all: a unix runner and a path that fits.
pub fn socket_for(unix: bool, socket_base: Option<&Path>, temp: &Path) -> Option<PathBuf> {
    let socket = socket_base.unwrap_or(temp).join(SOCKET_FILE);
    (unix && socket.as_os_str().len() <= MAX_SOCKET_PATH).then_some(socket)
}

/// The job's server endpoint, by the rules in the module text.
pub fn choose(inputs: &Inputs<'_>, ports: &dyn Ports) -> Result<Endpoint, String> {
    if let Some(socket) = socket_for(inputs.unix, inputs.socket_base, inputs.temp) {
        return Ok(Endpoint::Socket(socket));
    }
    let port = (inputs.slot_port)().map_err(|why| no_address(&why))?;
    ports.verify(port).map(|()| Endpoint::Port(port)).map_err(|why| no_address(&why))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// A fake machine: which ports have a listener.
    struct Fake {
        busy: Vec<u16>,
    }

    impl Ports for Fake {
        fn verify(&self, port: u16) -> Result<(), String> {
            if self.busy.contains(&port) {
                Err(format!("port {port} on 127.0.0.1 already has a listener"))
            } else {
                Ok(())
            }
        }
    }

    fn fake(busy: &[u16]) -> Fake {
        Fake { busy: busy.to_vec() }
    }

    fn slot_4229() -> Result<u16, String> {
        Ok(4229)
    }

    fn no_slot() -> Result<u16, String> {
        Err("the slot table has no sccache port".to_string())
    }

    fn inputs<'a>(unix: bool, base: Option<&'a Path>, temp: &'a Path, slot: &'a dyn Fn() -> Result<u16, String>) -> Inputs<'a> {
        Inputs {
            unix,
            socket_base: base,
            temp,
            slot_port: slot,
        }
    }

    #[test]
    fn a_unix_job_listens_on_a_socket_in_its_own_socket_folder_and_asks_for_no_slot() {
        let e = choose(&inputs(true, Some(Path::new("s/pd-1")), Path::new("t"), &no_slot), &fake(&[])).unwrap();
        assert_eq!(e, Endpoint::Socket(Path::new("s/pd-1").join(SOCKET_FILE)));
        assert_eq!(
            e.env_line(),
            format!("SCCACHE_SERVER_UDS={}", Path::new("s/pd-1").join(SOCKET_FILE).display())
        );
    }

    #[test]
    fn without_a_socket_folder_the_jobs_temp_folder_holds_the_socket() {
        let e = choose(&inputs(true, None, Path::new("tmp/job"), &no_slot), &fake(&[])).unwrap();
        assert_eq!(e, Endpoint::Socket(Path::new("tmp/job").join(SOCKET_FILE)));
    }

    #[test]
    fn a_path_too_long_for_a_socket_takes_the_slots_port_instead() {
        let long = PathBuf::from("a".repeat(90));
        let e = choose(&inputs(true, None, &long, &slot_4229), &fake(&[])).unwrap();
        assert_eq!(e, Endpoint::Port(4229));
        assert_eq!(e.env_line(), "SCCACHE_SERVER_PORT=4229");
        // The longest path that still fits keeps the socket.
        let fits = PathBuf::from("a".repeat(MAX_SOCKET_PATH - SOCKET_FILE.len() - 1));
        assert!(matches!(
            choose(&inputs(true, None, &fits, &no_slot), &fake(&[])).unwrap(),
            Endpoint::Socket(_)
        ));
    }

    #[test]
    fn windows_takes_the_slots_port_even_when_a_short_socket_folder_exists() {
        let e = choose(&inputs(false, Some(Path::new("s")), Path::new("t"), &slot_4229), &fake(&[])).unwrap();
        assert_eq!(e, Endpoint::Port(4229));
    }

    #[test]
    fn a_busy_slot_port_is_one_clear_error_that_names_the_port_and_the_next_step() {
        let err = choose(&inputs(false, None, Path::new("t"), &slot_4229), &fake(&[4229])).unwrap_err();
        assert!(
            err.starts_with("no address for the job's sccache server") && err.contains("4229") && err.contains("Next step"),
            "{err}"
        );
    }

    #[test]
    fn a_slot_table_without_a_port_is_the_same_one_clear_error() {
        let err = choose(&inputs(false, None, Path::new("t"), &no_slot), &fake(&[])).unwrap_err();
        assert!(
            err.starts_with("no address for the job's sccache server") && err.contains("slot table"),
            "{err}"
        );
    }

    #[test]
    fn the_real_ports_see_a_listener_and_a_free_port() {
        let held = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let busy = held.local_addr().unwrap().port();
        assert!(LocalPorts.verify(busy).unwrap_err().contains("listener"));
        assert!(LocalPorts.verify(1).is_ok(), "port 1 is privileged and unused");
    }
}
