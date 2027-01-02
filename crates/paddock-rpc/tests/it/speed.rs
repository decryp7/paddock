//! T7: 1.43 GiB one way and ten million events the other way, at the same time, between two programs. Runs alone: `test(speed::)`.
//!
//! **Written down before any run (2646):** the line is 200 MiB/s and 1 million events/s. When gRPC stays under it and our own frames stay under the
//! same line in the same run, the answer is "not measured, the machine was busy", and not "no". When ours pass it and gRPC doesn't, it is "no".

use crate::{Child, runtime};
use paddock_ipc::Token;
use paddock_ipc::endpoint::Listener;
use paddock_rpc::counted;
use paddock_rpc::handover::{Conn, End, to_async};
use paddock_rpc::load::{Seen, receive_events, send_file};
use paddock_rpc::pair::{Whose, accept};
use paddock_rpc::rpc::{Calls, Trial, Windows, serve};
use paddock_testkit::HANG_GUARD;
use std::time::Instant;
use tokio_stream::StreamExt;

#[derive(Debug, Clone, Copy)]
struct Measured {
    mib_a_second: f64,
    events_a_second: f64,
    /// The most memory of each side, more than before, in MiB.
    app: f64,
    child: f64,
}

/// One number of a measurement.
type Of = fn(&Measured) -> f64;

/// `windows`: gRPC with these; `None`: our own frames. `keeps`: the planted reader that keeps everything.
fn measure(windows: Option<Windows>, keeps: bool) -> Measured {
    let mut listener = Listener::bind().unwrap();
    let token = Token::random().unwrap();
    let args = match windows {
        Some(w) => [
            "moves".to_owned(),
            w.stream.to_string(),
            w.connection.to_string(),
        ],
        None => ["moves-ours".into(), String::new(), String::new()],
    };
    let mut child = Child::start(&args.each_ref().map(String::as_str));
    child.tell(&format!("{} {}", listener.name(), token.to_hex()));
    let whose = Whose::Child(child.program.id().unwrap());
    let pair = accept(&mut listener, &token, whose, HANG_GUARD).unwrap();
    let before = counted::begin();
    let (seen, took) = match windows {
        None => {
            let out = std::thread::spawn(move || send_file(pair.child_calls.0));
            let end = receive_events(pair.app_calls.0);
            out.join().unwrap();
            end
        }
        Some(windows) => {
            let rt = runtime();
            rt.block_on(async {
                let (stream, caller) = pair.child_calls;
                let into = Conn::new(to_async(stream, End::Accepted).unwrap(), Some(caller));
                let served =
                    tokio::spawn(serve(into, Trial::default(), 16, std::future::pending()));
                let out = Conn::new(to_async(pair.app_calls.0, End::Accepted).unwrap(), None);
                let mut calls = Calls::with(out.0, windows).await.unwrap();
                let begun = Instant::now();
                let mut events = calls.events().await.unwrap();
                let (mut seen, mut kept) = (Seen::default(), Vec::new());
                while let Some(batch) = events.next().await {
                    let batch = batch.unwrap();
                    seen.batch(&batch);
                    // A tenth of them is enough to be seen.
                    if keeps && kept.len() < 1000 {
                        kept.push(batch);
                    }
                }
                let took = begun.elapsed();
                // The child leaves when it has the whole file.
                served.await.unwrap().unwrap();
                (seen, took)
            })
        }
    };
    let app = counted::most() - before;
    assert_eq!(seen, Seen::all_events());
    let line = child.line();
    let theirs: Vec<f64> = line.split(' ').map(|n| n.parse().unwrap()).collect();
    child.input = None;
    assert_eq!(child.rest().1, Some(0));
    let mib = 1024.0 * 1024.0;
    Measured {
        mib_a_second: Seen::whole_file().bytes as f64 / mib / theirs[0],
        events_a_second: seen.events as f64 / took.as_secs_f64(),
        app: app as f64 / mib,
        child: theirs[1] / mib,
    }
}

fn windows_of(stream: u32) -> Windows {
    let one = Windows::for_streams(1);
    Windows {
        stream,
        connection: one.connection / one.stream * stream,
    }
}

#[test]
fn a_large_file_one_way_and_events_the_other_way() {
    let usual = Windows::for_streams(16);
    // One after the other, so nothing else of ours runs beside it; the usual one a second time at the end.
    let first = measure(Some(usual), false);
    println!("gRPC, 64 KiB a stream: {first:?}");
    let ours = measure(None, false);
    println!("our own frames:        {ours:?}");
    for kib in [256, 1024, 4096] {
        println!(
            "gRPC, {kib} KiB a stream: {:?}",
            measure(Some(windows_of(kib << 10)), false)
        );
    }
    let ours_again = measure(None, false);
    println!("our own frames:        {ours_again:?}");
    let again = measure(Some(usual), false);
    println!("gRPC, 64 KiB a stream: {again:?}");
    let kept = measure(Some(usual), true);
    println!("a reader that keeps everything: {kept:?}");
    for m in [first, again] {
        assert!(m.app < 64.0 && m.child < 64.0, "memory: {m:?}");
    }
    assert!(kept.app > 64.0, "the planted reader isn't seen: {kept:?}");
    let lines: [(&str, f64, Of); 2] = [
        ("the file", 200.0, |m| m.mib_a_second),
        ("the events", 1_000_000.0, |m| m.events_a_second),
    ];
    let mut busy = Vec::new();
    for (what, line, of) in lines {
        let best = |one: &Measured, other: &Measured| of(one).max(of(other));
        if best(&first, &again) >= line {
            continue;
        }
        assert!(
            best(&ours, &ours_again) < line,
            "{what}: gRPC is under the line and ours isn't: {first:?} {again:?}, ours {ours:?} {ours_again:?}"
        );
        busy.push(what);
    }
    if !busy.is_empty() {
        paddock_testkit::not_measured!(&format!(
            "the machine was busy: our own frames are under the line too, in {}",
            busy.join(" and ")
        ));
    }
}
