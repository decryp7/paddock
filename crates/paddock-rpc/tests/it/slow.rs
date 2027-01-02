//! T5: readers that don't read, and calls that ask back.

use crate::calls::start_with;
use paddock_rpc::first::Way;
use paddock_rpc::rpc::{AskBack, Calls, Echo, Trial, Windows};
use paddock_testkit::{HANG_GUARD, wait_until};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio_stream::StreamExt;

const STREAMS: u32 = 16;
/// How long a planted fault waits for the answer that doesn't come. Where one has to come, the test waits for it, however busy the machine is.
const PATIENCE: Duration = Duration::from_secs(10);

/// What happens to another call while `unread` streams of `items` small items lie there unread.
struct Seen {
    /// The other call was answered in time.
    answered: bool,
    /// How many items the server gave away before it had to wait.
    given: u64,
    /// The unread stream, read to its end: how many items it had, or the error.
    later: Result<u64, String>,
}

fn unread(unread: u64, items: u64, size: u32, windows: Windows, patience: Duration) -> Seen {
    let service = Trial::default();
    let dripped = service.dripped.clone();
    let r = start_with(Way::AppCalls, service, STREAMS, windows);
    r.calling.block_on(async {
        let mut streams = Vec::new();
        for _ in 0..unread {
            streams.push(r.calls.clone().drip(items, size).await.unwrap());
        }
        // Until the server waits for us, or has nothing left. A pause says that it waits only when the window of every stream is full; before that it is
        // a busy machine. An item is its body and at most 16 bytes.
        let full = u64::from(windows.stream / (size + 16));
        let mut given = 0;
        let look = async {
            loop {
                tokio::time::sleep(Duration::from_millis(300)).await;
                let each = dripped.lock().unwrap().clone();
                let now: u64 = each.iter().sum();
                let all_full = each.len() as u64 == unread && each.iter().all(|n| *n >= full);
                let waits = now == given && all_full;
                given = now;
                if waits || now == unread * items {
                    break;
                }
            }
        };
        // A connection that has ended gives nothing more away, and its windows never get full.
        let got_full = tokio::time::timeout(HANG_GUARD, look).await.is_ok();
        let mut other = r.calls.clone();
        let answer = tokio::time::timeout(
            patience,
            other.echo(Echo {
                number: 3,
                ..Echo::default()
            }),
        )
        .await;
        let answered = matches!(answer, Ok(Ok(Echo { number: 3, .. })));
        let mut first = streams.swap_remove(0);
        drop(streams);
        let mut read = 0;
        let later = loop {
            match first.next().await {
                Some(Ok(_)) => read += 1,
                Some(Err(e)) => break Err(format!("{e:?}")),
                None => break Ok(read),
            }
        };
        assert!(
            got_full,
            "the windows never got full, after {given} items; the unread stream: {later:?}"
        );
        Seen {
            answered,
            given,
            later,
        }
    })
}

/// The window follows from the number of streams, and the planted one of 64 KiB doesn't hold even one.
#[test]
fn the_windows_hold_for_every_number_of_streams() {
    for streams in [1, 2, 16, 100, 315, 316, 1000, 10_000] {
        let windows = Windows::for_streams(streams);
        assert!(windows.hold(streams), "{streams} streams: {windows:?}");
    }
    let small = Windows {
        stream: 65_535,
        connection: 65_535,
    };
    assert!(!small.hold(1));
    // What a server gets for short requests: room for one small frame of each, and no more.
    assert_eq!(Windows::for_requests(16), small);
    assert_eq!(Windows::for_requests(1000).connection, 512_000);
}

/// Sixteen streams that nobody reads: the server waits, memory holds no more than the windows and a few buffers, and another call is answered.
#[test]
fn streams_that_nobody_reads_hold_up_nobody_else() {
    let seen = unread(
        15,
        16 << 10,
        1024,
        Windows::for_streams(STREAMS),
        HANG_GUARD,
    );
    assert!(seen.answered);
    // 15 windows of 64 KiB and 15 send buffers of at most 400 KiB are far from the 240 MiB that want out.
    assert!(seen.given < 12 << 10, "{} KiB given away", seen.given);
    assert_eq!(seen.later, Ok(16 << 10));
}

/// The same with the smallest messages, each in a frame of its own: h2 must not take them for an attack.
#[test]
fn many_small_messages_that_nobody_reads_dont_end_the_connection() {
    let seen = unread(15, 1_000_000, 0, Windows::for_streams(STREAMS), HANG_GUARD);
    println!("{} items given away", seen.given);
    assert!(seen.answered);
    // Of each stream at most a window (64 KiB) and a send buffer (400 KiB), with 5 bytes for the smallest message.
    assert!(
        seen.given < 15 * (464 << 10) / 5,
        "{} items given away",
        seen.given
    );
    assert_eq!(seen.later, Ok(1_000_000));
}

/// The first planted fault: a connection's window as small as one stream's. Small messages that lie unread end the whole connection.
#[test]
fn with_a_small_window_small_messages_end_the_connection() {
    let small = Windows {
        stream: 65_535,
        connection: 65_535,
    };
    let r = start_with(Way::AppCalls, Trial::default(), STREAMS, small);
    let end = r.calling.block_on(async {
        let mut nobody_reads = r.calls.clone().drip(100_000, 0).await.unwrap();
        // Other calls go through until the connection ends.
        let mut other = r.calls.clone();
        let ended = async { while other.echo(Echo::default()).await.is_ok() {} };
        let ended = tokio::time::timeout(HANG_GUARD, ended).await;
        ended.expect("the connection lives on");
        loop {
            match nobody_reads.next().await {
                Some(Ok(_)) => {}
                end => break end,
            }
        }
    });
    let why = format!("{:?}", end.expect("an end without an error").unwrap_err());
    println!("the unread stream: {why}");
    assert!(why.contains("too_many_data_frames"));
}

/// The second: with larger messages the connection lives, but the unread stream has used up the window of all, and no answer comes.
#[test]
fn with_a_small_window_one_unread_stream_stops_all_others() {
    let small = Windows {
        stream: 65_535,
        connection: 65_535,
    };
    assert!(!unread(1, 16 << 10, 1024, small, PATIENCE).answered);
}

/// The third: no limit. Everything is given away, though nobody reads.
#[test]
fn without_a_window_all_of_it_would_lie_in_memory() {
    let open = Windows {
        stream: (1 << 31) - 1,
        connection: (1 << 31) - 1,
    };
    assert_eq!(unread(1, 16 << 10, 1024, open, HANG_GUARD).given, 16 << 10);
}

/// Three calls on a server with two threads, and each asks the caller something before it answers.
fn that_ask_back(blocks: bool) -> usize {
    let app = Trial::default();
    let asked = app.arrived.clone();
    let back = start_with(Way::ChildCalls, app, STREAMS, Windows::for_streams(STREAMS));
    let child = Trial {
        ask_back: Some(AskBack {
            calls: back.calls.clone(),
            blocks,
        }),
        ..Trial::that_waits_for(3)
    };
    let r = start_with(Way::AppCalls, child, STREAMS, Windows::for_streams(STREAMS));
    let answered = r.calling.block_on(async {
        let open: Vec<_> = (0..3)
            .map(|_| {
                let mut calls: Calls = r.calls.clone();
                tokio::spawn(async move { calls.echo(Echo::default()).await.is_ok() })
            })
            .collect();
        let mut answered = 0;
        for call in open {
            answered += usize::from(call.await.unwrap());
        }
        answered
    });
    if !blocks {
        wait_until("the app was asked three times", || {
            asked.load(Ordering::SeqCst) == 3
        });
    }
    answered
}

#[test]
fn calls_that_ask_back_all_end_with_fewer_threads_than_calls() {
    assert_eq!(that_ask_back(false), 3);
}

/// The planted fault: each call keeps its thread while it waits, and no thread is left for the answers.
#[test]
fn calls_that_keep_their_thread_while_they_wait_dont_all_end() {
    assert!(that_ask_back(true) < 3);
}
