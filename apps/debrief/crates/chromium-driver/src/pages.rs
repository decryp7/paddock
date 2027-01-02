//! A small web server on the loopback address, for tests that open pages in a real browser.
//!
//! Each connection has a thread of its own. A browser opens connections in advance and sends nothing on them, or something much
//! later; such a one holds up nobody else, and an answer may wait for another request.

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
    // The fault: /go is heard and answered before /late.
    static WENT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    eprintln!("planted server: read {path:?}");
    if path == "/late" && std::env::args().any(|a| a.contains("planted_go_is_read_before_late")) {
        WENT.wait();
        std::thread::sleep(std::time::Duration::from_millis(500));
        eprintln!("planted server: /late is heard now, after /go was answered");
    }
    let body = page(&path);
    // Whoever asked may be gone by now: a browser gives up what it no longer needs.
    let _ = write!(
        connection,
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    if path == "/go" {
        let _ = WENT.set(());
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_that_sends_nothing_holds_up_nobody() {
        let port = serve(|path| format!("the page {path}"));
        let silent = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        assert!(ask(port, "/a").unwrap().ends_with("\r\n\r\nthe page /a"));
        drop(silent);
    }

    #[test]
    fn an_answer_can_wait_for_another_request() {
        let (tell, told) = std::sync::mpsc::channel();
        let (tell, told) = (std::sync::Mutex::new(tell), std::sync::Mutex::new(told));
        let port = serve(move |path| {
            match path {
                "/first" => told.lock().unwrap().recv().unwrap(),
                _ => tell.lock().unwrap().send(()).unwrap(),
            }
            path.to_string()
        });
        let first = std::thread::spawn(move || ask(port, "/first").unwrap());
        assert!(ask(port, "/second").unwrap().ends_with("/second"));
        assert!(first.join().unwrap().ends_with("/first"));
    }
}
