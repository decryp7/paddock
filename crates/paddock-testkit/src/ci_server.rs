//! [`url`]: a stand-in for the CI server (Gitea), for a test of code that reads CI runs (ER-14: a test never reaches a real service).
//!
//! Code that defaults to the real server refuses to under a test run (`paddock-dev`'s `ci_server`), so a test sets
//! `GITHUB_SERVER_URL` to this URL (`TestCommand::env("GITHUB_SERVER_URL", paddock_testkit::ci_server::url())`).
//! The listener answers every request with an empty run list, so a reader finds no run and no green base, as for a fixture whose
//! commits no run knows. One listener per test process, on loopback; it never calls out.
//!
//! [`serve`] is the same for a test that needs particular answers (a repository's variables, a refused token): a listener of its own
//! that answers fixed bodies per path, wants one token and records the requests it saw.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex, OnceLock};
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

/// A stand-in server of its own ([`serve`]): fixed answers per path, one accepted token, the requests it saw.
pub struct Fake {
    url: String,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Fake {
    /// The base URL (`http://127.0.0.1:<port>`).
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Every request line seen so far (`GET /path?query`), oldest first. Never a header: the token is not recorded.
    pub fn requests(&self) -> Vec<String> {
        self.seen.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

/// Starts a listener that answers `200` with the body of the route whose path (the request's, without its query) equals the
/// route's, `404` for another path and `401` for a request that does not carry `Authorization: token <token>`. It lives until the
/// test process ends.
pub fn serve(token: &str, routes: &[(&str, &str)]) -> Fake {
    let listener =
        TcpListener::bind("127.0.0.1:0").expect("bind a loopback port for the fake server");
    let url = format!(
        "http://{}",
        listener.local_addr().expect("the fake server's address")
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let routes: Vec<(String, String)> = routes
        .iter()
        .map(|(p, b)| (p.to_string(), b.to_string()))
        .collect();
    let (want, log) = (format!("authorization: token {token}"), Arc::clone(&seen));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (routes, want, log) = (routes.clone(), want.clone(), Arc::clone(&log));
            std::thread::spawn(move || answer_route(stream, &routes, &want, &log));
        }
    });
    Fake { url, seen }
}

fn answer_route(
    mut stream: std::net::TcpStream,
    routes: &[(String, String)],
    want: &str,
    log: &Mutex<Vec<String>>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let (mut seen, mut buf) = (Vec::new(), [0u8; 1024]);
    while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => seen.extend_from_slice(&buf[..n]),
        }
    }
    let head = String::from_utf8_lossy(&seen).into_owned();
    let line = head.lines().next().unwrap_or("").to_string();
    let target = line.split(' ').nth(1).unwrap_or("");
    let path = target.split('?').next().unwrap_or("");
    if let Ok(mut l) = log.lock() {
        l.push(line.clone());
    }
    let authorised = head.lines().any(|h| h.eq_ignore_ascii_case(want));
    let (status, body) = if !authorised {
        (
            "401 Unauthorized",
            r#"{"message":"token is not valid"}"#.to_string(),
        )
    } else if let Some((_, b)) = routes.iter().find(|(p, _)| p == path) {
        ("200 OK", b.clone())
    } else {
        ("404 Not Found", r#"{"message":"not found"}"#.to_string())
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}
