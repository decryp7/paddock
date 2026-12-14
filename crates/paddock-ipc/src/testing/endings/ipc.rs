//! The scenarios for endpoints that speak `paddock-ipc` frames: a black-box suite any such endpoint can be given
//! ([`IpcTarget`]: what a client needs to connect), and the in-process suite for the crate's own host and peer, which
//! needs the server's inside (a fake clock, a refusal before the hello, a listener dropped with a client in its backlog).
//!
//! Every scenario returns what a raw client saw below the library ([`Observed::raw`]), decoded as frames.

use super::probe::{QueueGate, QueueHandle};
use super::raw::{READ_GUARD, RawEndKind, RawStream, read_to_end, send_then_keep_writing};
use super::{Decoded, Expect, Observed, Precondition, Scenario, Typed};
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

/// How long no further end line may arrive before a scenario's window is over (see [`LogCapture::wait_settled`]).
const SETTLE: Duration = Duration::from_millis(100);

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

/// Runs `run` and puts the process's log lines of the run into [`Observed::log`], after the end line (if one is expected)
/// arrived and no further one followed for [`SETTLE`]. The rig fails, not passes, when the log cannot be captured.
pub fn logged<E: std::fmt::Display>(
    run: impl FnOnce() -> Result<(Observed, Expect), E>,
) -> Result<(Observed, Expect), String> {
    logged_closed_by(run, |capture, from, ends| {
        capture.wait_settled(from, ends, GUARD, SETTLE)
    })
}

/// [`logged`] with its own `close`: `close(capture, from, ends)` is called after `run`, with the index of the run's first
/// log line and the number of end lines it expects, and says how the window ended. The return is [`Settled::NeverQuiet`] to
/// fail the rig, [`Settled::Quiet`] or [`Settled::TooFew`] (the judge reports the missing line) otherwise. A test that must
/// hold the window open for a given event waits for that event in `close` instead of racing a quiet spell.
pub fn logged_closed_by<E: std::fmt::Display>(
    run: impl FnOnce() -> Result<(Observed, Expect), E>,
    close: impl FnOnce(&super::log::LogCapture, usize, usize) -> super::log::Settled,
) -> Result<(Observed, Expect), String> {
    let capture = super::log::process_capture()?;
    let from = capture.len();
    let (mut observed, expect) = run().map_err(|e| e.to_string())?;
    if expect.end_line {
        // A missing line is the judge's finding (`no-end-line`); an endpoint that never stops ending connections is the rig's.
        if close(&capture, from, expect.ends) == super::log::Settled::NeverQuiet {
            return Err(format!(
                "the endpoint kept logging end lines for {} s and never went quiet; the scenario's window cannot be closed",
                GUARD.as_secs()
            ));
        }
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
            let (x, mut y) = endpoint::pair().map_err(|_| "no pair")?;
            let owner = Peer::start(
                Connection::raw(x, limit),
                Arc::new(crate::NoCalls),
                PeerOptions::new("owner"),
            )
            .map_err(|_| "no peer")?;
            // 8 MiB of pushes to a peer that reads nothing: the socket's buffers fill and the writer blocks.
            for _ in 0..32 {
                if owner.push(vec![7u8; 256 << 10]).is_err() {
                    break;
                }
            }
            // The close must return at once (its caller never waits for a flush), and release the writer.
            let (done_tx, done) = mpsc::channel();
            let o2 = owner.clone();
            std::thread::spawn(move || {
                o2.close();
                done_tx.send(()).ok();
            });
            let hung = done.recv_timeout(GUARD).is_err();
            let raw = read_to_end(&mut y, READ_GUARD);
            let mut o = observed(raw, limit);
            o.hung = hung;
            Ok((o, Expect::optional_reason()))
        }
        Scenario::Stall => {
            let clock = FakeClock::new();
            let (x, mut y) = endpoint::pair().map_err(|_| "no pair")?;
            let mut opts = PeerOptions::new("owner");
            opts.clock = Arc::new(clock.clone());
            opts.write_queue = 2;
            opts.write_stall = Duration::from_secs(30);
            let owner = Peer::start(Connection::raw(x, limit), Arc::new(crate::NoCalls), opts)
                .map_err(|_| "no peer")?;
            let o2 = owner.clone();
            // Pushes to a peer that reads nothing until the queue is full and a send waits for room on the clock.
            let sender = std::thread::spawn(move || {
                let mut last = Ok(());
                for _ in 0..4096 {
                    last = o2.push(vec![7u8; 256 << 10]);
                    if last.is_err() {
                        break;
                    }
                }
                last
            });
            if !clock.wait_for_pending(1, GUARD) {
                return Err("the send never stalled");
            }
            clock.advance(Duration::from_secs(30));
            let result = sender.join().ok();
            let raw = read_to_end(&mut y, READ_GUARD);
            let mut o = observed(raw, limit);
            o.hung = result.is_none();
            // The reason may be unsent (the peer was not reading); the end must still be orderly.
            Ok((o, Expect::optional_reason()))
        }
        _ => Err("not a peer scenario"),
    }
}

/// Reads the raw stream of `conn` to its end (for a caller that holds a connection).
pub fn read_connection(conn: &mut Connection) -> super::raw::RawEnd {
    let stream: &mut dyn RawStream = conn.stream_mut();
    read_to_end(stream, READ_GUARD)
}

#[cfg(test)]
mod tests {
    use super::super::log::{END_MARKER, Settled};
    use super::*;

    fn run_with_one_end_line() -> Result<(Observed, Expect), String> {
        super::super::log::process_capture()?.push(format!("INFO {END_MARKER} id=own drain=eof"));
        Ok((Observed::default(), Expect::reason(&["x"])))
    }

    #[test]
    fn the_close_decides_the_window_and_gets_the_runs_start_and_expected_ends() {
        let seen = std::cell::Cell::new(None);
        let (observed, _) = logged_closed_by(run_with_one_end_line, |capture, from, ends| {
            seen.set(Some((from, ends)));
            capture.push(format!("INFO {END_MARKER} id=late drain=eof"));
            Settled::Quiet
        })
        .unwrap();
        let (_, ends) = seen.get().expect("the close ran");
        assert_eq!(ends, 1);
        assert_eq!(
            observed
                .log
                .iter()
                .filter(|l| l.contains(END_MARKER))
                .count(),
            2,
            "{:?}",
            observed.log
        );
    }

    #[test]
    fn a_close_that_says_never_quiet_fails_the_rig() {
        let e = logged_closed_by(run_with_one_end_line, |_, _, _| Settled::NeverQuiet).unwrap_err();
        assert!(e.contains("never went quiet"), "{e}");
    }
}
