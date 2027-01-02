//! The scenarios for endpoints that speak `paddock-ipc` frames: a black-box suite any such endpoint can be given
//! ([`IpcTarget`]: what a client needs to connect), and the in-process suite for the crate's own host and peer, which
//! needs the server's inside (a fake clock, a refusal before the hello, a listener dropped with a client in its backlog).
//!
//! Every scenario returns what a raw client saw below the library ([`Observed::raw`]), decoded as frames.

use super::probe::{QueueGate, QueueHandle};
use super::raw::{READ_GUARD, RawEndKind, RawStream, read_to_end, send_then_keep_writing};
use super::{Decoded, Evidence, Expect, Observed, Precondition, Scenario, Typed};
use crate::endpoint::{self, Stream};
use crate::error::{IpcError, codes};
use crate::frame::{self, Frame, FrameLimit, ProtocolVersion};
use crate::handshake::{ActGate, Client, Connection, Host, PeerCredentials};
use crate::peer::{CallCtx, Handler, Peer, PeerOptions};
use crate::token::Token;
use paddock_jobs::time::FakeClock;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The wait for something that must already have happened.
const GUARD: Duration = Duration::from_secs(30);

/// What a client needs to reach an endpoint that speaks `paddock-ipc`.
#[derive(Clone)]
pub struct IpcTarget {
    /// The endpoint name (a socket path or a pipe name).
    pub endpoint: String,
    /// The token to present.
    pub token: Token,
    /// The frame limit.
    pub limit: FrameLimit,
    /// The protocol the endpoint serves.
    pub protocol: ProtocolVersion,
}

/// Decodes `bytes` as frames: every `Fail { id: 0 }` is a reason.
pub fn decode_frames(bytes: &[u8], limit: FrameLimit) -> Decoded {
    let mut d = Decoded::default();
    let mut at = 0;
    while at < bytes.len() {
        match frame::decode(&bytes[at..], limit) {
            Ok(Some((f, used))) => {
                at += used;
                match f {
                    Frame::Fail { id: 0, error } => {
                        d.reasons.push(error.code);
                        d.after_last_reason = 0;
                    }
                    _ if !d.reasons.is_empty() => d.after_last_reason += 1,
                    _ => {}
                }
            }
            Ok(None) | Err(_) => {
                d.partial_tail = bytes.len() - at;
                break;
            }
        }
    }
    d
}

fn observed(raw: super::raw::RawEnd, limit: FrameLimit) -> Observed {
    let decoded = decode_frames(&raw.bytes, limit);
    Observed {
        raw: Some(raw),
        decoded,
        ..Observed::default()
    }
}

fn hello(target: &IpcTarget, token: &Token, version: u16) -> Frame {
    Frame::Hello {
        version,
        protocol: target.protocol,
        token: *token.as_bytes(),
        pid: std::process::id(),
    }
}

fn raw_client(target: &IpcTarget) -> Result<Stream, &'static str> {
    Stream::connect(&target.endpoint, GUARD).map_err(|_| "the endpoint could not be reached")
}

/// A client presents `first` (and, with `keep_writing`, keeps writing in the same write and after) and reads to the end of
/// the stream.
fn refused_by(
    target: &IpcTarget,
    first: &[u8],
    keep_writing: bool,
) -> Result<Observed, &'static str> {
    use std::io::Write;
    let mut c = raw_client(target)?;
    let wrote = if keep_writing {
        send_then_keep_writing(&mut c, first, super::KEEP_WRITING_BYTES).map(drop)
    } else {
        c.write_all(first)
    };
    wrote.map_err(|_| "the first frame could not be written")?;
    let raw = read_to_end(&mut c, READ_GUARD);
    Ok(observed(raw, target.limit))
}

/// A frame with a valid length prefix and a body that is nothing the protocol knows.
fn garbage_frame() -> Vec<u8> {
    let body = [0xffu8; 8];
    let mut v = (body.len() as u32).to_le_bytes().to_vec();
    v.extend_from_slice(&body);
    v
}

/// The act gate of a `paddock-ipc` endpoint ([`Host::with_act_gate`], `ServerConfig::with_act_gate`) that holds it at `gate`
/// (ADR 0122 §2).
pub fn act_gate(gate: &Arc<QueueGate>) -> ActGate {
    let gate = gate.clone();
    Arc::new(move |stream: &Stream| gate.hold(QueueHandle::of_stream(stream)))
}

/// The black-box scenarios of a client against `target`: a wrong token, another version, a first frame that is not a hello,
/// and a refused client that keeps writing. `None` for a scenario this suite does not cover. An endpoint without an act gate:
/// its input-queued precondition is not measured ([`black_box_gated`]).
pub fn black_box(
    target: &IpcTarget,
    scenario: Scenario,
) -> Option<Result<(Observed, Expect), &'static str>> {
    black_box_gated(target, scenario, None)
}

/// [`black_box`] against an endpoint whose act gate holds it at `gate`: the client that keeps writing arms the gate for more
/// than its first frame, and the gate's evidence is the scenario's input-queued precondition (ADR 0122 §3).
pub fn black_box_gated(
    target: &IpcTarget,
    scenario: Scenario,
    gate: Option<&QueueGate>,
) -> Option<Result<(Observed, Expect), &'static str>> {
    let wrong = Token::from_bytes([0x11; crate::token::TOKEN_BYTES]);
    let encode = |f: &Frame| frame::encode(f, target.limit).map_err(|_| "cannot encode");
    let run = || -> Result<(Observed, Expect), &'static str> {
        match scenario {
            Scenario::WrongToken => {
                let first = encode(&hello(target, &wrong, frame::VERSION))?;
                Ok((
                    refused_by(target, &first, false)?,
                    Expect::reason(&[codes::AUTH]),
                ))
            }
            Scenario::WrongVersion => {
                let first = encode(&hello(target, &target.token, frame::VERSION + 1))?;
                Ok((
                    refused_by(target, &first, false)?,
                    Expect::reason(&[codes::VERSION]),
                ))
            }
            Scenario::MalformedFirstFrame => {
                // `invalid` is the stopgap code of ADR 0072 I7; M3 maps it to `protocol`.
                Ok((
                    refused_by(target, &garbage_frame(), false)?,
                    Expect::reason(&["protocol", codes::INVALID]),
                ))
            }
            Scenario::ClientKeepsWriting => {
                let first = encode(&hello(target, &wrong, frame::VERSION))?;
                if let Some(gate) = gate {
                    gate.arm(first.len());
                }
                let mut observed = refused_by(target, &first, true)?;
                if let Some(gate) = gate {
                    observed
                        .evidence
                        .push((Precondition::InputQueuedWhenRefused, gate.evidence(GUARD)));
                }
                Ok((observed, Expect::reason(&[codes::AUTH])))
            }
            _ => Err("not part of the black-box suite"),
        }
    };
    matches!(
        scenario,
        Scenario::WrongToken
            | Scenario::WrongVersion
            | Scenario::MalformedFirstFrame
            | Scenario::ClientKeepsWriting
    )
    .then(run)
}

/// The scenario "the endpoint stops with a client connected": connects with the real client, calls `stop`, and reads the
/// raw stream of the connection to its end.
pub fn stop_with_open_connection(
    target: &IpcTarget,
    stop: impl FnOnce(),
) -> Result<(Observed, Expect), &'static str> {
    let mut conn = Client::connect(
        &target.endpoint,
        &target.token,
        target.limit,
        target.protocol,
    )
    .map_err(|_| "the client could not connect")?;
    stop();
    let raw = read_to_end(conn.stream_mut(), READ_GUARD);
    Ok((observed(raw, target.limit), Expect::reason(&["stopping"])))
}

/// Runs `serve` (the endpoint's accept and authenticate for one client) on a thread and returns its result when joined.
fn serve_one<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> std::thread::JoinHandle<T> {
    std::thread::spawn(f)
}

fn hello_bytes(host: &Host, token: &Token, version: u16) -> Vec<u8> {
    let f = Frame::Hello {
        version,
        protocol: host.protocol(),
        token: *token.as_bytes(),
        pid: std::process::id(),
    };
    frame::encode(&f, host.limit()).unwrap_or_default()
}

struct Uid(u32);
impl PeerCredentials for Uid {
    fn peer_uid(&self) -> Option<u32> {
        Some(self.0)
    }
}

/// Echo that finishes a call at once when it is cancelled: the handler of bug #1 (CI run 7761).
fn cancel_at_once(started: mpsc::Sender<()>) -> Arc<dyn Handler> {
    let started = Mutex::new(started);
    Arc::new(
        move |ctx: &CallCtx, _: &[u8]| -> Result<Vec<u8>, crate::RemoteError> {
            started
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .send(())
                .ok();
            ctx.cancel_probe().wait();
            Err(CallCtx::cancelled_error())
        },
    )
}

fn typed_of(result: &Result<Vec<u8>, IpcError>) -> Typed {
    match result {
        Err(IpcError::Remote(e)) if e.is(codes::CANCELLED) => Typed {
            transport_only: false,
            cancelled: true,
        },
        Err(IpcError::Closed(_)) => Typed {
            transport_only: true,
            cancelled: false,
        },
        _ => Typed::default(),
    }
}

/// The in-process suite for `paddock-ipc`'s own host (accept, authenticate) and peer (the ordered close): the endpoint
/// register's `ipc-host` and `ipc-peer` entries.
pub fn in_process(scenario: Scenario) -> Result<(Observed, Expect), String> {
    logged(|| in_process_inner(scenario))
}

/// Runs `run` and puts the process's log lines of the run into [`Observed::log`], after the end lines (if they are expected)
/// arrived. The scenario's window closes on two events, never on a time without lines: `run` returned (its endpoint stopped)
/// and the expected number of end lines is in. An extra line already written by then (a connection that ended twice) is the
/// judge's `end-line-count` or `duplicate-end-id`; one an endpoint writes after its scenario returned is not seen (a quiet window
/// could not see a late one either, and it judged the scheduler: CI trial 10820). The rig fails, not passes, when the log
/// cannot be captured.
pub fn logged<E: std::fmt::Display>(
    run: impl FnOnce() -> Result<(Observed, Expect), E>,
) -> Result<(Observed, Expect), String> {
    let capture = super::log::process_capture()?;
    let from = capture.len();
    let (mut observed, expect) = run().map_err(|e| e.to_string())?;
    if expect.end_line {
        // A missing or extra line is the judge's finding (`no-end-line`, `end-line-count`), so the answer is not needed here.
        let _all_in = capture.wait_for_end_lines_since(from, expect.ends, GUARD);
    }
    observed.log = capture.since(from);
    Ok((observed, expect))
}

fn in_process_inner(scenario: Scenario) -> Result<(Observed, Expect), &'static str> {
    let limit = FrameLimit::default();
    match scenario {
        Scenario::WrongToken
        | Scenario::WrongVersion
        | Scenario::MalformedFirstFrame
        | Scenario::ClientKeepsWriting => {
            let gate = Arc::new(QueueGate::new(READ_GUARD));
            let mut host = Host::listen(limit, ProtocolVersion::UNVERSIONED)
                .map_err(|_| "no endpoint")?
                .with_act_gate(act_gate(&gate));
            let target = IpcTarget {
                endpoint: host.endpoint().to_string(),
                token: host.token().clone(),
                limit,
                protocol: ProtocolVersion::UNVERSIONED,
            };
            let server = serve_one(move || drop(host.accept(GUARD)));
            let result = black_box_gated(&target, scenario, Some(&gate)).ok_or("not covered")?;
            drop(server.join());
            result
        }
        Scenario::WrongAccount => account_scenario(true),
        Scenario::Busy => account_scenario(false),
        Scenario::SilentClient => {
            let clock = FakeClock::new();
            let host =
                Host::listen(limit, ProtocolVersion::UNVERSIONED).map_err(|_| "no endpoint")?;
            let mut host = host.with_clock(Arc::new(clock.clone()), Duration::from_secs(10));
            let mut client =
                Stream::connect(host.endpoint(), GUARD).map_err(|_| "cannot connect")?;
            let server = serve_one(move || drop(host.accept(Duration::from_secs(300))));
            // The handshake's watchdog is now waiting on the clock; the client has said nothing.
            if !clock.wait_for_pending(1, GUARD) {
                return Err("the handshake never started its limit");
            }
            clock.advance(Duration::from_secs(10));
            let raw = read_to_end(&mut client, READ_GUARD);
            drop(server.join());
            Ok((observed(raw, limit), Expect::reason(&["timeout"])))
        }
        Scenario::ListenerStopWithClientInBacklog => {
            let host =
                Host::listen(limit, ProtocolVersion::UNVERSIONED).map_err(|_| "no endpoint")?;
            let first = hello_bytes(&host, host.token(), frame::VERSION);
            let mut client =
                Stream::connect(host.endpoint(), GUARD).map_err(|_| "cannot connect")?;
            // The client is connected and waiting to be accepted; the listener stops.
            drop(host);
            let wrote = std::io::Write::write_all(&mut client, &first);
            let raw = read_to_end(&mut client, READ_GUARD);
            let mut o = observed(raw, limit);
            if wrote.is_err()
                && o.raw
                    .as_ref()
                    .is_some_and(|r| r.bytes.is_empty() && r.kind == RawEndKind::Eof)
            {
                // The write itself failed because the listener was already gone: still no reason.
                o.decoded = Decoded::default();
            }
            // Today the stop accepts nothing, so no connection exists to end and no end line is due: the ratchet's I11 entry
            // (`no-reason`) says the client reads a bare end. The moment the stop accepts and refuses the backlog, the client
            // gets a reason and a connection ended, so the end line becomes required (the expectation follows the reason).
            let told = !o.decoded.reasons.is_empty();
            let expect = Expect::reason(&["stopping"]);
            Ok((
                o,
                if told {
                    expect
                } else {
                    expect.without_end_line()
                },
            ))
        }
        Scenario::OwnerCloseWithCallsInFlight
        | Scenario::OwnerCloseWhilePeerNotReading
        | Scenario::Stall => peer_scenario(scenario),
        Scenario::StopWithOpenConnection => {
            let (x, mut y) = endpoint::pair().map_err(|_| "no pair")?;
            let peer = Peer::start(
                Connection::raw(x, limit),
                Arc::new(crate::NoCalls),
                PeerOptions::new("owner"),
            )
            .map_err(|_| "no peer")?;
            peer.close();
            let raw = read_to_end(&mut y, READ_GUARD);
            Ok((
                observed(raw, limit),
                Expect::reason(&["stopping", "closed"]),
            ))
        }
        Scenario::MixedVersionPeerIgnoresFail0 => {
            // A peer of today's code (it ignores a `Fail { id: 0 }` after the handshake) with a call in flight must see the
            // owner's close as the end of its call, not wait for it.
            let (started_tx, started) = mpsc::channel();
            let (x, y) = endpoint::pair().map_err(|_| "no pair")?;
            let owner = Peer::start(
                Connection::raw(x, limit),
                cancel_at_once(started_tx),
                PeerOptions::new("owner"),
            )
            .map_err(|_| "no peer")?;
            let old = Peer::start(
                Connection::raw(y, limit),
                Arc::new(crate::NoCalls),
                PeerOptions::new("old peer"),
            )
            .map_err(|_| "no peer")?;
            let caller = old.clone();
            let call = std::thread::spawn(move || caller.call(b"x".to_vec(), Some(GUARD)));
            let hung = started.recv_timeout(GUARD).is_err();
            owner.close();
            let ended = !hung && old.wait_closed(Some(GUARD));
            drop(call.join());
            Ok((
                Observed {
                    hung: !ended,
                    ..Observed::default()
                },
                Expect {
                    reason: super::ReasonRule::Optional,
                    end_line: false,
                    ends: 1,
                    preconditions: Vec::new(),
                },
            ))
        }
    }
}

/// `wrong_account` (true) refuses a client of another account before its hello is read; otherwise the host is busy. Both
/// leave the client's hello unread; the act gate shows it was queued before the refusal.
fn account_scenario(wrong_account: bool) -> Result<(Observed, Expect), &'static str> {
    // Not run on Windows: the register declares it not applicable there (the OS gives no user id for a pipe client).
    let limit = FrameLimit::default();
    let gate = Arc::new(QueueGate::new(READ_GUARD));
    gate.arm(0);
    let host = Host::listen(limit, ProtocolVersion::UNVERSIONED)
        .map_err(|_| "no endpoint")?
        .with_act_gate(act_gate(&gate));
    let mut host = if wrong_account {
        host.same_account_only()
    } else {
        host
    };
    let first = hello_bytes(&host, host.token(), frame::VERSION);
    let mut client = Stream::connect(host.endpoint(), GUARD).map_err(|_| "cannot connect")?;
    std::io::Write::write_all(&mut client, &first).map_err(|_| "cannot write")?;
    let auth = host.authenticator();
    let server = serve_one(move || {
        if let Ok((stream, pid)) = host.accept_raw(GUARD) {
            if wrong_account {
                drop(auth.authenticate_as(stream, pid, None, &Uid(u32::MAX - 1)));
            } else {
                auth.refuse_busy(stream, "too many connections; try again");
            }
        }
    });
    drop(server.join());
    let raw = read_to_end(&mut client, READ_GUARD);
    let code = if wrong_account {
        codes::AUTH
    } else {
        codes::BUSY
    };
    let mut o = observed(raw, limit);
    o.evidence
        .push((Precondition::InputQueuedWhenRefused, gate.evidence(GUARD)));
    Ok((o, Expect::reason(&[code])))
}

fn peer_scenario(scenario: Scenario) -> Result<(Observed, Expect), &'static str> {
    let limit = FrameLimit::default();
    match scenario {
        Scenario::OwnerCloseWithCallsInFlight => {
            // Raw: the owner closes with a call in flight; the stream must carry the reason last.
            let (started_tx, started) = mpsc::channel();
            let (x, mut y) = endpoint::pair().map_err(|_| "no pair")?;
            let owner = Peer::start(
                Connection::raw(x, limit),
                cancel_at_once(started_tx),
                PeerOptions::new("owner"),
            )
            .map_err(|_| "no peer")?;
            let call = frame::encode(
                &Frame::Call {
                    id: 1,
                    credit: 0,
                    body: b"x".to_vec(),
                },
                limit,
            )
            .map_err(|_| "encode")?;
            std::io::Write::write_all(&mut y, &call).map_err(|_| "write")?;
            if started.recv_timeout(GUARD).is_err() {
                return Err("the call never started");
            }
            owner.close();
            let raw = read_to_end(&mut y, READ_GUARD);
            let mut o = observed(raw, limit);
            // Typed: the same close, seen by a real peer whose call is in flight.
            let (started_tx, started) = mpsc::channel();
            let (x, y) = endpoint::pair().map_err(|_| "no pair")?;
            let owner = Peer::start(
                Connection::raw(x, limit),
                cancel_at_once(started_tx),
                PeerOptions::new("owner"),
            )
            .map_err(|_| "no peer")?;
            let caller = Peer::start(
                Connection::raw(y, limit),
                Arc::new(crate::NoCalls),
                PeerOptions::new("caller"),
            )
            .map_err(|_| "no peer")?;
            let c2 = caller.clone();
            let call = std::thread::spawn(move || c2.call(b"x".to_vec(), Some(GUARD)));
            if started.recv_timeout(GUARD).is_err() {
                return Err("the call never started");
            }
            owner.close();
            o.typed = call.join().ok().map(|r| typed_of(&r));
            // Three connections ended in this scenario: the raw one above, and the typed pair's two sides (each side logs its own
            // end, ADR 0072 §6).
            Ok((o, Expect::reason(&["stopping", "closed"]).with_ends(3)))
        }
        Scenario::OwnerCloseWhilePeerNotReading => {
            owner_close_unread(PeerReads::Nothing, GUARD, || ())
        }
        Scenario::Stall => stall(StallOrder::default()),
        _ => Err("not a peer scenario"),
    }
}

/// The size of one push to a peer that reads nothing: larger than what the OS takes at once.
const UNREAD_PUSH: usize = 256 << 10;
/// The outgoing queue of an owner whose peer reads nothing: small, so the third push waits for room.
const UNREAD_QUEUE: usize = 2;
/// How long a send of these rigs may wait for room, on the fake clock.
const UNREAD_STALL: Duration = Duration::from_secs(30);

/// An owner with a small queue on a fake clock, and the peer's raw side, which nobody reads yet.
fn unread_owner() -> Result<(FakeClock, Peer, Stream), &'static str> {
    let clock = FakeClock::new();
    let (x, y) = endpoint::pair().map_err(|_| "no pair")?;
    let mut opts = PeerOptions::new("owner");
    opts.clock = Arc::new(clock.clone());
    opts.write_queue = UNREAD_QUEUE;
    opts.write_stall = UNREAD_STALL;
    let owner = Peer::start(
        Connection::raw(x, FrameLimit::default()),
        Arc::new(crate::NoCalls),
        opts,
    )
    .map_err(|_| "no peer")?;
    Ok((clock, owner, y))
}

/// Pushes until one fails, on a thread of its own; `after_push` runs after each push that got its place.
fn push_until_refused(
    owner: &Peer,
    after_push: impl Fn() + Send + 'static,
) -> std::thread::JoinHandle<()> {
    let owner = owner.clone();
    std::thread::spawn(move || {
        while owner.push(vec![7u8; UNREAD_PUSH]).is_ok() {
            after_push();
        }
    })
}

/// Whether `thread` ended, waiting at most `guard` for it. Each time it waits on `clock`, the clock moves on by `step`: a
/// send that got its place leaves the next one to wait with a limit of its own, so one step is not always enough. The guard is
/// asked in every round, so a wait whose limit never comes doesn't hold the rig.
fn ends_on_clock(
    thread: &std::thread::JoinHandle<()>,
    clock: &FakeClock,
    step: Duration,
    guard: Duration,
) -> bool {
    let started = std::time::Instant::now();
    // Plant 1 passes a step of zero; its look keeps the guard, so that plants 1 and 6 can't hide each other.
    if !step.is_zero() {
        eprintln!("planted 6: the guard is asked only when nothing waits");
    }
    while !thread.is_finished() {
        if step.is_zero() && started.elapsed() >= guard {
            return false;
        }
        if clock.pending() > 0 {
            clock.advance(step);
        } else if started.elapsed() >= guard {
            return false;
        }
        std::thread::yield_now();
    }
    true
}

/// Waits for the end of a sending thread. A panic there is the rig's failure: what the peer read then says nothing about the
/// endpoint.
fn join_sender(sender: std::thread::JoinHandle<()>) -> Result<(), &'static str> {
    sender
        .join()
        .map_err(|_| "the sending thread panicked; its message stands above")
}

/// What the peer does before the owner of [`owner_close_unread`] closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerReads {
    /// It reads nothing: the scenario.
    Nothing,
    /// It reads each push before the next one is sent, so no send ever waits: the control of the precondition.
    EachPush,
}

/// [`Scenario::OwnerCloseWhilePeerNotReading`]: the owner closes while a send waits for room, because the peer doesn't read.
/// The rig waits at most `guard` for that send to wait. About three pushes are under way then, which is enough: what the
/// scenario declares is a send that waits, not an amount. `after_push` runs on the sender of [`PeerReads::Nothing`] after each
/// push that got its place.
///
/// # Errors
/// The rig could not be set up, or a thread of it panicked.
pub fn owner_close_unread(
    reads: PeerReads,
    guard: Duration,
    after_push: impl Fn() + Send + 'static,
) -> Result<(Observed, Expect), &'static str> {
    let (clock, owner, mut y) = unread_owner()?;
    let sender = match reads {
        PeerReads::Nothing => Some(push_until_refused(&owner, after_push)),
        PeerReads::EachPush => {
            read_each_push(&owner, &mut y)?;
            None
        }
    };
    let evidence = if clock.wait_for_pending(1, guard) {
        Evidence::Held("a send waits on the clock".to_string())
    } else {
        Evidence::Missed(format!(
            "no send waited on the clock within {} ms",
            guard.as_millis()
        ))
    };
    // The close must return while the clock stands still (its caller never waits for a flush), and release the sender.
    let (done_tx, done) = mpsc::channel();
    let o2 = owner.clone();
    std::thread::spawn(move || {
        o2.close();
        // Nobody listens any more only when the rig has given up on this close, and has said so.
        done_tx.send(sender.map_or(Ok(()), join_sender)).ok();
    });
    let hung = match done.recv_timeout(GUARD) {
        Ok(sent) => {
            eprintln!("planted 5: the end of the sender before the close is dropped: {sent:?}");
            false
        }
        Err(mpsc::RecvTimeoutError::Timeout) => true,
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            return Err("the closing thread panicked; its message stands above");
        }
    };
    let raw = read_to_end(&mut y, READ_GUARD);
    let mut o = observed(raw, FrameLimit::default());
    o.hung = hung;
    o.evidence
        .push((Precondition::PeerNotReadingAtClose, evidence));
    Ok((o, Expect::optional_reason()))
}

/// Sends a few pushes, each one only when the peer has read the one before.
fn read_each_push(owner: &Peer, y: &mut Stream) -> Result<(), &'static str> {
    let body = vec![7u8; UNREAD_PUSH];
    let len = frame::encode(&Frame::Push { body: body.clone() }, FrameLimit::default())
        .map_err(|_| "encode")?
        .len();
    y.set_read_timeout(Some(READ_GUARD))
        .map_err(|_| "no read limit")?;
    let mut read = vec![0u8; len];
    for _ in 0..4 {
        owner.push(body.clone()).map_err(|_| "push")?;
        std::io::Read::read_exact(y, &mut read).map_err(|_| "the push did not arrive")?;
    }
    Ok(())
}

/// A step before the clock first moves: it may read from the peer's side, and returns what it read.
pub type BeforeClockMoves = Box<dyn FnOnce(&mut Stream, &FakeClock) -> Vec<u8>>;

/// What a test puts between two steps of [`stall`], to make an order that a busy machine can produce. By default nothing.
pub struct StallOrder {
    /// Runs on the sender after each push that got its place.
    pub after_push: Box<dyn Fn(&FakeClock) + Send>,
    /// Runs once, when a send waits on the clock.
    pub before_clock_moves: BeforeClockMoves,
}

impl Default for StallOrder {
    fn default() -> Self {
        StallOrder {
            after_push: Box::new(|_| ()),
            before_clock_moves: Box::new(|_, _| Vec::new()),
        }
    }
}

/// [`Scenario::Stall`]: an owner pushes to a peer that reads nothing until a send has waited its whole limit for room.
///
/// # Errors
/// The rig could not be set up, no send ever waited, or the sender panicked.
pub fn stall(order: StallOrder) -> Result<(Observed, Expect), &'static str> {
    let (clock, owner, mut y) = unread_owner()?;
    let on_sender = clock.clone();
    let after_push = order.after_push;
    let sender = push_until_refused(&owner, move || after_push(&on_sender));
    if !clock.wait_for_pending(1, GUARD) {
        return Err("the send never stalled");
    }
    let mut read = (order.before_clock_moves)(&mut y, &clock);
    clock.advance(UNREAD_STALL);
    eprintln!("planted 1: the clock moved once and doesn't move again");
    let hung = !ends_on_clock(&sender, &clock, Duration::ZERO, GUARD);
    if hung {
        // Reading would make room for a sender that goes on, and never come to an end.
        owner.close();
    } else {
        eprintln!("planted 4: nobody joins the sender of the stall");
    }
    let mut raw = read_to_end(&mut y, READ_GUARD);
    read.append(&mut raw.bytes);
    raw.bytes = read;
    let mut o = observed(raw, FrameLimit::default());
    o.hung = hung;
    // The reason may be unsent (the peer was not reading); the end must still be orderly.
    Ok((o, Expect::optional_reason()))
}

/// Reads the raw stream of `conn` to its end (for a caller that holds a connection).
pub fn read_connection(conn: &mut Connection) -> super::raw::RawEnd {
    let stream: &mut dyn RawStream = conn.stream_mut();
    read_to_end(stream, READ_GUARD)
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_jobs::CancelToken;
    use paddock_jobs::time::Clock;

    /// A send whose limit never comes always has a wait pending, however far the clock moves. The guard must still end the look.
    #[test]
    fn a_wait_whose_limit_never_comes_ends_the_look_at_the_guard() {
        let clock = FakeClock::new();
        let stop = CancelToken::new();
        let (on_thread, stopped) = (clock.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            // Only the cancel ends this wait.
            on_thread.wait(Duration::MAX, &stopped).ok();
        });
        assert!(clock.wait_for_pending(1, GUARD), "the thread never waited");
        // Without the guard the look has no end, so after 10 s the wait is ended from here, and the test is red.
        let (done, looked) = mpsc::channel::<()>();
        let last = stop.clone();
        let net = std::thread::spawn(move || {
            // clock: guard — the limit under test is 200 ms; this one comes only when that is missing
            let in_time = looked.recv_timeout(Duration::from_secs(10)).is_ok();
            last.cancel();
            in_time
        });
        // clock: expires — the limit is what the test is about; nothing has to happen before it
        let ended = ends_on_clock(&thread, &clock, UNREAD_STALL, Duration::from_millis(200));
        done.send(()).ok();
        assert_eq!(
            net.join().ok(),
            Some(true),
            "the look went on past its guard"
        );
        assert!(!ended, "the thread can't have ended by itself");
        assert_eq!(thread.join().ok(), Some(()));
    }
}
