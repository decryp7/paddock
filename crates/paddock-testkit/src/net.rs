//! [`HeldPort`]: a loopback port that no server of the test's own answers on, held for as long as the test needs it
//! (ADR 0023, check C39).
//!
//! A test that wants "nothing useful listens there" must not read a port off a listener and drop the listener: the port is
//! free again, and the OS may hand it to another process (on a shared CI runner, a concurrent test's fake server) before
//! the test connects, so the test talks to that server. A [`HeldPort`] keeps the port taken and answers every connection by
//! closing it, so a client sees a connection that ends without an answer, on every OS and at once.
//!
//! No held port can *refuse* a connection on every OS: [`HeldPort::refusing`] (a socket bound without listening) is refused at
//! once on Linux, after about 2 s of SYN retries on Windows, and not at all on macOS, which drops the attempt so the client
//! times out. A test that needs "refused" on every OS injects a connector that refuses (the code under test has a connector
//! port) or tests its error mapping with a constructed `ErrorKind::ConnectionRefused`; an end-to-end refusal test through
//! `refusing()` runs on Linux only.

pub use crate::broken_server::{BrokenServer, Mode, broken_server};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// A temporary folder short enough to hold a Unix socket (a path of about 100 bytes at most: `sun_path`). The runner's temporary
/// folder can be long (a job's own folder under a volume), so the folder is made under `/tmp` when the system's would not leave
/// room for a socket name of `room` bytes (the same fallback the product's own listener uses). On Windows it is the normal one.
pub fn socket_dir(room: usize) -> tempfile::TempDir {
    socket_dir_under(std::env::temp_dir(), room)
}

/// [`socket_dir`] with the system's temporary folder given (a test passes a long one).
fn socket_dir_under(base: std::path::PathBuf, room: usize) -> tempfile::TempDir {
    const MAX_SOCKET_PATH: usize = 100;
    // The folder's own name: a prefix and six random characters, then a separator.
    const FOLDER_NAME: usize = "pd".len() + 6 + 2;
    let base = if cfg!(unix) && base.as_os_str().len() + FOLDER_NAME + room > MAX_SOCKET_PATH {
        std::path::PathBuf::from("/tmp")
    } else {
        base
    };
    tempfile::Builder::new()
        .prefix("pd")
        .tempdir_in(base)
        .expect("a temporary folder")
}

/// How a [`HeldPort`] ends each connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// An orderly close (FIN): the client reads the end of the stream.
    HangUp,
    /// An abortive close (`SO_LINGER` 0, a TCP reset): the client's next read or write fails with "connection reset".
    Reset,
}

/// A loopback port taken for the life of this value, where every connection is accepted and closed at once (or, for
/// [`HeldPort::refusing`], not listened on at all). Dropping it stops the accept loop, joins its thread and frees the port.
#[derive(Debug)]
pub struct HeldPort {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    acceptor: Option<JoinHandle<()>>,
    /// The bound socket of a [`HeldPort::refusing`] port, kept open so the port stays taken.
    _bound: Option<socket2::Socket>,
}

impl HeldPort {
    /// A port that hangs up: each connection is closed in order, so the client reads the end of the stream without an answer.
    pub fn hang_up() -> HeldPort {
        HeldPort::start(Ending::HangUp)
    }

    /// A port that resets: each connection is aborted (`SO_LINGER` 0), so the client gets "connection reset" at once.
    pub fn reset() -> HeldPort {
        HeldPort::start(Ending::Reset)
    }

    /// A port that refuses: a socket is bound but never listens, so a client's connect is refused where the OS does that (see
    /// the module notes: Linux at once, Windows after about 2 s, macOS never, the attempt times out). The port stays taken.
    pub fn refusing() -> HeldPort {
        let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None)
            .expect("a TCP socket");
        socket
            .bind(&SocketAddr::from((Ipv4Addr::LOCALHOST, 0)).into())
            .expect("bind a loopback port");
        let addr = socket
            .local_addr()
            .expect("the bound address")
            .as_socket()
            .expect("an IP address");
        HeldPort {
            addr,
            stop: Arc::new(AtomicBool::new(false)),
            acceptor: None,
            _bound: Some(socket),
        }
    }

    fn start(ending: Ending) -> HeldPort {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind a loopback port");
        let addr = listener.local_addr().expect("the bound address");
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let acceptor = std::thread::spawn(move || {
            for conn in listener.incoming() {
                if s.load(Ordering::SeqCst) {
                    return;
                }
                if let Ok(conn) = conn {
                    end(conn, ending);
                }
            }
        });
        HeldPort {
            addr,
            stop,
            acceptor: Some(acceptor),
            _bound: None,
        }
    }

    /// The port.
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// The address, `127.0.0.1:<port>`.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// `http://127.0.0.1:<port>`, for a test that needs a URL.
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

fn end(conn: TcpStream, ending: Ending) {
    if ending == Ending::Reset {
        let _ = socket2::SockRef::from(&conn).set_linger(Some(Duration::ZERO));
    }
    drop(conn);
}

impl Drop for HeldPort {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the blocked `accept` with one connection: the listener is still open, so it lands in the backlog at once.
        if let Some(acceptor) = self.acceptor.take()
            && TcpStream::connect(self.addr).is_ok()
        {
            let _ = acceptor.join();
        }
    }
}

#[cfg(all(test, unix))]
mod socket_dir_tests {
    use super::*;

    #[test]
    fn a_long_system_temporary_folder_gives_a_folder_that_still_holds_a_socket() {
        // conformance: abs-path — Unix only: a long base under the folder every Unix has
        let long = std::path::PathBuf::from("/tmp").join("a".repeat(90));
        let dir = socket_dir_under(long, "/s.sock".len());
        assert!(
            dir.path().join("s.sock").as_os_str().len() <= 100,
            "{:?}",
            dir.path()
        );
    }

    #[test]
    fn a_short_system_temporary_folder_is_used_as_it_is() {
        // conformance: abs-path — Unix only: a short base under the folder every Unix has
        let base = std::path::PathBuf::from("/tmp");
        let dir = socket_dir_under(base.clone(), "/s.sock".len());
        assert_eq!(dir.path().parent(), Some(base.as_path()));
    }
}
