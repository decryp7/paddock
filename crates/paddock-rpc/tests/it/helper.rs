//! T3: an ordinary caller who means harm. T8: what goes wrong while accepting.

use crate::runtime;
use paddock_ipc::endpoint::{Listener, Stream};
use paddock_ipc::{AccountId, AccountLimits, Token};
use paddock_rpc::counted;
use paddock_rpc::first::{Way, say};
use paddock_rpc::handover::{Conn, End, to_async};
use paddock_rpc::helper::Helper;
use paddock_rpc::rpc::{Calls, Echo, Trial, Windows, Wire, Work};
use paddock_rpc::work::{TwoSteps, Works};
use paddock_testkit::{FakeClock, HANG_GUARD, wait_until};
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use tonic::{Code, Status};

const MIB: usize = 1 << 20;

/// A helper that runs, and how to reach it.
struct Running {
    at: String,
    token: Token,
    stop: Arc<AtomicBool>,
    said: Arc<std::sync::Mutex<Vec<String>>>,
    accepting: std::thread::JoinHandle<std::io::Result<()>>,
    clients: Runtime,
    _serving: Runtime,
}

fn limited(service: Trial) -> Helper {
    Helper::new(Trial {
        accounts: Some(AccountLimits::new(Arc::new(FakeClock::new()))),
        ..service
    })
}

fn start(helper: Helper) -> Running {
    let listener = Listener::bind().unwrap();
    start_on(listener, helper)
}

fn start_on(listener: Listener, helper: Helper) -> Running {
    let token = Token::random().unwrap();
    let serving = runtime();
    let (at, handle) = (listener.name().to_owned(), serving.handle().clone());
    let (stop, said, same) = (helper.stop.clone(), helper.said.clone(), copy(&token));
    Running {
        at,
        stop,
        said,
        accepting: std::thread::spawn(move || helper.run(listener, &same, &handle)),
        token,
        clients: runtime(),
        _serving: serving,
    }
}

fn copy(token: &Token) -> Token {
    Token::from_bytes(*token.as_bytes())
}

impl Running {
    fn connect(&self) -> Stream {
        self.try_connect().unwrap()
    }

    fn try_connect(&self) -> Option<Stream> {
        let mut stream = Stream::connect(&self.at, HANG_GUARD).ok()?;
        say(&mut stream, &self.token, Way::ChildCalls).ok()?;
        Some(stream)
    }

    fn calls(&self, stream: Stream) -> Calls {
        let _in = self.clients.enter();
        let conn = Conn::new(to_async(stream, End::Opened).unwrap(), None);
        self.clients
            .block_on(Calls::with(conn.0, Windows::for_streams(16)))
            .unwrap()
    }

    fn answers(&self, calls: &mut Calls) -> Result<(), Status> {
        let call = async { tokio::time::timeout(HANG_GUARD, calls.echo(Echo::default())).await };
        self.clients
            .block_on(call)
            .expect("no answer at all")
            .map(|_| ())
    }

    fn end(self) {
        self.stop.store(true, Ordering::SeqCst);
        self.accepting.join().unwrap().unwrap();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attack {
    /// Half of HTTP/2's first bytes, and then nothing.
    HalfStart,
    /// The head of a request that never ends.
    EndlessHead,
    /// Calls that are taken back at once.
    Resets,
    Settings,
    Pings,
    /// Calls that never send what they announce.
    Silent,
    /// Messages of one byte, in calls that nobody reads.
    SmallMessages,
}

const ATTACKS: [Attack; 7] = [
    Attack::HalfStart,
    Attack::EndlessHead,
    Attack::Resets,
    Attack::Settings,
    Attack::Pings,
    Attack::Silent,
    Attack::SmallMessages,
];

fn frame(kind: u8, flags: u8, stream: u32, body: &[u8]) -> Vec<u8> {
    let mut f = (body.len() as u32).to_be_bytes()[1..].to_vec();
    f.extend([kind, flags]);
    f.extend(stream.to_be_bytes());
    f.extend(body);
    f
}

/// The head of a call of `Echo`, whole when `flags` is 4.
fn head(stream: u32, flags: u8) -> Vec<u8> {
    let path = b"/trial.Trial/Echo";
    // POST, http, the path; then two fields by name.
    let mut fields = vec![0x83, 0x86, 0x04, path.len() as u8];
    fields.extend(path);
    for (name, value) in [("content-type", "application/grpc"), ("te", "trailers")] {
        fields.extend([0, name.len() as u8]);
        fields.extend(name.as_bytes());
        fields.push(value.len() as u8);
        fields.extend(value.as_bytes());
    }
    frame(1, flags, stream, &fields)
}

impl Attack {
    /// What it writes in round `n`; `None`: it has written all, and keeps the connection.
    fn round(self, n: u32) -> Option<Vec<u8>> {
        let ids = |count: u32| (0..count).map(move |i| 1 + 2 * (n * count + i));
        match self {
            Attack::HalfStart => (n == 0).then(|| b"PRI * HTTP/2".to_vec()),
            Attack::EndlessHead if n == 0 => Some(head(1, 0)),
            Attack::EndlessHead => (n < 3000).then(|| {
                let mut fields = Vec::new();
                while fields.len() < 8_006 * 2 {
                    // A field `x` of 8,000 bytes, its length as HTTP/2 writes it.
                    fields.extend([0, 1, b'x', 0x7f, 0xc1, 0x3d]);
                    fields.extend([b'y'; 8000]);
                }
                frame(9, 0, 1, &fields)
            }),
            Attack::Resets => (n < 1000).then(|| {
                ids(50)
                    .flat_map(|id| [head(id, 4), frame(3, 0, id, &[0, 0, 0, 8])].concat())
                    .collect()
            }),
            Attack::Settings => (n < 1000).then(|| frame(4, 0, 0, &[]).repeat(200)),
            Attack::Pings => (n < 1000).then(|| frame(6, 0, 0, &[7; 8]).repeat(200)),
            Attack::Silent => (n == 0).then(|| ids(16).flat_map(|id| head(id, 4)).collect()),
            Attack::SmallMessages if n == 0 => Some(ids(16).flat_map(|id| head(id, 4)).collect()),
            // Stays below the window of each call, so only its cost can end it.
            Attack::SmallMessages => (n < 600).then(|| {
                (0..16u32)
                    .flat_map(|i| frame(0, 0, 1 + 2 * i, &[0]).repeat(100))
                    .collect()
            }),
        }
    }

    /// Writes until the other end refuses or all is out. Gives the bytes, and whether the server has ended the connection.
    fn run(self, mut stream: Stream, written: &AtomicU64) -> (Stream, bool) {
        if self != Attack::HalfStart {
            let start = [
                &b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n"[..],
                &frame(4, 0, 0, &[]),
            ]
            .concat();
            if stream.write_all(&start).is_err() {
                return (stream, true);
            }
        }
        for n in 0.. {
            let Some(bytes) = self.round(n) else { break };
            if stream.write_all(&bytes).is_err() {
                return (stream, true);
            }
            written.fetch_add(bytes.len() as u64, Ordering::SeqCst);
        }
        (stream, false)
    }
}

/// What `attackers` connections of `attack` at once did to the helper.
#[derive(Debug)]
struct Harm {
    /// The most memory it needed, more than before, in MiB.
    memory: f64,
    /// What a caller of another account got meanwhile.
    other: Result<(), Code>,
    /// How much one attacker could write on average, in KiB.
    written: u64,
    /// How many of them the server threw out by itself.
    thrown_out: usize,
}

fn harm(attack: Attack, attackers: usize, wire: Wire) -> Harm {
    let service = Trial {
        // The caller of the other account is asked nothing that waits.
        reads_nothing: attack == Attack::SmallMessages,
        ..Trial::default()
    };
    let r = start(Helper {
        wire,
        others: Some(AccountId::Uid(u32::MAX - 1)),
        ..limited(service)
    });
    let mut good = r.calls(r.connect());
    let streams: Vec<Stream> = (0..attackers).map(|_| r.connect()).collect();
    let written = Arc::new(AtomicU64::new(0));
    let before = counted::begin();
    let attacks: Vec<_> = streams
        .into_iter()
        .map(|s| {
            let written = written.clone();
            std::thread::spawn(move || attack.run(s, &written))
        })
        .collect();
    let all = || written.load(Ordering::SeqCst);
    // Until they have written all, were thrown out, or are stuck because the server doesn't read on.
    let (mut last, mut since) = (0, Instant::now());
    while !attacks.iter().all(std::thread::JoinHandle::is_finished)
        && since.elapsed() < Duration::from_secs(3)
    {
        std::thread::sleep(Duration::from_millis(50));
        if all() != last {
            (last, since) = (all(), Instant::now());
        }
    }
    let other = if attack == Attack::SmallMessages {
        // Nobody reads here by design; that the server still takes a call is enough.
        let call = async {
            tokio::time::timeout(Duration::from_secs(1), good.echo(Echo::default())).await
        };
        match r.clients.block_on(call) {
            Err(_) => Ok(()),
            Ok(end) => end.map(|_| ()).map_err(|e| e.code()),
        }
    } else {
        r.answers(&mut good).map_err(|e| e.code())
    };
    let memory = counted::most().saturating_sub(before) as f64 / MIB as f64;
    let mut kept = Vec::new();
    let mut thrown_out = 0;
    for a in attacks {
        // One that is stuck ends with the test.
        if a.is_finished() {
            let (stream, out) = a.join().unwrap();
            thrown_out += usize::from(out);
            kept.push(stream);
        }
    }
    let harm = Harm {
        memory,
        other,
        written: all() / attackers as u64 / 1024,
        thrown_out,
    };
    println!("{attack:?}, {attackers} at once: {harm:?}");
    println!("the server said: {:?}", r.said.lock().unwrap());
    harm
}

fn survives(attack: Attack) {
    // With the good one that makes the 16 that are allowed.
    let harm = harm(attack, 15, Wire::helper());
    assert_eq!(harm.other, Ok(()), "{attack:?}");
    assert!(harm.memory < 32.0, "{attack:?}: {harm:?}");
}

#[test]
fn half_a_start_harms_nobody_else() {
    survives(Attack::HalfStart);
}

#[test]
fn a_head_that_never_ends_harms_nobody_else() {
    survives(Attack::EndlessHead);
}

#[test]
fn a_flood_of_resets_harms_nobody_else() {
    survives(Attack::Resets);
}

#[test]
fn a_flood_of_settings_harms_nobody_else() {
    survives(Attack::Settings);
}

#[test]
fn a_flood_of_pings_harms_nobody_else() {
    survives(Attack::Pings);
}

#[test]
fn calls_that_send_nothing_harm_nobody_else() {
    survives(Attack::Silent);
}

#[test]
fn the_smallest_messages_in_calls_that_nobody_reads_harm_nobody_else() {
    survives(Attack::SmallMessages);
}

/// The planted fault that our reader found (2607): the large window, which is right for a side that receives our streams.
#[test]
fn with_the_large_window_the_smallest_messages_fill_the_memory() {
    let wide = Wire {
        windows: Windows::for_streams(16),
        ..Wire::helper()
    };
    let (small, large) = (
        harm(Attack::SmallMessages, 1, Wire::helper()),
        harm(Attack::SmallMessages, 1, wide),
    );
    assert!(small.memory < 4.0, "{small:?}");
    assert!(large.memory > 16.0, "{large:?}");
}

/// The planted fault: with room for a head of 16 MiB, one caller fills it.
#[test]
fn with_a_large_limit_a_head_fills_the_memory() {
    let open = Wire {
        head: Some(16 << 20),
        ..Wire::helper()
    };
    let (small, large) = (
        harm(Attack::EndlessHead, 1, Wire::helper()),
        harm(Attack::EndlessHead, 1, open),
    );
    assert!(small.memory < 4.0 && small.thrown_out == 1, "{small:?}");
    assert!(large.memory > 8.0, "{large:?}");
}

/// No attack may be missing from the tests above by mistake.
#[test]
fn every_attack_writes_something() {
    for attack in ATTACKS {
        assert!(attack.round(0).is_some_and(|b| !b.is_empty()), "{attack:?}");
    }
}

/// A connection lives for its session and no longer, whatever it does; its place is free then.
#[test]
fn a_connection_ends_with_its_session_and_gives_its_place_back() {
    let mut helper = limited(Trial::default());
    helper.connections = 1;
    helper.wire.session = Some((Duration::from_secs(3), Duration::from_secs(1)));
    let r = start(helper);
    let mut held = r.connect();
    held.write_all(b"PRI * HT").unwrap();
    // The limit passed once: no second one gets in meanwhile.
    assert!(r.try_connect().is_none());
    wait_until("the session is over", || r.try_connect().is_some());
    drop(held);
    r.end();
}

/// The planted fault: a session without an end keeps the only place for good.
#[test]
fn without_a_session_limit_the_place_stays_taken() {
    let mut helper = limited(Trial::default());
    helper.connections = 1;
    helper.wire.session = None;
    let r = start(helper);
    let _held = r.connect();
    std::thread::sleep(Duration::from_secs(6));
    assert!(r.try_connect().is_none());
}

/// Four requests of one account, one of them slow. Another account isn't touched by that, and a place belongs to the work.
#[test]
fn an_account_has_four_requests_and_one_slow_one() {
    let steps = TwoSteps::default();
    let service = Trial {
        works: Some(Works::with_places(100)),
        two_steps: steps.clone(),
        ..Trial::that_waits_for(4)
    };
    let arrived = service.arrived.clone();
    let r = start(Helper {
        others: Some(AccountId::Uid(u32::MAX - 1)),
        ..limited(service)
    });
    let other = r.calls(r.connect());
    let calls = r.calls(r.connect());
    let code = |end: Result<Result<(), Status>, tokio::task::JoinError>| {
        end.unwrap().map_err(|e| e.code())
    };
    let work = |id| {
        let mut calls = calls.clone();
        let work = Work {
            id,
            ..Work::default()
        };
        r.clients
            .spawn(async move { calls.work(work).await.map(|_| ()) })
    };
    let echo = |calls: &Calls| {
        let mut calls = calls.clone();
        r.clients
            .spawn(async move { calls.echo(Echo::default()).await.map(|_| ()) })
    };
    // The caller leaves, and the work goes on: its place stays taken.
    let slow = work(1);
    wait_until("the slow one is at work", || {
        steps.at_work.load(Ordering::SeqCst) == 1
    });
    slow.abort();
    assert!(r.clients.block_on(slow).is_err());
    assert_eq!(
        code(r.clients.block_on(work(2))),
        Err(Code::ResourceExhausted)
    );
    // Three more, and the fifth is refused.
    let mut open: Vec<_> = (0..3).map(|_| echo(&calls)).collect();
    wait_until("three are in", || arrived.load(Ordering::SeqCst) == 3);
    assert_eq!(
        code(r.clients.block_on(echo(&calls))),
        Err(Code::ResourceExhausted)
    );
    // The fourth of the service comes from the other account, and lets all go.
    open.push(echo(&other));
    for call in open {
        assert_eq!(code(r.clients.block_on(call)), Ok(()));
    }
    steps.go_on.notify_one();
    wait_until("the work has ended", || {
        steps.at_work.load(Ordering::SeqCst) == 0
    });
    assert_eq!(steps.most_at_work.load(Ordering::SeqCst), 1);
    r.end();
}

/// A message above 4 MiB is refused, one just below is taken.
#[test]
fn a_message_may_have_four_mib() {
    let r = start(limited(Trial::default()));
    let mut calls = r.calls(r.connect());
    let mut send = |bytes: usize| {
        let message = Echo {
            body: vec![7; bytes].into(),
            ..Echo::default()
        };
        r.clients
            .block_on(calls.echo(message))
            .map(|e| e.body.len())
            .map_err(|e| e.code())
    };
    assert_eq!(send(4 * MIB - 100), Ok(4 * MIB - 100));
    assert_eq!(send(4 * MIB + 1), Err(Code::OutOfRange));
    r.end();
}

/// The seventeenth connection is turned away, and there is room again when one leaves.
#[test]
fn sixteen_connections_and_no_more() {
    let r = start(limited(Trial::default()));
    let mut open: Vec<Calls> = (0..16).map(|_| r.calls(r.connect())).collect();
    for calls in &mut open {
        r.answers(calls).unwrap();
    }
    assert!(r.try_connect().is_none());
    assert!(
        r.said
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.contains("no place"))
    );
    open.pop();
    wait_until("there is room again", || r.try_connect().is_some());
}

/// What isn't there can't be attacked: no list of the methods, and no HTTP/1.
#[test]
fn there_is_no_list_of_methods_and_no_http_1() {
    let r = start(limited(Trial::default()));
    for path in [
        "/grpc.reflection.v1.ServerReflection/ServerReflectionInfo",
        "/grpc.reflection.v1alpha.ServerReflection/ServerReflectionInfo",
        "/grpc.health.v1.Health/Check",
    ] {
        let end = r.clients.block_on(r.calls(r.connect()).any(path));
        assert_eq!(end.unwrap_err().code(), Code::Unimplemented, "{path}");
    }
    let mut old = r.connect();
    old.set_read_timeout(Some(HANG_GUARD)).unwrap();
    old.write_all(b"GET / HTTP/1.1\r\nhost: x\r\n\r\n").unwrap();
    let mut answer = Vec::new();
    // The end may come as an error too.
    drop(std::io::Read::read_to_end(&mut old, &mut answer));
    assert!(
        !answer.starts_with(b"HTTP/1"),
        "{:?}",
        String::from_utf8_lossy(&answer)
    );
    r.end();
}

/// Clients wait until the system takes no more of them. Nobody accepts yet.
#[cfg(unix)]
fn fill(listener: &Listener) -> Vec<tokio::net::UnixStream> {
    use std::io::ErrorKind;
    listener.set_queue(4).unwrap();
    let mut waiting = Vec::new();
    // Tokio's connect gives back what the system says, and never waits for a place.
    let full = runtime().block_on(async {
        loop {
            match tokio::net::UnixStream::connect(listener.name()).await {
                Ok(client) => waiting.push(client),
                Err(e) => break e.kind(),
            }
            assert!(waiting.len() < 100, "the queue is never full");
        }
    });
    println!("{} could wait, then {full:?}", waiting.len());
    // Linux says "try again", macOS refuses.
    assert!(matches!(
        full,
        ErrorKind::WouldBlock | ErrorKind::ConnectionRefused
    ));
    assert!(!waiting.is_empty());
    waiting
}

/// The same on Windows, where a pipe has one free end.
#[cfg(windows)]
fn fill(listener: &Listener) -> Vec<Stream> {
    let mut waiting = Vec::new();
    let full = loop {
        match Stream::connect(listener.name(), Duration::from_millis(200)) {
            Ok(client) => waiting.push(client),
            Err(e) => break e,
        }
        assert!(waiting.len() < 100, "the queue is never full");
    };
    println!("{} could wait, then {full}", waiting.len());
    assert!(!waiting.is_empty());
    waiting
}

/// Clients that leave at once, and a queue that is full before the server looks at it.
#[test]
fn clients_that_leave_and_a_full_queue_dont_end_the_server() {
    let listener = Listener::bind().unwrap();
    let at = listener.name().to_owned();
    drop(fill(&listener));
    let r = start_on(listener, limited(Trial::default()));
    wait_until("a good client gets in", || {
        r.try_connect()
            .is_some_and(|s| r.answers(&mut r.calls(s)).is_ok())
    });
    let (mut left, mut refused) = (0, 0);
    for _ in 0..200 {
        // A queue of four can be full for a moment, and macOS refuses then.
        match Stream::connect(&at, HANG_GUARD) {
            Ok(client) => {
                left += 1;
                drop(client);
            }
            Err(_) => refused += 1,
        }
    }
    println!("{left} came and left at once, {refused} found the queue full");
    assert!(left > 0);
    wait_until("a good client gets in again", || {
        r.try_connect()
            .is_some_and(|s| r.answers(&mut r.calls(s)).is_ok())
    });
    r.end();
}

/// What our own `connect` does at a full queue on Linux: it waits for a place, longer than the limit that it was given (`endpoint/unix.rs` doesn't
/// read it). It gets in when the server accepts.
#[cfg(target_os = "linux")]
#[test]
fn our_connect_knows_no_limit_at_a_full_queue() {
    let listener = Listener::bind().unwrap();
    let at = listener.name().to_owned();
    let waiting = fill(&listener);
    let (says, heard) = std::sync::mpsc::channel();
    let client = std::thread::spawn(move || {
        says.send(Stream::connect(&at, Duration::from_millis(100)).map(drop))
            .unwrap();
    });
    let early = heard.recv_timeout(Duration::from_secs(2));
    assert!(
        early.is_err(),
        "connect came back at a full queue: {early:?}"
    );
    drop(waiting);
    let r = start_on(listener, limited(Trial::default()));
    heard.recv_timeout(HANG_GUARD).unwrap().unwrap();
    client.join().unwrap();
    r.end();
}

/// A server whose program has used up its files: what it says, whether a client that came meanwhile gets its answer later, and how it ended.
#[cfg(unix)]
fn without_files(mode: &str) -> (String, bool, String) {
    let mut child = crate::Child::start(&[mode]);
    let line = child.line();
    let (at, token) = line.rsplit_once(' ').unwrap();
    let token = Token::from_hex(token).unwrap();
    let heard = child.line();
    let early = Stream::connect(at, Duration::from_secs(1));
    child.tell("go on");
    assert_eq!(child.line(), "free again");
    let served = early.is_ok_and(|mut s| say(&mut s, &token, Way::ChildCalls).is_ok());
    child.input = None;
    (heard, served, child.rest().0)
}

#[cfg(unix)]
#[test]
fn without_free_files_the_server_waits_and_says_why() {
    let (heard, served, end) = without_files("few-files");
    assert!(
        heard.contains("nobody can connect now") && heard.contains("os error 24"),
        "{heard}"
    );
    assert!(served, "the client that came meanwhile has no answer");
    assert_eq!(end.trim(), "the server: Ok(())");
}

/// The planted fault: the error goes up, and the server is gone for everybody.
#[cfg(unix)]
#[test]
fn a_server_that_gives_up_without_files_would_be_seen() {
    let (heard, served, end) = without_files("few-files-gives-up");
    assert_eq!(heard, "the server is gone");
    assert!(!served);
    assert_eq!(end.trim(), "the server: Err(Some(24))");
}
