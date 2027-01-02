//! T4: is the last large answer of a worker whole when the app reads slowly?

use crate::{Child, runtime};
use paddock_ipc::Token;
use paddock_ipc::endpoint::Listener;
use paddock_rpc::first::hear;
use paddock_rpc::handover::{Both, Conn, End, to_async};
use paddock_rpc::rpc::{Calls, Echo, Windows};
use paddock_testkit::HANG_GUARD;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::Sleep;
use tonic::Status;

/// More than every buffer on the way holds.
const ANSWER: u64 = 2 << 20;
const WIDE: Windows = Windows {
    stream: 8 << 20,
    connection: 8 << 20,
};

/// A reader that takes 4 KiB and then pauses, so that the writer is done long before it.
struct Slow {
    io: Box<dyn Both>,
    pause: Pin<Box<Sleep>>,
}

impl AsyncRead for Slow {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        ready!(self.pause.as_mut().poll(cx));
        let mut part = [0; 4096];
        let room = buf.remaining().min(part.len());
        let mut part = ReadBuf::new(&mut part[..room]);
        ready!(Pin::new(&mut self.io).poll_read(cx, &mut part))?;
        buf.put_slice(part.filled());
        self.pause = Box::pin(tokio::time::sleep(Duration::from_millis(2)));
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Slow {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

/// One large answer of a child that ends as `mode` says: the answer, and the child's exit code after the app has closed.
fn last_answer(mode: &str) -> (Result<Echo, Status>, Option<i32>) {
    let mut listener = Listener::bind().unwrap();
    let token = Token::random().unwrap();
    let mut child = Child::start(&[mode]);
    child.tell(&format!("{} {}", listener.name(), token.to_hex()));
    let (mut stream, who) = listener.accept(HANG_GUARD).unwrap();
    assert_eq!(who, child.program.id());
    hear(&mut stream, &token).unwrap();
    let rt = runtime();
    let answer = rt.block_on(async {
        let slow = Slow {
            io: to_async(stream, End::Accepted).unwrap(),
            pause: Box::pin(tokio::time::sleep(Duration::ZERO)),
        };
        // The whole answer may be on its way at once: nothing but the pipe or the socket holds the worker back.
        let mut calls = Calls::with(Conn::new(Box::new(slow), None).0, WIDE)
            .await
            .unwrap();
        calls.large(ANSWER).await
    });
    // Ends the app's side of the connection for good.
    drop(rt);
    (answer, child.rest().1)
}

fn whole(answer: &Echo) -> bool {
    answer.number == ANSWER
        && answer.body.len() as u64 == ANSWER
        && answer.body.iter().all(|b| *b == 7)
}

/// A worker that ends only when the app closes: the answer is whole, and the worker ends by itself after it.
#[test]
fn a_worker_that_ends_with_the_app_loses_nothing() {
    let (answer, code) = last_answer("ends-with-app");
    assert!(whole(&answer.unwrap()));
    assert_eq!(code, Some(0));
}

/// The planted fault: a worker that ends as soon as its answer is written. Windows throws away what the reader has not taken, and that
/// must be an error for the app, never an empty or a shorter answer. A Unix socket keeps the bytes.
#[test]
fn a_worker_that_ends_at_once_is_an_error_or_whole_never_a_short_answer() {
    let (answer, _) = last_answer("ends-at-once");
    match answer {
        Ok(answer) => {
            assert!(
                whole(&answer),
                "a short answer came as a success: {} bytes",
                answer.body.len()
            );
            assert!(
                !cfg!(windows),
                "nothing was lost: this test can't see the fault it plants"
            );
        }
        Err(e) => {
            println!("the app was told: {e:?}");
            assert!(cfg!(windows), "a socket should have kept the bytes: {e:?}");
        }
    }
}
