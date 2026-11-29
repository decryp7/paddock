//! [`url`]: a stand-in for the CI server (Gitea), for a test of code that reads CI runs (ER-14: a test never reaches a real service).
//!
//! Code that defaults to the real server refuses to under a test run (`paddock-dev`'s `ci_server`), so a test sets
//! `GITHUB_SERVER_URL` to this URL (`TestCommand::env("GITHUB_SERVER_URL", paddock_testkit::ci_server::url())`).
//! The listener answers every request with an empty run list, so a reader finds no run and no green base, as for a fixture whose
//! commits no run knows. One listener per test process, on loopback; it never calls out.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::OnceLock;
use std::time::Duration;

/// The body of every answer: no run.
const BODY: &str = r#"{"workflow_runs":[],"total_count":0}"#;

/// The stand-in's base URL (`http://127.0.0.1:<port>`), started on first use.
pub fn url() -> &'static str {
    static URL: OnceLock<String> = OnceLock::new();
    URL.get_or_init(|| {
        let listener =
            TcpListener::bind("127.0.0.1:0").expect("bind a loopback port for the CI stand-in");
        let url = format!(
            "http://{}",
            listener.local_addr().expect("the stand-in's address")
        );
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || answer(stream));
            }
        });
        url
    })
}

/// Reads the request head, then answers the empty run list and closes.
fn answer(mut stream: std::net::TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let (mut seen, mut buf) = (Vec::new(), [0u8; 1024]);
    while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => seen.extend_from_slice(&buf[..n]),
        }
    }
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{BODY}",
        BODY.len()
    );
}
