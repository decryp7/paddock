//! The questions of the trial. Each test is a process of its own, with endpoints of its own under a random name.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test may stop at the first surprise"
)]

mod calls;
mod handover;

use paddock_ipc::endpoint::{Stream, pair};
use paddock_ipc::{Caller, Token};
use paddock_rpc::first::{Way, hear, say};
use tokio::runtime::{Builder, Runtime};

/// A runtime of its own for one end, as two programs have two.
fn runtime() -> Runtime {
    Builder::new_multi_thread()
        .worker_threads(2)
        .enable_io()
        .build()
        .unwrap()
}

/// Both ends of a connection after the first message: the accepted one with its caller, and the opened one.
fn greeted(way: Way) -> ((Stream, Caller), Stream) {
    let (mut accepted, mut opened) = pair().unwrap();
    let token = Token::random().unwrap();
    std::thread::scope(|s| {
        let child = s.spawn(|| say(&mut opened, &token, way).unwrap());
        let (heard, caller) = hear(&mut accepted, &token).unwrap();
        child.join().unwrap();
        assert_eq!(heard, way);
        ((accepted, caller), opened)
    })
}
