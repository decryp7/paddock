//! How the loopback listener ends a connection, driven through the scenarios of the ending harness (ADR 0072 WP-0): the
//! raw bytes and the exact end of the stream a client sees, below any library. What fails today is recorded per instance
//! in `docs/ipc-endpoint-ratchet.toml`; the test is red without it.

use crate::common::rig;
use paddock_ipc::testing::endings::applicability::Applicability;
use paddock_ipc::testing::endings::log::LogCapture;
use paddock_ipc::testing::endings::ratchet::Ratchet;
use paddock_ipc::testing::endings::raw::{READ_GUARD, read_to_end, send_then_keep_writing};
use paddock_ipc::testing::endings::{
    Decoded, Expect, KEEP_WRITING_BYTES, Observed, Precondition, QueueGate, QueueHandle, Scenario,
    failure_text, run_all,
};
use paddock_mcp::{KeyStore, serve_loopback_with_act_gate};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// The product's log (the `log` facade), routed into a capture so the harness can find the endpoint's end line and a rig
/// can print it when it fails.
fn captured() -> &'static LogCapture {
    static CAPTURE: OnceLock<LogCapture> = OnceLock::new();
    struct Sink(LogCapture);
    impl log::Log for Sink {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &log::Record<'_>) {
            self.0
                .push(format!("{}: {}", record.level(), record.args()));
        }
        fn flush(&self) {}
    }
    CAPTURE.get_or_init(|| {
        let capture = LogCapture::new();
        // One logger per test binary; another test may have installed its own, which only costs this test its log lines.
        if log::set_boxed_logger(Box::new(Sink(capture.clone()))).is_ok() {
            log::set_max_level(log::LevelFilter::Info);
        }
        capture
    })
}

/// Decodes the listener's JSON lines: a refusal (`{"ok":false,"code":...}`) and the closing notification (D6) are reasons.
fn decode_lines(bytes: &[u8]) -> Decoded {
    let text = String::from_utf8_lossy(bytes);
    let mut d = Decoded::default();
    let complete = text.rfind('\n').map_or(0, |i| i + 1);
    d.partial_tail = text.len() - complete;
    for line in text[..complete].lines() {
        let v: Value = serde_json::from_str(line).unwrap_or(Value::Null);
        let refusal = (v["ok"] == Value::Bool(false))
            .then(|| v["code"].as_str().map(str::to_string))
            .flatten();
        let closing = (v["method"] == "notifications/paddock/closing")
            .then(|| v["params"]["code"].as_str().map(str::to_string))
            .flatten();
        if let Some(code) = refusal.or(closing) {
            d.reasons.push(code);
            d.after_last_reason = 0;
        } else if !d.reasons.is_empty() {
            d.after_last_reason += 1;
        }
    }
    d
}

struct Rig {
    serving: Option<paddock_mcp::Serving>,
    addr: SocketAddr,
    key: String,
    log: &'static LogCapture,
    from: usize,
    /// The listener's act gate (ADR 0122 §2): every accepted client passes it; an armed one is held until its bytes are queued.
    gate: Arc<QueueGate>,
}

fn start(max_connections: usize) -> Rig {
    start_with_gate(max_connections, READ_GUARD)
}

/// A rig whose act gate waits at most `bound` for the client's bytes.
fn start_with_gate(max_connections: usize, bound: Duration) -> Rig {
    let log = captured();
    let keys = Arc::new(KeyStore::new());
    let (_, key) = keys.issue("ending test", 1).expect("a key");
    let gate = Arc::new(QueueGate::new(bound));
    let held = gate.clone();
    let serving = serve_loopback_with_act_gate(
        rig().server,
        keys.clone(),
        TcpListener::bind("127.0.0.1:0").expect("a loopback port"),
        max_connections,
        Arc::new(move |stream: &TcpStream| held.hold(QueueHandle::of_tcp(stream))),
    )
    .expect("serving");
    let addr = serving.addr();
    Rig {
        serving: Some(serving),
        addr,
        key,
        log,
        from: log.len(),
        gate,
    }
}

/// Reads the client to its end, then ends the scenario's window deterministically: the other clients and the client leave,
/// the end lines of all of them are waited for, and the listener is stopped, which joins every connection thread, so no
/// line can come after the log is read.
fn observe(
    rig: &mut Rig,
    mut client: TcpStream,
    others: Vec<TcpStream>,
    expect: Expect,
) -> Result<(Observed, Expect), &'static str> {
    let raw = read_to_end(&mut client, READ_GUARD);
    let decoded = decode_lines(&raw.bytes);
    // The client has read to the end: it ends its side now, as a real client does, which ends the listener's drain with `eof`
    // (held open, the drain waits for its time cap). Then the end line, written after the drain and the close, is waited for.
    drop(client);
    drop(others);
    if expect.end_line {
        rig.log
            .wait_for_end_lines_since(rig.from, expect.ends, READ_GUARD);
    }
    if let Some(serving) = rig.serving.take() {
        serving.stop();
    }
    Ok((
        Observed {
            raw: Some(raw),
            decoded,
            log: rig.log.since(rig.from),
            ..Observed::default()
        },
        expect,
    ))
}

fn pair(rig: &Rig) -> Result<TcpStream, &'static str> {
    let mut c = TcpStream::connect(rig.addr).map_err(|_| "connect")?;
    c.write_all(format!("{{\"key\":\"{}\"}}\n", rig.key).as_bytes())
        .map_err(|_| "write")?;
    let mut line = String::new();
    BufReader::new(c.try_clone().map_err(|_| "clone")?)
        .read_line(&mut line)
        .map_err(|_| "no answer")?;
    if !line.contains("\"ok\":true") {
        return Err("the client was not paired");
    }
    Ok(c)
}

fn scenario(s: Scenario) -> Result<(Observed, Expect), &'static str> {
    match s {
        Scenario::WrongToken | Scenario::MalformedFirstFrame | Scenario::ClientKeepsWriting => {
            let mut rig = start(4);
            let (first, code): (&[u8], &str) = if s == Scenario::MalformedFirstFrame {
                (b"this is not json\n", "key")
            } else {
                (b"{\"key\":\"pmk_wrong\"}\n", "key")
            };
            let gated = s == Scenario::ClientKeepsWriting;
            if gated {
                // The listener is held at its act gate until more than the key line is queued (ADR 0122).
                rig.gate.arm(first.len());
            }
            let mut c = TcpStream::connect(rig.addr).map_err(|_| "connect")?;
            if gated {
                send_then_keep_writing(&mut c, first, KEEP_WRITING_BYTES).map_err(|_| "write")?;
            } else {
                c.write_all(first).map_err(|_| "write")?;
            }
            let expect = Expect::reason(&[code, "handshake"]);
            observe(&mut rig, c, Vec::new(), expect).map(|(mut o, e)| {
                if gated {
                    o.evidence.push((
                        Precondition::InputQueuedWhenRefused,
                        rig.gate.evidence(READ_GUARD),
                    ));
                }
                (o, e)
            })
        }
        Scenario::Busy => {
            let mut rig = start(1);
            let held = pair(&rig)?;
            // The held client's pass through the act gate is over (it was answered); the refused client's is measured: its key
            // line must be queued before the listener refuses it (ADR 0122).
            rig.gate.arm(0);
            let mut c = TcpStream::connect(rig.addr).map_err(|_| "connect")?;
            c.write_all(format!("{{\"key\":\"{}\"}}\n", rig.key).as_bytes())
                .map_err(|_| "write")?;
            // Two connections end: the refused one, and the held one that leaves after it.
            observe(
                &mut rig,
                c,
                vec![held],
                Expect::reason(&["busy"]).with_ends(2),
            )
            .map(|(mut o, e)| {
                o.evidence.push((
                    Precondition::InputQueuedWhenRefused,
                    rig.gate.evidence(READ_GUARD),
                ));
                (o, e)
            })
        }
        Scenario::StopWithOpenConnection => {
            let mut rig = start(4);
            let c = pair(&rig)?;
            rig.serving.take().ok_or("no serving")?.stop();
            observe(&mut rig, c, Vec::new(), Expect::reason(&["stopping"]))
        }
        _ => Err(
            "this scenario is not driven by the MCP rig; if it does not apply, declare it in [[not_applicable]]",
        ),
    }
}

/// The ending test of the register's `mcp-loopback` entry.
#[test]
fn mcp_loopback_ends_every_connection_right_or_is_in_the_ratchet() {
    let applicability =
        Applicability::load_from(env!("CARGO_MANIFEST_DIR")).expect("the register file");
    let reports = run_all("mcp-loopback", &applicability, scenario);
    let ratchet = Ratchet::load_from(env!("CARGO_MANIFEST_DIR")).expect("the ratchet file");
    if let Err(e) = ratchet.check("mcp-loopback", &reports) {
        panic!("{e}\n\n{}", failure_text(&reports));
    }
    // The refusal line is written before the drain, so the end line says `sent` (WP-7 review); the stop writes nothing.
    for (scenario, code, want) in [
        (Scenario::WrongToken, "auth", "sent"),
        (Scenario::Busy, "busy", "sent"),
        (Scenario::StopWithOpenConnection, "stopping", "unsent"),
    ] {
        let report = reports
            .iter()
            .find(|r| r.scenario == scenario)
            .expect("a report");
        use paddock_ipc::testing::endings::log::{end_lines, field};
        let line = end_lines(&report.log)
            .into_iter()
            .find(|l| field(l, "code") == Some(code))
            .unwrap_or_else(|| {
                panic!(
                    "{scenario}: no end line with code {code}\n{}",
                    failure_text(&reports)
                )
            });
        assert_eq!(field(line, "reason"), Some(want), "{scenario}: {line}");
    }
}

/// The positive control of the listener's act gate (ADR 0122 §3): a busy client whose key line is written only after the gate
/// gave up is a missed precondition, the rig's failure once the verdict blocks; one whose key line is written first is held.
#[test]
fn the_act_gate_sees_a_busy_client_that_wrote_nothing_and_one_that_wrote_its_key_line() {
    use paddock_ipc::testing::endings::{Evidence, PreconditionVerdict, conclude};
    for writes_first in [false, true] {
        // A client that wrote its key line is waited for until the listener has queued it (the gate ends at once then); one that wrote
        // nothing runs the gate out: that expiry is the subject, and nothing of ours is owed before it.
        let gate = if writes_first {
            paddock_testkit::HANG_GUARD
        } else {
            // clock: expires — a client that never writes its key line
            Duration::from_millis(200)
        };
        let rig = start_with_gate(1, gate);
        let held = pair(&rig).expect("the first client is paired");
        rig.gate.arm(0);
        let mut c = TcpStream::connect(rig.addr).expect("connect");
        let line = format!("{{\"key\":\"{}\"}}\n", rig.key);
        let evidence = if writes_first {
            c.write_all(line.as_bytes()).expect("write");
            rig.gate.evidence(READ_GUARD)
        } else {
            let evidence = rig.gate.evidence(READ_GUARD);
            // The listener may have refused and closed by now: a failed write is what this client saw.
            drop(c.write_all(line.as_bytes()));
            evidence
        };
        drop((c, held));
        if writes_first {
            assert!(evidence.is_held(), "{evidence}");
            continue;
        }
        assert!(matches!(evidence, Evidence::Missed(_)), "{evidence}");
        let report = conclude(
            "mcp-loopback",
            Scenario::Busy,
            &Applicability::none(),
            PreconditionVerdict::Blocking,
            Ok::<_, String>((
                Observed {
                    evidence: vec![(Precondition::InputQueuedWhenRefused, evidence)],
                    ..Observed::default()
                },
                Expect::reason(&["busy"]).without_end_line(),
            )),
        );
        assert!(
            report.summary().starts_with(
                "mcp-loopback busy: RIG FAILURE (precondition input-queued-when-refused not met: "
            ),
            "{}",
            report.summary()
        );
    }
}
