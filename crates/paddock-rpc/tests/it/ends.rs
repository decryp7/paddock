//! T4: is the last large answer of a worker whole when the app reads slowly?

use crate::{Child, runtime};
use paddock_ipc::Token;
use paddock_ipc::endpoint::Listener;
use paddock_rpc::first::{Way, hear};
use paddock_rpc::handover::{Both, Conn, End, to_async};
use paddock_rpc::rpc::{Calls, Echo, Trial, Windows, serve};
use paddock_testkit::{HANG_GUARD, wait_until};
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::Sleep;
use tokio_stream::StreamExt;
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

/// Whether the system still knows a pipe of this name. "No such file" is the only no; any other answer that isn't "there" stops the test.
#[cfg(windows)]
fn pipe_is_there(name: &str) -> bool {
    const NO_SUCH_FILE: i32 = 2;
    const ALL_TAKEN: i32 = 231;
    let open = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(name);
    match open.map_err(|e| (e.raw_os_error(), e)) {
        Ok(_) | Err((Some(ALL_TAKEN), _)) => true,
        Err((Some(NO_SUCH_FILE), _)) => false,
        Err((_, e)) => panic!("whether {name} is there is not known: {e}"),
    }
}

/// The control for the question about the pipe: with one end kept open it is still there, and it goes with that end.
#[cfg(windows)]
#[test]
fn a_pipe_with_one_end_open_would_be_seen() {
    use paddock_ipc::endpoint::Stream;
    let mut listener = Listener::bind().unwrap();
    let name = listener.name().to_owned();
    let opened = Stream::connect(&name, HANG_GUARD).unwrap();
    let (accepted, _) = listener.accept(HANG_GUARD).unwrap();
    drop((listener, opened));
    assert!(pipe_is_there(&name));
    drop(accepted);
    wait_until("the pipe is gone", || !pipe_is_there(&name));
}

/// One large answer of a child that ends as `mode` says: the answer, and the child's exit code after the app has closed.
/// On Windows it also asks that no pipe stays. Threads are not asked: that would need a list of them from the system.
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
    let code = child.rest().1;
    #[cfg(windows)]
    {
        let name = listener.name().to_owned();
        drop(listener);
        wait_until("the worker's pipe is gone", || !pipe_is_there(&name));
    }
    (answer, code)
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

/// One connection in this process: the app calls, the other end serves. Gives the calls, and what ends the connection.
fn here(
    rt: &tokio::runtime::Runtime,
    serving: &tokio::runtime::Runtime,
) -> (Conn, tokio::task::JoinHandle<()>) {
    let ((accepted, _), opened) = crate::greeted(Way::AppCalls);
    let _in = serving.enter();
    let server = Conn::new(to_async(opened, End::Opened).unwrap(), None);
    let served = serving.spawn(async move {
        // Aborted by the test: then the connection breaks as if the program had died.
        drop(serve(server, Trial::default(), 16, std::future::pending()).await);
    });
    let _in = rt.enter();
    (
        Conn::new(to_async(accepted, End::Accepted).unwrap(), None).0,
        served,
    )
}

/// The other end goes while a stream is being read: the stream ends with an error, every later call too, nothing connects again, and no task
/// of the app stays.
#[test]
fn a_break_ends_the_stream_and_every_later_call_and_leaves_no_task() {
    let (app, other) = (runtime(), runtime());
    let (conn, _served) = here(&app, &other);
    let mut calls = app.block_on(Calls::on(conn)).unwrap();
    let mut stream = app.block_on(calls.drip(u64::MAX, 1024)).unwrap();
    assert_eq!(app.block_on(stream.next()).unwrap().unwrap().number, 1);
    // Takes the server and its connection with it.
    other.shutdown_timeout(HANG_GUARD);
    let end = app.block_on(async {
        loop {
            match stream.next().await {
                Some(Ok(_)) => {}
                end => break end,
            }
        }
    });
    assert!(
        matches!(end, Some(Err(_))),
        "the break looked like a normal end: {end:?}"
    );
    for _ in 0..3 {
        let end = app.block_on(calls.echo(Echo::default())).unwrap_err();
        println!("a later call: {end:?}");
    }
    drop((stream, calls));
    wait_until("no task of the app is left", || {
        app.metrics().num_alive_tasks() == 0
    });
}

/// The planted fault: a connector that has another connection ready. The later call goes through, and nobody notices the break.
#[test]
fn a_connector_that_connects_again_would_hide_the_break() {
    let (app, other, third) = (runtime(), runtime(), runtime());
    let (conn, _one) = here(&app, &other);
    let (spare, _two) = here(&app, &third);
    let mut calls = app
        .block_on(Calls::that_connect_again(conn, spare))
        .unwrap();
    app.block_on(calls.echo(Echo::default())).unwrap();
    other.shutdown_timeout(HANG_GUARD);
    // The call that meets the break may fail; one of the next goes through.
    let again = app.block_on(async {
        for _ in 0..3 {
            if calls.echo(Echo::default()).await.is_ok() {
                return true;
            }
        }
        false
    });
    assert!(again);
}

/// The planted fault for the count of tasks: one that waits for ever is seen.
#[test]
fn a_task_that_stays_would_be_counted() {
    let app = runtime();
    drop(app.spawn(std::future::pending::<()>()));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(app.metrics().num_alive_tasks(), 1);
}
