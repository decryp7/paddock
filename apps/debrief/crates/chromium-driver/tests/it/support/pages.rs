//! A small web server on the loopback address, for tests that open pages in a real browser.
//!
//! Each connection has a thread of its own. A browser opens connections in advance and sends nothing on them, or something much
//! later; such a one holds up nobody else, and an answer may wait for another request.
//!
//! The app's tests take this file in by its path, so that the server is in no build for users.

use std::io::{BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;

/// The longest request head that is read.
const MAX_HEAD: u64 = 64 * 1024;

/// Answers every request, one per connection, with the page that `page` gives for its path. Returns the port. Its threads end with
/// the test process.
pub fn serve(page: impl Fn(&str) -> String + Send + Sync + 'static) -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a loopback port");
    let port = listener.local_addr().expect("its address").port();
    let page = Arc::new(page);
    std::thread::spawn(move || {
        for connection in listener.incoming().flatten() {
            let page = page.clone();
            std::thread::spawn(move || answer(connection, &*page));
        }
    });
    port
}

fn answer(mut connection: TcpStream, page: &dyn Fn(&str) -> String) {
    let Some(path) = path_asked(&connection) else {
        return;
    };
    let body = page(&path);
    // Whoever asked may be gone by now: a browser gives up what it no longer needs.
    let _ = write!(
        connection,
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// The path of the request; `None` when the connection ended before the request was whole.
fn path_asked(connection: &TcpStream) -> Option<String> {
    let mut head = Vec::new();
    for byte in BufReader::new(connection.take(MAX_HEAD)).bytes() {
        head.push(byte.ok()?);
        if head.ends_with(b"\r\n\r\n") {
            return String::from_utf8_lossy(&head).split_whitespace().nth(1).map(str::to_string);
        }
    }
    None
}

/// Asks the server at `port` for `path` without a browser: the whole answer.
pub fn ask(port: u16, path: &str) -> std::io::Result<String> {
    let mut connection = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    write!(connection, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")?;
    let mut whole = String::new();
    connection.read_to_string(&mut whole)?;
    Ok(whole)
}
