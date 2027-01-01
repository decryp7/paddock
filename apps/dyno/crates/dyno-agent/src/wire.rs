//! How Dyno's processes speak to the agent over `paddock-ipc`: the one protocol version, the frame limit and the way to open
//! a connection, so the agent, the app and the tests cannot disagree. The command line (which must not link the agent) uses
//! the same constants from `dyno_core::protocol`.

use dyno_core::protocol::{MAX_FRAME, WIRE_MAJOR};
use paddock_env::hang_guard::at_most;
use paddock_ipc::handshake::HANDSHAKE_TIMEOUT;
use paddock_ipc::{Client, Connection, FrameLimit, Host, IpcError, ProtocolVersion, Token};
use paddock_jobs::time::{Clock, SystemClock};
use std::sync::Arc;

/// The protocol the handshake carries: [`WIRE_MAJOR`], minor 0.
pub fn protocol() -> ProtocolVersion {
    ProtocolVersion::new(WIRE_MAJOR, 0)
}

/// The frame limit of every connection to the agent.
pub fn limit() -> FrameLimit {
    FrameLimit::new(MAX_FRAME)
}

/// A fresh private endpoint and token for the agent.
pub fn listen() -> std::io::Result<Host> {
    let host = Host::listen(limit(), protocol())?.named("Dyno");
    // A client of a test that stands still between its call and its token is late, not silent.
    #[cfg(any(test, feature = "test-support"))]
    let host = host.with_clock(Arc::new(SystemClock), at_most(HANDSHAKE_TIMEOUT));
    Ok(host)
}

/// Connects to the agent at `endpoint` with its `token`.
pub fn connect(endpoint: &str, token: &Token) -> Result<Connection, IpcError> {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    Client::connect_on(endpoint, token, limit(), protocol(), &clock, at_most(HANDSHAKE_TIMEOUT))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_of_the_same_protocol_connects_and_another_major_is_refused_with_what_to_update() {
        let mut host = listen().unwrap();
        let (endpoint, token) = (host.endpoint().to_string(), host.token().clone());
        let e = endpoint.clone();
        let t = token.clone();
        let ok = std::thread::spawn(move || connect(&e, &t));
        assert!(host.accept(paddock_testkit::HANG_GUARD).is_ok());
        assert!(ok.join().unwrap().is_ok());
        let newer = ProtocolVersion::new(WIRE_MAJOR + 1, 0);
        let bad = std::thread::spawn(move || Client::connect(&endpoint, &token, limit(), newer));
        assert!(matches!(host.accept(paddock_testkit::HANG_GUARD), Err(IpcError::Version(m)) if m.contains("update")));
        assert!(matches!(bad.join().unwrap(), Err(IpcError::Version(_))));
        assert_eq!(limit().get(), MAX_FRAME);
    }
}
