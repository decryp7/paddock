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
//!   (`sun_path` is 104 bytes on macOS and 108 on Linux), so it takes a free port, as below.
//! - **Windows** (sccache has no unix sockets there): a free port the operating system chose (bound and released just before the server
//!   starts, so it is free by construction), never a number typed in the code or a table. One clear error when none can be had.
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

/// What the choice asks of the machine: a free port. A test gives a fake; [`LocalPorts`] is the real one.
pub trait Ports {
    /// A free port of 127.0.0.1 the operating system chose.
    fn free(&self) -> Result<u16, String>;
}

/// The real look: a bind on 127.0.0.1, released at once.
pub struct LocalPorts;

impl Ports for LocalPorts {
    fn free(&self) -> Result<u16, String> {
        std::net::TcpListener::bind(("127.0.0.1", 0))
            .and_then(|l| l.local_addr())
            .map(|a| a.port())
            .map_err(|e| format!("no free port on 127.0.0.1 ({e})"))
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
}

/// The one clear error: no way to give the server an address.
fn no_address(why: &str) -> String {
    format!(
        "no address for the job's sccache server: {why}. Next step: free the port or give the job a short temp folder (job-tmpdir sets PADDOCK_SOCKET_BASE); the job builds without the compile cache until then"
    )
}

/// The job's server endpoint, by the rules in the module text.
pub fn choose(inputs: &Inputs<'_>, ports: &dyn Ports) -> Result<Endpoint, String> {
    if inputs.unix {
        let socket = inputs.socket_base.unwrap_or(inputs.temp).join(SOCKET_FILE);
        if socket.as_os_str().len() <= MAX_SOCKET_PATH {
            return Ok(Endpoint::Socket(socket));
        }
    }
    ports.free().map(Endpoint::Port).map_err(|why| no_address(&why))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// A fake machine: the port it hands out, and how often it was asked.
    struct Fake {
        next: Option<u16>,
        asked: Cell<u32>,
    }

    impl Fake {
        fn new(next: Option<u16>) -> Fake {
            Fake { next, asked: Cell::new(0) }
        }
    }

    impl Ports for Fake {
        fn free(&self) -> Result<u16, String> {
            self.asked.set(self.asked.get() + 1);
            self.next.ok_or_else(|| "no free port on 127.0.0.1 (fake)".to_string())
        }
    }

    fn inputs<'a>(unix: bool, base: Option<&'a Path>, temp: &'a Path) -> Inputs<'a> {
        Inputs {
            unix,
            socket_base: base,
            temp,
        }
    }

    #[test]
    fn a_unix_job_listens_on_a_socket_in_its_own_socket_folder_and_asks_for_no_port() {
        let fake = Fake::new(Some(5000));
        let e = choose(&inputs(true, Some(Path::new("/s/pd-1")), Path::new("/t")), &fake).unwrap();
        assert_eq!(e, Endpoint::Socket(PathBuf::from("/s/pd-1/paddock-sccache.sock")));
        assert_eq!(e.env_line(), "SCCACHE_SERVER_UDS=/s/pd-1/paddock-sccache.sock");
        assert_eq!(fake.asked.get(), 0, "a socket needs no number");
    }

    #[test]
    fn without_a_socket_folder_the_jobs_temp_folder_holds_the_socket() {
        let e = choose(&inputs(true, None, Path::new("/tmp/job")), &Fake::new(None)).unwrap();
        assert_eq!(e, Endpoint::Socket(PathBuf::from("/tmp/job/paddock-sccache.sock")));
    }

    #[test]
    fn a_path_too_long_for_a_socket_takes_a_free_port_instead() {
        let long = PathBuf::from(format!("/{}", "a".repeat(90)));
        let e = choose(&inputs(true, None, &long), &Fake::new(Some(5123))).unwrap();
        assert_eq!(e, Endpoint::Port(5123));
        assert_eq!(e.env_line(), "SCCACHE_SERVER_PORT=5123");
        // The longest path that still fits keeps the socket.
        let fits = PathBuf::from(format!("/{}", "a".repeat(MAX_SOCKET_PATH - SOCKET_FILE.len() - 2)));
        assert!(matches!(
            choose(&inputs(true, None, &fits), &Fake::new(Some(1))).unwrap(),
            Endpoint::Socket(_)
        ));
    }

    #[test]
    fn windows_takes_a_free_port_even_when_a_short_socket_folder_exists() {
        let fake = Fake::new(Some(5321));
        let e = choose(&inputs(false, Some(Path::new("C:/s")), Path::new("C:/t")), &fake).unwrap();
        assert_eq!(e, Endpoint::Port(5321));
    }

    #[test]
    fn a_machine_with_no_free_port_is_the_same_one_clear_error() {
        let err = choose(&inputs(false, None, Path::new("C:/t")), &Fake::new(None)).unwrap_err();
        assert!(
            err.starts_with("no address for the job's sccache server") && err.contains("Next step"),
            "{err}"
        );
    }

    #[test]
    fn the_real_ports_hand_out_a_bindable_port() {
        let free = LocalPorts.free().unwrap();
        assert!(
            std::net::TcpListener::bind(("127.0.0.1", free)).is_ok(),
            "port {free} was handed out as free"
        );
    }
}
