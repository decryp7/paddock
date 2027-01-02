//! T4: is the last large answer of a worker whole when the app reads slowly?

use crate::{Child, runtime};
use paddock_ipc::Token;
use paddock_ipc::endpoint::Listener;
use paddock_rpc::first::hear;
use paddock_rpc::handover::{Both, Conn, End, to_async};
use paddock_rpc::rpc::{Calls, Echo, Windows};
use paddock_testkit::{HANG_GUARD, wait_until};
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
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
    /// How many bytes it has taken.
    taken: Arc<AtomicU64>,
    /// Done once, when that many bytes are here.
    then: Option<(u64, Box<dyn FnOnce() + Send>)>,
}

/// Nothing at all came for this long: the other end is not heard any more.
const SILENCE: Duration = Duration::from_secs(60);

/// What `of` gives. The test ends by itself when nothing comes.
async fn heard<T>(what: &str, of: impl Future<Output = T>) -> T {
    // clock: expires — a side that has gone says nothing, for ever
    let Ok(it) = tokio::time::timeout(SILENCE, of).await else {
        panic!("{what}: nothing came for {SILENCE:?}");
    };
    it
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
        let more = part.filled().len() as u64;
        let taken = self.taken.fetch_add(more, Ordering::SeqCst) + more;
        if let Some((_, act)) = self.then.take_if(|(at, _)| *at <= taken) {
            act();
        }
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

/// One large answer of a child that ends as `mode` says: the answer, and the child's exit code after the app has closed. With `dies_at` the
/// child is ended by force when that many bytes are here.
/// On Windows it also asks that no pipe stays. Threads are not asked: that would need a list of them from the system.
fn last_answer(mode: &str, dies_at: Option<u64>) -> (Result<Echo, Status>, Option<i32>) {
    let mut listener = Listener::bind().unwrap();
    let token = Token::random().unwrap();
    let mut child = Child::start(&[mode]);
    child.tell(&format!("{} {}", listener.name(), token.to_hex()));
    let (mut stream, who) = listener.accept(HANG_GUARD).unwrap();
    assert_eq!(who, child.program.id());
    hear(&mut stream, &token).unwrap();
    let rt = runtime();
    let child = Arc::new(Mutex::new(child));
    let taken = Arc::new(AtomicU64::new(0));
    let answer = rt.block_on(async {
        let slow = Slow {
            io: to_async(stream, End::Accepted).unwrap(),
            pause: Box::pin(tokio::time::sleep(Duration::ZERO)),
            taken: taken.clone(),
            then: dies_at.map(|at| {
                let child = child.clone();
                let act: Box<dyn FnOnce() + Send> =
                    Box::new(move || drop(child.lock().unwrap().program.kill()));
                (at, act)
            }),
        };
        // The whole answer may be on its way at once: nothing but the pipe or the socket holds the worker back.
        let mut calls = Calls::with(Conn::new(Box::new(slow), None).0, WIDE)
            .await
            .unwrap();
        let mut answer = std::pin::pin!(calls.large(ANSWER));
        loop {
            let before = taken.load(Ordering::SeqCst);
            // clock: expires — only when not one byte has come in all that time
            match tokio::time::timeout(SILENCE, &mut answer).await {
                Ok(answer) => break answer,
                Err(_) if taken.load(Ordering::SeqCst) > before => {}
                Err(_) => {
                    panic!("no answer, and nothing came for {SILENCE:?} after {before} bytes")
                }
            }
        }
    });
    println!("{} bytes came", taken.load(Ordering::SeqCst));
    // Ends the app's side of the connection for good.
    drop(rt);
    let child = Arc::into_inner(child).expect("the reader is gone with its runtime");
    let code = child.into_inner().unwrap().rest().1;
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
    let (answer, code) = last_answer("ends-with-app", None);
    assert!(whole(&answer.unwrap()));
    assert_eq!(code, Some(0));
}

/// A worker that ends in good order as soon as tonic has its answer: the server waits until the app has it, so nothing is lost.
#[test]
fn a_worker_that_ends_in_good_order_at_once_loses_nothing() {
    let (answer, code) = last_answer("ends-at-once", None);
    assert!(whole(&answer.unwrap()));
    assert_eq!(code, Some(0));
}

/// A worker that is ended by force while its answer is under way: that is an error for the app, never an empty or a shorter answer.
#[test]
fn a_worker_that_dies_in_its_answer_is_an_error_never_a_short_answer() {
    let (answer, code) = last_answer("ends-with-app", Some(ANSWER / 8));
    assert_ne!(code, Some(0), "it was to be ended by force");
    let end = answer
        .map(|a| a.body.len())
        .expect_err("the worker was ended in the middle of it");
    println!("the app was told: {end:?}");
}

/// A worker of its own that serves the app until it is ended.
fn worker() -> (Conn, Child, Listener) {
    let mut listener = Listener::bind().unwrap();
    let token = Token::random().unwrap();
    let mut child = Child::start(&["ends-with-app"]);
    child.tell(&format!("{} {}", listener.name(), token.to_hex()));
    let (mut stream, _) = listener.accept(HANG_GUARD).unwrap();
    hear(&mut stream, &token).unwrap();
    let conn = Conn::new(to_async(stream, End::Accepted).unwrap(), None).0;
    (conn, child, listener)
}

/// The worker dies while a stream is being read: the stream ends with an error, every later call too, nothing connects again, and no task
/// of the app stays.
#[test]
fn a_break_ends_the_stream_and_every_later_call_and_leaves_no_task() {
    let app = runtime();
    let _in = app.enter();
    let (conn, mut child, _listener) = worker();
    let mut calls = app.block_on(Calls::on(conn)).unwrap();
    let mut stream = app
        .block_on(heard("the stream", calls.drip(u64::MAX, 1024)))
        .unwrap();
    let first = app.block_on(heard("the first item", stream.next()));
    assert_eq!(first.unwrap().unwrap().number, 1);
    drop(child.program.kill());
    let end = app.block_on(async {
        loop {
            match heard("the end of the stream", stream.next()).await {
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
        let later = heard("a later call", calls.echo(Echo::default()));
        println!("a later call: {:?}", app.block_on(later).unwrap_err());
    }
    drop((stream, calls));
    wait_until("no task of the app is left", || {
        app.metrics().num_alive_tasks() == 0
    });
}

/// The planted fault: a connector that has another connection ready. The later call goes through, and nobody notices the break.
#[test]
fn a_connector_that_connects_again_would_hide_the_break() {
    let app = runtime();
    let _in = app.enter();
    let (conn, mut one, _first) = worker();
    let (spare, _two, _second) = worker();
    let mut calls = app
        .block_on(Calls::that_connect_again(conn, spare))
        .unwrap();
    app.block_on(heard("a call", calls.echo(Echo::default())))
        .unwrap();
    drop(one.program.kill());
    // The call that meets the break may fail; one of the next goes through.
    let again = app.block_on(async {
        for _ in 0..3 {
            if heard("a later call", calls.echo(Echo::default()))
                .await
                .is_ok()
            {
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
