//! The guard against servers that break on purpose (`paddock_testkit::net::broken_server`): each test is also a positive control,
//! because the healthy server in the same test shows that the check can tell a working store from a broken one.

use super::*;
use paddock_env::clock::{Clock, ManualClock};
use paddock_testkit::net::{Mode, broken_server};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The limits of a guard whose clock a test advances: the stall, the cooldown and the idle limit are read on that clock, so their
/// lengths are only names. The stall is also the real peek and write timeout of the sockets (10 s, never reached by a client that
/// sends at once); the connect limit is the sockets' own (real time), a hang bound only.
fn on_manual() -> Limits {
    Limits {
        stall: Duration::from_secs(10),
        cooldown: Duration::from_secs(1_000_000),
        connect: paddock_testkit::HANG_GUARD,
        // Far off: a test that moves the clock by whole stalls must not end the guard meanwhile.
        idle_exit: Duration::from_secs(100_000_000),
    }
}

/// The limits of a guard on the real clock where nothing may be cut: every limit is the hang bound, so no load makes one run out.
fn uncut() -> Limits {
    Limits {
        stall: paddock_testkit::HANG_GUARD,
        cooldown: paddock_testkit::HANG_GUARD,
        connect: paddock_testkit::HANG_GUARD,
        idle_exit: paddock_testkit::HANG_GUARD,
    }
}

/// A guard on the real clock in front of `upstream`: its port, its log lines and the thread that serves.
fn start(
    upstream: String,
    limits: Limits,
) -> (u16, Arc<Mutex<Vec<String>>>, std::thread::JoinHandle<()>) {
    start_on(upstream, limits, Arc::new(paddock_env::clock::SystemClock))
}

/// A guard on `clock`.
fn start_on(
    upstream: String,
    limits: Limits,
    clock: Arc<dyn Clock>,
) -> (u16, Arc<Mutex<Vec<String>>>, std::thread::JoinHandle<()>) {
    let guard = Guard::bind_with_clock(upstream, limits, clock).expect("a loopback port");
    let port = guard.port();
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let log: Log = Arc::new(move |l: &str| {
        if let Ok(mut v) = sink.lock() {
            v.push(l.to_string());
        }
    });
    (port, lines, std::thread::spawn(move || guard.serve(log)))
}

fn logged(lines: &Arc<Mutex<Vec<String>>>, what: &str) -> bool {
    lines
        .lock()
        .is_ok_and(|v| v.iter().any(|l| l.contains(what)))
}

/// What came back from one request.
struct Reply {
    body: Vec<u8>,
    /// The guard closed the connection (or reset it) rather than the wait giving up.
    closed: bool,
}

/// Sends `request` through the guard and reads until the connection ends, `want` bytes arrived or the hang detector passes.
fn ask(port: u16, request: &[u8], want: usize) -> Reply {
    ask_until(port, request, |body| body.len() >= want)
}

/// The healthy store's whole answer: its header and the body `hello`.
fn is_hello(body: &[u8]) -> bool {
    body.ends_with(b"hello")
}

/// Sends `request` through the guard and reads until the connection ends, `done` says the answer is complete or the shared hang
/// detector passes (never what a test measures, user decision 711): a test that waits for the whole answer does not depend on how
/// much of it arrives in a short window (ER-12).
fn ask_until(port: u16, request: &[u8], done: impl Fn(&[u8]) -> bool) -> Reply {
    let mut c = TcpStream::connect(("127.0.0.1", port)).expect("the guard listens");
    c.set_read_timeout(Some(paddock_testkit::HANG_GUARD))
        .expect("a read timeout");
    let _ = c.write_all(request);
    let mut body = Vec::new();
    let mut buf = [0u8; 256];
    let closed = loop {
        match c.read(&mut buf) {
            Ok(0) => break true,
            Ok(n) => {
                body.extend_from_slice(&buf[..n]);
                if done(&body) {
                    break false;
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                break false;
            }
            Err(_) => break true,
        }
    };
    Reply { body, closed }
}

/// Sends `request`, waits until `at_store` says the request reached the store, then moves `clock` forward by `step` until the guard
/// closes the connection (every look of the guard at a moved clock can cut; moving it again after a cut changes nothing).
fn ask_and_advance(
    port: u16,
    request: &[u8],
    clock: &ManualClock,
    step: Duration,
    at_store: impl Fn() -> bool,
) -> Reply {
    let mut c = TcpStream::connect(("127.0.0.1", port)).expect("the guard listens");
    c.write_all(request).expect("sends");
    paddock_testkit::wait::wait_until("the request is at the store", at_store);
    c.set_nonblocking(true).expect("non-blocking");
    let mut body = Vec::new();
    let mut buf = [0u8; 256];
    let mut closed = false;
    assert!(
        paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || {
            match c.read(&mut buf) {
                Ok(0) => {
                    closed = true;
                    true
                }
                Ok(n) => {
                    body.extend_from_slice(&buf[..n]);
                    false
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    clock.advance(step);
                    false
                }
                Err(_) => {
                    closed = true;
                    true
                }
            }
        }),
        "the guard closed the connection"
    );
    Reply { body, closed }
}

const REQUEST: &[u8] = b"GET /bucket/key HTTP/1.1\r\n\r\n";

fn end(port: u16, g: std::thread::JoinHandle<()>) {
    assert!(stop(port), "the stop request is delivered");
    g.join().expect("the guard ends");
}

#[test]
fn a_store_that_answers_is_forwarded_unchanged() {
    let store = broken_server(Mode::Answer(b"hello".to_vec()));
    let (port, _log, g) = start(store.addr().to_string(), uncut());
    let r = ask_until(port, REQUEST, is_hello);
    let text = String::from_utf8_lossy(&r.body).to_string();
    assert!(
        text.starts_with("HTTP/1.1 200 OK") && text.ends_with("hello"),
        "{text}"
    );
    end(port, g);
}

/// An answer that comes after the request is forwarded whole: the client waits for the end of the answer, the guard's stall is far off.
#[test]
fn a_store_that_answers_slowly_but_within_the_stall_is_forwarded_unchanged() {
    let store = broken_server(Mode::AnswerAfter {
        delay: Duration::from_millis(400),
        body: b"hello".to_vec(),
    });
    let (port, log, g) = start(store.addr().to_string(), uncut());
    let r = ask_until(port, REQUEST, is_hello);
    let text = String::from_utf8_lossy(&r.body).to_string();
    assert!(
        text.starts_with("HTTP/1.1 200 OK") && text.ends_with("hello"),
        "{text}"
    );
    assert!(!logged(&log, "did not answer"), "nothing was cut");
    end(port, g);
}

/// The user's case: a store that accepts and never answers. The request ends once a stall has passed on the guard's clock, and the next
/// one at once, while the breaker is open (the cooldown is far off on that clock).
#[test]
fn a_store_that_never_answers_is_cut_after_one_stall_and_then_refused_at_once() {
    let store = broken_server(Mode::BlackHole);
    let clock = Arc::new(ManualClock::at_unix(1_000));
    let (port, log, g) = start_on(store.addr().to_string(), on_manual(), clock.clone());
    let r = ask_and_advance(port, REQUEST, &clock, Duration::from_secs(11), || {
        store.requested() == 1
    });
    assert!(
        r.closed && r.body.is_empty(),
        "the request fails: closed={} body={:?}",
        r.closed,
        r.body
    );
    assert!(
        logged(&log, "did not answer within"),
        "{:?}",
        log.lock().map(|v| v.clone())
    );
    let before = store.accepted();
    let r = ask(port, b"GET /bucket/other HTTP/1.1\r\n\r\n", 1);
    // Refused without asking the store: the store's accept count below is the proof (the clock has not moved on since the cut).
    assert!(r.closed && r.body.is_empty(), "refused");
    assert_eq!(
        store.accepted(),
        before,
        "the store was not asked again during the cooldown"
    );
    end(port, g);
}

#[test]
fn after_the_cooldown_the_store_is_tried_again() {
    let store = broken_server(Mode::BlackHole);
    let clock = Arc::new(ManualClock::at_unix(1_000));
    let limits = on_manual();
    let (port, _log, g) = start_on(store.addr().to_string(), limits, clock.clone());
    let r = ask_and_advance(port, REQUEST, &clock, Duration::from_secs(11), || {
        store.requested() == 1
    });
    assert!(r.closed, "the first request was cut");
    assert_eq!(store.accepted(), 1);
    // The cooldown runs out on the guard's clock, nothing else: the next connection reaches the store, and is cut after a stall again.
    clock.advance(limits.cooldown + Duration::from_secs(1));
    let r = ask_and_advance(port, REQUEST, &clock, Duration::from_secs(11), || {
        store.requested() == 2
    });
    assert_eq!(store.accepted(), 2, "the store got a new connection");
    assert!(r.closed, "and it was cut after a stall again");
    end(port, g);
}

/// A store that drips one byte at a time keeps the stream alive: every byte resets the stall, so nothing is cut although the total
/// time is past it. The guard's clock moves 2 s after each chunk the client receives (the stall is 10 s, the answer is 9 or more
/// chunks, 18 s or more in all); a guard that recorded only the first byte would cut the answer after the fifth. The step leaves a
/// starved test thread room to lag four chunks behind the guard.
#[test]
fn a_slow_store_that_keeps_sending_is_not_cut() {
    let store = broken_server(Mode::Drip {
        gap: Duration::from_millis(100),
        bytes: 8,
    });
    let clock = Arc::new(ManualClock::at_unix(1_000));
    let (port, log, g) = start_on(store.addr().to_string(), on_manual(), clock.clone());
    let header = "HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\n".len();
    let mut c = TcpStream::connect(("127.0.0.1", port)).expect("the guard listens");
    c.set_read_timeout(Some(paddock_testkit::HANG_GUARD))
        .expect("a read timeout");
    c.write_all(REQUEST).expect("sends");
    let mut body = Vec::new();
    let mut buf = [0u8; 256];
    while body.len() < header + 8 {
        match c.read(&mut buf) {
            Ok(n) if n > 0 => {
                body.extend_from_slice(&buf[..n]);
                clock.advance(Duration::from_secs(2));
            }
            other => panic!("cut after {} bytes: {other:?}", body.len()),
        }
    }
    assert_eq!(body.len(), header + 8, "every byte came through");
    assert!(!logged(&log, "did not answer"), "nothing was cut");
    assert!(!logged(&log, "was quiet"), "nothing was closed as quiet");
    end(port, g);
}

/// A cut in the middle of an answer reaches the client as the store's own failure; the guard does not hide it or trip.
#[test]
fn a_cut_in_the_middle_of_an_answer_reaches_the_client() {
    let store = broken_server(Mode::CutMidResponse { sent: 4 });
    let (port, log, g) = start(store.addr().to_string(), uncut());
    let r = ask(port, REQUEST, 10_000);
    assert!(r.closed, "the connection ends");
    assert!(
        r.body.len() < "HTTP/1.1 200 OK\r\nContent-Length: 1004\r\n\r\n".len() + 1004,
        "the answer is short"
    );
    assert!(
        !logged(&log, "did not answer"),
        "an answer that started is not a hang"
    );
    end(port, g);
}

#[test]
fn a_store_that_does_not_accept_a_connection_opens_the_breaker() {
    let store = broken_server(Mode::Refuse);
    // clock: expires — a store that does not accept; on macOS the connect ends only by this limit (a bound socket that does not listen is never refused there)
    let limits = Limits {
        connect: Duration::from_millis(500),
        ..uncut()
    };
    let (port, log, g) = start(store.addr().to_string(), limits);
    let r = ask(port, REQUEST, 1);
    assert!(r.closed && r.body.is_empty());
    assert!(
        logged(&log, "did not accept a connection"),
        "{:?}",
        log.lock().map(|v| v.clone())
    );
    end(port, g);
}

/// A quiet keep-alive connection is closed after a stall, but the store is fine: no breaker, the next request is forwarded.
#[test]
fn a_quiet_connection_is_closed_without_opening_the_breaker() {
    let store = broken_server(Mode::Answer(b"hello".to_vec()));
    let clock = Arc::new(ManualClock::at_unix(1_000));
    let (port, log, g) = start_on(store.addr().to_string(), on_manual(), clock.clone());
    let mut c = TcpStream::connect(("127.0.0.1", port)).expect("connects");
    c.set_read_timeout(Some(paddock_testkit::HANG_GUARD))
        .expect("a read timeout");
    c.write_all(REQUEST).expect("sends");
    let mut b = [0u8; 256];
    // The store writes the header and the body separately, so they may arrive in two reads: read until the body is complete.
    let mut got = Vec::new();
    while !got.ends_with(b"hello") {
        let n = c.read(&mut b).expect("answered");
        assert!(
            n > 0,
            "the connection ended before the answer was complete: {:?}",
            String::from_utf8_lossy(&got)
        );
        got.extend_from_slice(&b[..n]);
    }
    // The answer is whole: from here the connection is quiet, and a stall passing on the guard's clock closes it.
    c.set_nonblocking(true).expect("non-blocking");
    assert!(
        paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || match c.read(&mut b) {
            Ok(0) => true,
            Ok(_) => false,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                clock.advance(Duration::from_secs(11));
                false
            }
            Err(_) => true,
        }),
        "closed after the stall"
    );
    assert!(
        logged(&log, "was quiet"),
        "{:?}",
        log.lock().map(|v| v.clone())
    );
    let r = ask_until(port, REQUEST, is_hello);
    assert!(
        String::from_utf8_lossy(&r.body).ends_with("hello"),
        "the breaker stayed closed"
    );
    end(port, g);
}

#[test]
fn the_stop_request_and_the_idle_limit_end_the_guard() {
    let (port, _log, g) = start("127.0.0.1:9".to_string(), uncut());
    assert!(stop(port));
    g.join().expect("ends on the stop request");
    let clock = Arc::new(ManualClock::at_unix(1_000));
    let limits = Limits {
        idle_exit: Duration::from_secs(60),
        ..on_manual()
    };
    let (_, log, g) = start_on("127.0.0.1:9".to_string(), limits, clock.clone());
    // No connection: the idle limit runs out on the guard's clock.
    assert!(
        paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || {
            clock.advance(limits.idle_exit + Duration::from_secs(1));
            logged(&log, "the guard ends")
        }),
        "the guard ended when idle"
    );
    g.join().expect("ends when idle");
}

#[test]
fn a_stop_request_with_no_guard_is_not_delivered_and_not_an_error() {
    let closed = broken_server(Mode::Refuse);
    assert!(!stop(closed.port()));
}

#[test]
fn a_connection_that_never_speaks_is_dropped_and_the_errors_say_what_failed() {
    // clock: expires — a client that never speaks: the guard's socket read limit (300 ms, real time) is the whole subject
    let limits = Limits {
        stall: Duration::from_millis(300),
        ..uncut()
    };
    let (port, _log, g) = start("127.0.0.1:9".to_string(), limits);
    let mut c = TcpStream::connect(("127.0.0.1", port)).expect("connects");
    // A hang detector: the guard closes the connection (a read of 0 bytes); a read that times out instead is a failure.
    c.set_read_timeout(Some(paddock_testkit::HANG_GUARD))
        .expect("a read timeout");
    let mut b = [0u8; 8];
    assert!(
        matches!(c.read(&mut b), Ok(0)),
        "the guard drops a connection that sends nothing"
    );
    end(port, g);
    // The Display of the typed errors says what to do.
    let e = StallGuardError::Bind(std::io::Error::other("busy"));
    assert!(e.to_string().contains("cannot listen") && e.to_string().contains("busy"));
    let e = StallGuardError::Listener(std::io::Error::other("odd"));
    assert!(e.to_string().contains("listener"));
}
