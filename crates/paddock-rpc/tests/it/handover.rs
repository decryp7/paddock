//! T0: our first message, then the same pipe or socket in tokio.

use super::{greeted, runtime};
use paddock_ipc::Token;
use paddock_ipc::endpoint::{Stream, pair};
use paddock_rpc::first::{FirstError, LENGTH, Refusal, Way, answer, hear, message};
use paddock_rpc::handover::{Both, End, to_async};
use std::io::{ErrorKind, Read, Write};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const BYTES: usize = 32 << 20;

/// The byte at `at` of what an end with this `seed` writes. No stretch of it repeats within a megabyte.
fn byte(seed: usize, at: usize) -> u8 {
    (seed + at + (at >> 8) * 3 + (at >> 16) * 7) as u8
}

/// Writes its own bytes and reads the other end's, both at the same time.
async fn both_ways(io: Box<dyn Both>, mine: usize, theirs: usize) {
    let (mut read, mut write) = tokio::io::split(io);
    let writing = async {
        let mut at = 0;
        while at < BYTES {
            let part: Vec<u8> = (at..BYTES.min(at + 70_001))
                .map(|i| byte(mine, i))
                .collect();
            write.write_all(&part).await.unwrap();
            at += part.len();
        }
    };
    let reading = async {
        let mut part = vec![0; 50_021];
        let mut at = 0;
        while at < BYTES {
            let n = read.read(&mut part).await.unwrap();
            assert!(n > 0, "the end came after {at} bytes");
            for (i, b) in part[..n].iter().enumerate() {
                assert_eq!(*b, byte(theirs, at + i), "at {}", at + i);
            }
            at += n;
        }
        assert_eq!(at, BYTES);
    };
    tokio::join!(writing, reading);
}

#[test]
fn bytes_go_both_ways_after_our_first_message() {
    let ((accepted, _), opened) = greeted(Way::AppCalls);
    std::thread::scope(|s| {
        s.spawn(|| {
            runtime()
                .block_on(async { both_ways(to_async(opened, End::Opened).unwrap(), 1, 2).await })
        });
        runtime()
            .block_on(async { both_ways(to_async(accepted, End::Accepted).unwrap(), 2, 1).await });
    });
}

/// HTTP/2 may stand in the same read as our first message. Our reader takes exactly its own bytes.
#[test]
fn what_arrives_right_behind_the_first_message_is_not_lost() {
    let (mut accepted, mut opened) = pair().unwrap();
    let token = Token::random().unwrap();
    let behind = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
    opened
        .write_all(&[&message(&token, Way::AppCalls, [0; 16])[..], behind].concat())
        .unwrap();
    hear(&mut accepted, &token).unwrap();
    answer(&mut opened).unwrap();
    let mut got = vec![0; behind.len()];
    runtime().block_on(async {
        to_async(accepted, End::Accepted)
            .unwrap()
            .read_exact(&mut got)
            .await
            .unwrap()
    });
    assert_eq!(got, behind);
}

/// The planted fault for the test above: a reader that takes what it gets and keeps only its own part.
#[test]
fn a_reader_that_takes_too_much_would_be_seen() {
    let (mut accepted, mut opened) = pair().unwrap();
    let token = Token::random().unwrap();
    opened
        .write_all(&[&message(&token, Way::AppCalls, [0; 16])[..], b"HTTP"].concat())
        .unwrap();
    let mut greedy = [0; 4096];
    assert_eq!(accepted.read(&mut greedy).unwrap(), LENGTH + 4);
    drop(opened);
    let mut rest = Vec::new();
    runtime().block_on(async {
        to_async(accepted, End::Accepted)
            .unwrap()
            .read_to_end(&mut rest)
            .await
            .unwrap()
    });
    assert_eq!(rest, b"", "its four bytes are gone");
}

fn refused(first: &[u8]) -> (FirstError, FirstError) {
    let (mut accepted, mut opened) = pair().unwrap();
    opened.write_all(first).unwrap();
    let ours = hear(&mut accepted, &Token::random().unwrap()).expect_err("refused");
    // The other end has more in the pipe that nobody reads, and we are gone. It still learns why.
    drop(accepted);
    (ours, answer(&mut opened).expect_err("refused"))
}

#[test]
fn a_stranger_is_refused_and_both_ends_know_why() {
    let good = message(&Token::random().unwrap(), Way::ChildCalls, [0; 16]);
    let with = |at: usize, to: u8| {
        let mut m = good.to_vec();
        m[at] = to;
        m.extend([0; 1000]);
        m
    };
    for (first, why) in [
        (
            b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n and some bytes more".to_vec(),
            Refusal::NotOurs,
        ),
        (with(4, 2), Refusal::Version),
        (with(6, 9), Refusal::Way),
        (with(6, 1), Refusal::Token),
    ] {
        let (ours, theirs) = refused(&first);
        assert!(
            matches!(ours, FirstError::Refused(w) if w == why),
            "{why:?}: here {ours:?}"
        );
        assert!(
            matches!(theirs, FirstError::Refused(w) if w == why),
            "{why:?}: there {theirs:?}"
        );
    }
}

#[test]
fn a_first_message_that_is_cut_short_is_an_error() {
    let (mut accepted, mut opened) = pair().unwrap();
    opened
        .write_all(&message(&Token::random().unwrap(), Way::AppCalls, [0; 16])[..LENGTH - 1])
        .unwrap();
    drop(opened);
    let e = hear(&mut accepted, &Token::random().unwrap()).expect_err("cut");
    assert!(
        matches!(&e, FirstError::Io(e) if e.kind() == ErrorKind::UnexpectedEof),
        "{e:?}"
    );
}

/// Hands a stream over while `keep` of it still lives.
fn with_a_leftover<T>(keep: impl FnOnce(&Stream) -> T) -> Option<ErrorKind> {
    let ((accepted, _), _opened) = greeted(Way::AppCalls);
    let _kept = keep(&accepted);
    let _in = runtime();
    let _in = _in.enter();
    to_async(accepted, End::Accepted).err().map(|e| e.kind())
}

#[test]
fn a_stream_with_a_living_copy_is_not_handed_over() {
    assert_eq!(
        with_a_leftover(|s| s.try_clone().unwrap()),
        Some(ErrorKind::ResourceBusy)
    );
    assert_eq!(
        with_a_leftover(|s| s.closer().unwrap()),
        Some(ErrorKind::ResourceBusy)
    );
    assert_eq!(
        with_a_leftover(|s| drop(s.try_clone().unwrap())),
        None,
        "a copy that is gone is no reason"
    );
}

/// What tokio can't drive is refused at the handover, not later: a pipe made without overlapped work.
#[cfg(windows)]
#[test]
fn a_pipe_without_overlapped_work_is_refused() {
    use paddock_ipc::endpoint::Listener;
    let mut listener = Listener::bind().unwrap();
    let plain = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(listener.name())
        .unwrap();
    let _accepted = listener.accept(std::time::Duration::from_secs(30)).unwrap();
    let rt = runtime();
    let _in = rt.enter();
    let e = paddock_rpc::handover::pipe_to_async(plain.into(), End::Opened)
        .err()
        .expect("refused");
    assert_eq!(e.raw_os_error(), Some(87), "{e}");
}

/// A pipe belongs to one runtime for good, also when that one is gone.
#[cfg(windows)]
#[test]
fn a_pipe_can_not_go_to_a_second_runtime() {
    let ((accepted, _), _opened) = greeted(Way::AppCalls);
    let pipe = accepted.into_os().unwrap();
    let same = pipe.try_clone().unwrap();
    let first = runtime();
    {
        let _in = first.enter();
        drop(paddock_rpc::handover::pipe_to_async(pipe, End::Accepted).unwrap());
    }
    drop(first);
    let second = runtime();
    let _in = second.enter();
    let e = paddock_rpc::handover::pipe_to_async(same, End::Accepted)
        .err()
        .expect("refused");
    assert_eq!(e.raw_os_error(), Some(87), "{e}");
}

/// Takes over a socket that waits inside the system, reads what is there and asks for more, which isn't there. Says whether the thread came back
/// from that within `patience`, and what it came back with after one more byte was sent.
#[cfg(unix)]
fn asks_for_more(
    take: fn(std::os::unix::net::UnixStream) -> Box<dyn Both>,
    patience: std::time::Duration,
) -> (bool, bool) {
    use std::future::poll_fn;
    use std::pin::Pin;
    use std::task::Poll;
    use tokio::io::{AsyncRead, ReadBuf};
    let ((accepted, _), mut opened) = greeted(Way::AppCalls);
    let socket = accepted.into_os().unwrap();
    socket.set_nonblocking(false).unwrap();
    opened.write_all(b"here").unwrap();
    let (says, heard) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        runtime().block_on(async move {
            let mut io = take(socket);
            // All four bytes at once: tokio then believes that there may be more.
            let mut four = [0; 4];
            assert_eq!(io.read(&mut four).await.unwrap(), 4);
            let pending = poll_fn(|cx| {
                let mut more = [0; 4];
                let asked = Pin::new(&mut io).poll_read(cx, &mut ReadBuf::new(&mut more));
                Poll::Ready(asked.is_pending())
            })
            .await;
            says.send(pending).unwrap();
        });
    });
    let early = heard.recv_timeout(patience);
    // The end may be gone already, when the reader didn't wait for this byte.
    drop(opened.write_all(b"!"));
    let pending = match early {
        Ok(pending) => pending,
        Err(_) => heard.recv().unwrap(),
    };
    reader.join().unwrap();
    (early.is_ok(), pending)
}

/// A socket that waits inside the system is set right when it is handed over, so no thread of the runtime stands still.
#[cfg(unix)]
#[test]
fn a_socket_that_waits_in_the_system_is_set_right() {
    let take = |s| paddock_rpc::handover::socket_to_async(s).unwrap();
    assert_eq!(
        asks_for_more(take, paddock_testkit::HANG_GUARD),
        (true, true)
    );
}

/// The planted fault: the same socket goes to tokio as it is. The thread stands still in the read until a byte comes. A build with debug checks
/// refuses the socket instead; this branch is built without them, as a released program is.
#[cfg(unix)]
#[test]
fn a_socket_that_is_not_set_right_stops_a_thread() {
    let take = |s| -> Box<dyn Both> { Box::new(tokio::net::UnixStream::from_std(s).unwrap()) };
    let moment = std::time::Duration::from_secs(1);
    assert_eq!(asks_for_more(take, moment), (false, false));
}
