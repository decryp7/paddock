//! T7's load: a made-up file one way and made-up events the other way, at the same time. Over gRPC, and over our own frames as the comparison.

use bytes::Bytes;
use paddock_ipc::endpoint::Stream;
use paddock_ipc::frame::{Frame, FrameLimit, read_frame, write_frame};
use prost::Message;
use std::io::{BufReader, BufWriter};
use std::time::{Duration, Instant};

/// Pieces of 1 MiB: 1.43 GiB, as the user's largest log.
pub const PIECES: u64 = 1464;
pub const PIECE: usize = 1 << 20;
pub const EVENTS: u64 = 10_000_000;
/// Events in one message.
pub const BATCH: u64 = 1000;

#[derive(Clone, PartialEq, prost::Message)]
pub struct Event {
    #[prost(uint64, tag = "1")]
    pub time: u64,
    #[prost(uint32, tag = "2")]
    pub level: u32,
    #[prost(string, tag = "3")]
    pub source: String,
    #[prost(string, tag = "4")]
    pub text: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Batch {
    #[prost(message, repeated, tag = "1")]
    pub events: Vec<Event>,
}

/// Batch number `n` of `EVENTS / BATCH`.
pub fn batch(n: u64) -> Batch {
    let event = |i| Event {
        time: 638_000_000_000_000_000 + n * BATCH + i,
        level: (i % 6) as u32,
        source: format!("Component{}", i % 40),
        text: format!(
            "Request {} took {} ms and returned {} rows from the store of made-up things",
            n * BATCH + i,
            i % 977,
            i
        ),
    };
    Batch {
        events: (0..BATCH).map(event).collect(),
    }
}

/// What a reader has seen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Seen {
    pub bytes: u64,
    pub events: u64,
    /// The sum of all times, so that none is missing or read twice.
    pub times: u128,
}

impl Seen {
    pub fn piece(&mut self, piece: &[u8]) {
        self.bytes += piece.len() as u64;
    }

    pub fn batch(&mut self, batch: &Batch) {
        self.events += batch.events.len() as u64;
        self.times += batch
            .events
            .iter()
            .map(|e| u128::from(e.time))
            .sum::<u128>();
    }

    /// All of the file, or all of the events.
    pub fn whole_file() -> Seen {
        Seen {
            bytes: PIECES * PIECE as u64,
            ..Seen::default()
        }
    }

    pub fn all_events() -> Seen {
        let (first, n) = (638_000_000_000_000_000_u128, u128::from(EVENTS));
        Seen {
            events: EVENTS,
            times: n * first + n * (n - 1) / 2,
            ..Seen::default()
        }
    }
}

fn limit() -> FrameLimit {
    FrameLimit::new(4 << 20)
}

fn send(stream: Stream, bodies: impl Iterator<Item = Vec<u8>>) {
    let mut out = BufWriter::new(stream);
    for body in bodies {
        write_frame(&mut out, &Frame::Item { id: 1, body }, limit())
            .expect("the other end reads to the end");
    }
    write_frame(&mut out, &Frame::Cancel { id: 1 }, limit())
        .expect("the other end reads to the end");
}

fn receive(stream: Stream, mut each: impl FnMut(Vec<u8>)) -> Duration {
    let begun = Instant::now();
    let mut from = BufReader::new(stream);
    while let Frame::Item { body, .. } = read_frame(&mut from, limit()).expect("whole frames") {
        each(body);
    }
    begun.elapsed()
}

/// Our own frames, without gRPC: sends the file.
pub fn send_file(stream: Stream) {
    let piece = vec![7; PIECE];
    send(stream, (0..PIECES).map(move |_| piece.clone()));
}

pub fn send_events(stream: Stream) {
    send(
        stream,
        (0..EVENTS / BATCH).map(|n| batch(n).encode_to_vec()),
    );
}

pub fn receive_file(stream: Stream) -> (Seen, Duration) {
    let mut seen = Seen::default();
    let took = receive(stream, |body| seen.piece(&body));
    (seen, took)
}

pub fn receive_events(stream: Stream) -> (Seen, Duration) {
    let mut seen = Seen::default();
    let took = receive(stream, |body| {
        seen.batch(&Batch::decode(Bytes::from(body)).expect("a whole batch"));
    });
    (seen, took)
}
