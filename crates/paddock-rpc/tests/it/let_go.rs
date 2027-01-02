//! T4, for a program that lives on: it lets one connection go while its write is under way. When does the other side hear the end?

use crate::runtime;
use paddock_ipc::endpoint::{Stream, pair};
use paddock_rpc::handover::{Both, End, cut_to_async, to_async};
use std::io::{ErrorKind, Read, Write};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// For so long the other side takes nothing and only asks whether we are still there.
const WATCH: Duration = Duration::from_secs(10);
/// Nothing came for so long while it read: it never hears the end.
const SILENCE: Duration = Duration::from_secs(30);

/// How the connection is let go.
#[derive(Debug, Clone, Copy, PartialEq)]
enum LetGo {
    /// Only the connection; its runtime lives on.
    Dropped,
    /// The same, with what still runs on the pipe called off first.
    Cut,
    /// The whole runtime, while somebody still holds the handle of its task.
    RuntimeHeld,
    /// The whole runtime, and nobody holds anything of it.
    RuntimeGone,
}

/// When the other side heard the end.
#[derive(Debug)]
struct Told {
    /// Without reading anything.
    unread: Option<Duration>,
    /// Only after it had read so many bytes. `None`: not then either.
    read: Option<(usize, Duration)>,
}

fn told(how: LetGo, writes: bool) -> Told {
    let (mut there, here) = pair().unwrap();
    let rt = runtime();
    let io: Box<dyn Both> = {
        let _in = rt.enter();
        if how == LetGo::Cut {
            cut_to_async(here, End::Opened).unwrap()
        } else {
            to_async(here, End::Opened).unwrap()
        }
    };
    let (say, started) = channel();
    let task = rt.spawn(async move {
        let (mut read, mut write) = tokio::io::split(io);
        let mut one = [0; 64];
        let reads = async { while read.read(&mut one).await.is_ok_and(|n| n > 0) {} };
        let sends = async {
            let piece = vec![7; 1 << 20];
            let mut first = true;
            while writes {
                if write.write(&piece).await.is_err() {
                    break;
                }
                if std::mem::take(&mut first) {
                    say.send(()).unwrap();
                }
            }
            if !writes {
                say.send(()).unwrap();
            }
            std::future::pending::<()>().await;
        };
        tokio::join!(reads, sends);
    });
    started.recv_timeout(paddock_testkit::HANG_GUARD).unwrap();
    // The read, and the write that nobody takes, are waiting in the system by then.
    std::thread::sleep(Duration::from_millis(500));
    let lives = match how {
        LetGo::Dropped | LetGo::Cut => {
            task.abort();
            assert!(rt.block_on(task).unwrap_err().is_cancelled());
            (Some(rt), None)
        }
        LetGo::RuntimeHeld => {
            rt.shutdown_timeout(WATCH);
            (None, Some(task))
        }
        LetGo::RuntimeGone => {
            drop(task);
            rt.shutdown_timeout(WATCH);
            (None, None)
        }
    };
    let told = listen(&mut there);
    println!("{how:?}, a write under way: {writes}: {told:?}");
    drop(lives);
    told
}

fn listen(there: &mut Stream) -> Told {
    let begun = Instant::now();
    // clock: absence — a side that has gone refuses the next byte
    while begun.elapsed() < WATCH {
        if let Err(e) = there.write_all(&[1]) {
            println!("the byte was refused: {e}");
            return Told {
                unread: Some(begun.elapsed()),
                read: None,
            };
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // clock: expires — nothing comes from a side that is silent for good
    there.set_read_timeout(Some(SILENCE)).unwrap();
    let begun = Instant::now();
    let (mut all, mut part) = (0, vec![0; 64 << 10]);
    let read = loop {
        match there.read(&mut part) {
            Ok(0) => break Some((all, begun.elapsed())),
            Ok(n) => all += n,
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                println!("silent after {all} bytes");
                break None;
            }
            Err(e) => {
                println!("the read ended: {e}");
                break Some((all, begun.elapsed()));
            }
        }
    };
    Told { unread: None, read }
}

#[test]
fn an_idle_connection_that_is_dropped_is_heard_at_once() {
    assert!(told(LetGo::Dropped, false).unread.is_some());
}

/// Windows: a write that runs holds the pipe open after it was dropped. The end comes only when the other side has taken all of it.
#[test]
fn a_connection_dropped_in_a_write_is_heard_on_windows_only_by_a_side_that_reads() {
    let told = told(LetGo::Dropped, true);
    if cfg!(windows) {
        assert!(told.unread.is_none(), "{told:?}");
        assert!(told.read.is_some_and(|(all, _)| all > 0), "{told:?}");
    } else {
        assert!(told.unread.is_some(), "{told:?}");
    }
}

/// What ends it: call off what still runs on the pipe, then let it go.
#[test]
fn a_connection_cut_in_a_write_is_heard_at_once() {
    assert!(told(LetGo::Cut, true).unread.is_some());
}

/// Windows: nobody takes the report that the read was called off, as long as something of the runtime is held.
#[test]
fn a_runtime_thrown_away_while_its_task_is_held_is_never_heard_on_windows() {
    let told = told(LetGo::RuntimeHeld, false);
    assert_eq!(
        told.unread.is_none() && told.read.is_none(),
        cfg!(windows),
        "{told:?}"
    );
}

/// The control: with nothing held, the runtime takes these reports at its end.
#[test]
fn an_idle_runtime_of_which_nothing_is_held_is_heard() {
    assert!(told(LetGo::RuntimeGone, false).unread.is_some());
}

/// Windows: a write that runs is reported after the runtime has gone, so the pipe stays open for good.
#[test]
fn a_runtime_thrown_away_in_a_write_is_never_heard_on_windows() {
    let told = told(LetGo::RuntimeGone, true);
    assert_eq!(
        told.unread.is_none() && told.read.is_none(),
        cfg!(windows),
        "{told:?}"
    );
}
