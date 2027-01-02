//! The web server of the browser tests, asked without a browser.

use crate::pages::{ask, serve};
use std::net::{Ipv4Addr, TcpStream};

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
